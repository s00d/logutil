//! Opens the input and turns everything that is not an ordinary file into one: archives, UTF-16, stdin, pipes.

use super::file::read_at;
use crate::text;
use anyhow::{Context, Result, bail};
use flate2::bufread::GzDecoder;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Where the lines come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Path(PathBuf),
    Stdin,
}

impl Input {
    pub fn title(&self) -> String {
        match self {
            Input::Path(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            Input::Stdin => "stdin".to_string(),
        }
    }
}

/// Data that a separate thread keeps writing to a temporary file.
pub struct Spool {
    pub done: Arc<AtomicBool>,
    /// Why there is less data than there should be. Read after `done`.
    pub failed: Arc<OnceLock<String>>,
    /// The end of the data is the end of the work (an archive), not of pauses between lines (stdin).
    pub archive: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Spool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct Opened {
    pub file: File,
    /// Ordinary files have it: they can be followed.
    pub path: Option<PathBuf>,
    pub spool: Option<Spool>,
}

/// Opens and checks the input. An error here is shown before the screen is taken.
pub fn open(input: &Input) -> Result<Opened> {
    let Input::Path(path) = input else {
        return spool(io::stdin(), false);
    };
    let shown = path.display();
    let meta = std::fs::metadata(path).with_context(|| format!("Cannot open {shown}"))?;
    if meta.is_dir() {
        bail!("{shown} is a directory, not a log file");
    }
    let file = File::open(path).with_context(|| format!("Cannot open {shown}"))?;
    if !meta.is_file() {
        return spool(file, false);
    }
    match decode(file, path)? {
        Decoded::Plain(file) => Ok(Opened {
            file,
            path: Some(path.clone()),
            spool: None,
        }),
        Decoded::Stream(reader) => spool(reader, true),
    }
}

/// The beginning of a file for choosing: unpacked and recoded, only whole lines.
pub fn peek(path: &Path) -> Result<Vec<u8>> {
    const HEAD: u64 = 128 << 10;
    // a queue or a device may never answer when read
    if !std::fs::metadata(path)?.is_file() {
        bail!("Not a regular file");
    }
    let mut head = Vec::new();
    let read = match decode(File::open(path)?, path)? {
        Decoded::Plain(file) => file.take(HEAD).read_to_end(&mut head),
        Decoded::Stream(reader) => reader.take(HEAD).read_to_end(&mut head),
    };
    // a broken archive shows what could be read
    if head.is_empty() {
        read?;
    }
    if head.len() as u64 == HEAD {
        head.truncate(memchr::memrchr(b'\n', &head).map_or(head.len(), |at| at + 1));
    }
    Ok(head)
}

enum Decoded {
    Plain(File),
    Stream(Box<dyn Read + Send>),
}

fn decode(mut file: File, path: &Path) -> Result<Decoded> {
    let shown = path.display();
    let mut head = [0u8; 6];
    let len = read_at(&file, &mut head, 0).with_context(|| format!("Cannot read {shown}"))?;
    Ok(match &head[..len] {
        [0x1f, 0x8b, ..] => Decoded::Stream(Box::new(Gzip(Some(GzDecoder::new(
            io::BufReader::with_capacity(1 << 18, file),
        ))))),
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => {
            let big = head[0] == 0xfe;
            io::Seek::seek(&mut file, io::SeekFrom::Start(2))?;
            Decoded::Stream(Box::new(Utf16 {
                inner: io::BufReader::with_capacity(1 << 18, file),
                big,
                high: None,
                out: Vec::new(),
                at: 0,
            }))
        }
        [0x28, 0xb5, 0x2f, 0xfd, ..] => unpack("zstd", path)?,
        b"\xfd7zXZ\0" => unpack("xz", path)?,
        [b'B', b'Z', b'h', b'1'..=b'9', 0x31, 0x41] => unpack("bzip2", path)?,
        [0x04, 0x22, 0x4d, 0x18, ..] => unpack("lz4", path)?,
        _ => Decoded::Plain(file),
    })
}

/// Several archives in a row and zeros after the last one: tapes and `dd` pad files with them, and gzip itself skips
/// them.
struct Gzip<R>(Option<GzDecoder<R>>);

impl<R: BufRead> Read for Gzip<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while let Some(decoder) = &mut self.0 {
            let read = decoder.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            let Some(mut rest) = self.0.take().map(GzDecoder::into_inner) else {
                break;
            };
            loop {
                let next = rest.fill_buf()?;
                if next.is_empty() {
                    return Ok(0);
                }
                let zeros = next.iter().take_while(|c| **c == 0).count();
                let all = zeros == next.len();
                rest.consume(zeros);
                if !all {
                    break;
                }
            }
            self.0 = Some(GzDecoder::new(rest));
        }
        Ok(0)
    }
}

/// Unpacks with a program the system has.
fn unpack(name: &'static str, path: &Path) -> Result<Decoded> {
    let shown = path.display();
    // only from PATH: Windows itself would also look in the current folder, beside foreign logs
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let Some(program) = std::env::split_paths(&folders)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
    else {
        bail!(
            "{shown} is compressed with {name}, and this program is not installed. Install it, or unpack elsewhere: {name} -dc {shown} | logutil -"
        );
    };
    let quiet: &[&str] = if name == "zstd" { &["-q"] } else { &[] };
    let mut command = Command::new(program);
    command
        .args(quiet)
        .args(["-d", "-c", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = command
        .spawn()
        .with_context(|| format!("Cannot run {name}"))?;
    Ok(Decoded::Stream(Box::new(Unpacker { name, child })))
}

/// Output of the unpacker. It stops together with this value, and if the whole program closed, at the first write to
/// the closed pipe.
struct Unpacker {
    name: &'static str,
    child: Child,
}

impl Read for Unpacker {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self
            .child
            .stdout
            .as_mut()
            .map_or(Ok(0), |out| out.read(buffer))?;
        if read == 0 && !buffer.is_empty() {
            let status = self.child.wait()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "{} failed ({status}), the archive is damaged or cut",
                    self.name
                )));
            }
        }
        Ok(read)
    }
}

impl Drop for Unpacker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spool(mut from: impl Read + Send + 'static, archive: bool) -> Result<Opened> {
    let file = tempfile::tempfile().context("Cannot create a temporary file")?;
    let mut writer = file.try_clone()?;
    let done = Arc::new(AtomicBool::new(false));
    let (failed, stop) = (Arc::new(OnceLock::new()), Arc::new(AtomicBool::new(false)));
    let spool = Spool {
        done: done.clone(),
        failed: failed.clone(),
        archive,
        stop: stop.clone(),
    };
    std::thread::Builder::new()
        .name("spool".into())
        .spawn(move || {
            if let Err(text) = copy(&mut from, &mut writer, &stop) {
                log::error!("{text}");
                let _ = failed.set(text);
            }
            done.store(true, Ordering::Release);
        })?;
    Ok(Opened {
        file,
        path: None,
        spool: Some(spool),
    })
}

/// Copies everything; the error tells how much was copied.
fn copy(from: &mut dyn Read, to: &mut dyn Write, stop: &AtomicBool) -> Result<(), String> {
    let mut buffer = vec![0; 1 << 18];
    let mut done = 0u64;
    let part = |done| format!("only the first {} could be read", text::size(done));
    while !stop.load(Ordering::Relaxed) {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                to.write_all(&buffer[..n]).map_err(|e| {
                    format!("Cannot write the temporary file ({e}): {}", part(done))
                })?;
                done += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("The input is damaged ({e}): {}", part(done))),
        }
    }
    Ok(())
}

/// UTF-16 (logs of PowerShell and Windows) -> UTF-8.
struct Utf16<R> {
    inner: R,
    big: bool,
    high: Option<u16>,
    out: Vec<u8>,
    at: usize,
}

impl<R: Read> Read for Utf16<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() {
            self.out.clear();
            self.at = 0;
            let mut raw = Vec::with_capacity(1 << 16);
            if self.inner.by_ref().take(1 << 16).read_to_end(&mut raw)? == 0 {
                return Ok(0);
            }
            let units = self
                .high
                .take()
                .into_iter()
                .chain(raw.as_chunks::<2>().0.iter().map(|b| {
                    if self.big {
                        u16::from_be_bytes([b[0], b[1]])
                    } else {
                        u16::from_le_bytes([b[0], b[1]])
                    }
                }));
            let units: Vec<u16> = units.collect();
            // half of a character at the border of a chunk waits for the other one
            let len = units.len()
                - units
                    .last()
                    .is_some_and(|u| (0xd800..0xdc00).contains(u) && raw.len() == 1 << 16)
                    as usize;
            self.high = units.get(len).copied();
            self.out.extend(
                char::decode_utf16(units[..len].iter().copied())
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect::<String>()
                    .into_bytes(),
            );
        }
        let len = buffer.len().min(self.out.len() - self.at);
        buffer[..len].copy_from_slice(&self.out[self.at..self.at + len]);
        self.at += len;
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Archives in a row and zeros at the end are read, garbage at the end is an error.
    #[test]
    fn padded_gzip() {
        let pack = |text: &[u8]| {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(text).unwrap();
            encoder.finish().unwrap()
        };
        let read = |data: Vec<u8>| {
            let mut out = Vec::new();
            // a small buffer: the zeros fill it several times
            Gzip(Some(GzDecoder::new(io::BufReader::with_capacity(
                64,
                &data[..],
            ))))
            .read_to_end(&mut out)
            .map(|_| out)
        };
        let zeros = vec![0; 1000];
        assert_eq!(
            read([pack(b"one\n"), zeros.clone(), pack(b"two\n"), zeros.clone()].concat()).unwrap(),
            b"one\ntwo\n"
        );
        assert!(read([pack(b"one\n"), b"garbage".to_vec()].concat()).is_err());
        let whole = pack(b"one\n");
        assert!(read(whole[..whole.len() - 3].to_vec()).is_err());
    }

    /// The disk is full or the archive is broken: it says what happened and how much was read.
    #[test]
    fn broken_copy() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                let len = data.len().min(self.0);
                self.0 -= len;
                if len == 0 {
                    Err(io::ErrorKind::StorageFull.into())
                } else {
                    Ok(len)
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let run = |from: &mut dyn Read, to: &mut dyn Write| copy(from, to, &AtomicBool::new(false));
        let text = run(&mut &vec![b'a'; 1 << 20][..], &mut Full(600 << 10)).unwrap_err();
        assert!(
            text.starts_with("Cannot write the temporary file")
                && text.ends_with("only the first 512 KB could be read"),
            "{text}"
        );
        struct Cut;
        impl Read for Cut {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::UnexpectedEof.into())
            }
        }
        let text = run(&mut (&b"abc"[..]).chain(Cut), &mut Vec::new()).unwrap_err();
        assert!(
            text.starts_with("The input is damaged")
                && text.ends_with("only the first 3 B could be read"),
            "{text}"
        );
    }

    #[test]
    fn utf16() {
        let text = "привет 😀\n".repeat(20_000);
        let mut raw: Vec<u8> = Vec::new();
        text.encode_utf16()
            .for_each(|u| raw.extend(u.to_le_bytes()));
        let mut reader = Utf16 {
            inner: &raw[..],
            big: false,
            high: None,
            out: Vec::new(),
            at: 0,
        };
        let mut got = String::new();
        reader.read_to_string(&mut got).unwrap();
        assert!(got == text);
    }
}
