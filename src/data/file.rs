//! Чтение файла по смещению: куски, образец, последние строки, признаки того, что это уже другой файл.

use crate::format::time::{Clock, Zone};
use std::fs::File;
use std::io;
use std::path::Path;

/// Читает, пока не заполнит буфер или не кончится файл. Файл не отображается в память: усечение
/// отображённого файла роняет программу.
pub fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut done = 0;
    while done < buffer.len() {
        let at = offset + done as u64;
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, &mut buffer[done..], at);
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, &mut buffer[done..], at);
        match read {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// Часы для записей этого файла: год и день, которых нет в строке, берутся из времени его изменения.
pub fn clock(file: &File, zone: Zone) -> Clock {
    Clock::new(zone, modified_ms(file))
}

/// Отличает файл от того, что появился на его месте после ротации.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Identity(u64, u64);

pub fn identity(meta: &std::fs::Metadata) -> Identity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Identity(meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        // номера файла в стандартной библиотеке нет; новый файл отличается временем создания
        let created = meta
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        Identity(0, created.map_or(0, |t| t.as_nanos() as u64))
    }
}

fn modified_ms(file: &File) -> i64 {
    file.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_millis() as i64)
}

/// Начало файла и его конец: образец для выбора формата.
pub fn sample(file: &File, len: u64) -> io::Result<(Vec<u8>, Vec<u8>)> {
    const HEAD: u64 = 256 << 10;
    const TAIL: u64 = 64 << 10;
    let mut head = vec![0; len.min(HEAD) as usize];
    let read = read_at(file, &mut head, 0)?;
    head.truncate(read);
    if len > HEAD {
        // последняя строка образца почти всегда разрезана
        head.truncate(memchr::memrchr(b'\n', &head).map_or(head.len(), |at| at + 1));
    }
    let mut tail = Vec::new();
    if len > HEAD + TAIL {
        tail = vec![0; TAIL as usize];
        let read = read_at(file, &mut tail, len - TAIL)?;
        tail.truncate(memchr::memrchr(b'\n', &tail[..read]).map_or(0, |at| at + 1));
        let first = memchr::memchr(b'\n', &tail).map_or(tail.len(), |at| at + 1);
        tail.drain(..first);
    }
    Ok((head, tail))
}

/// Где заканчивается последняя целая строка, не дальше `end`.
pub fn last_line_end(file: &File, start: u64, end: u64) -> io::Result<u64> {
    lines_back(file, start, end, 0)
}

/// Начало последних `count` строк куска; при `count` 0 это конец последней целой строки.
pub fn lines_back(file: &File, start: u64, end: u64, count: u64) -> io::Result<u64> {
    let mut buffer = vec![0; 1 << 16];
    let mut left = count;
    let mut to = end;
    // перевод строки в самом конце закрывает последнюю строку, а не начинает новую
    let mut trailing = count > 0;
    while to > start {
        let from = to.saturating_sub(buffer.len() as u64).max(start);
        let size = (to - from) as usize;
        let read = read_at(file, &mut buffer[..size], from)?;
        for at in memchr::memrchr_iter(b'\n', &buffer[..read]) {
            let position = from + at as u64 + 1;
            if std::mem::take(&mut trailing) && position == end {
                continue;
            }
            if left <= 1 {
                return Ok(position);
            }
            left -= 1;
        }
        trailing = false;
        to = from;
        if buffer.len() < 1 << 22 {
            buffer.resize(buffer.len() * 4, 0);
        }
    }
    Ok(start)
}

/// `None`: файла на этом месте нет; каталог или канал вместо него это тоже «нет».
pub fn is_same_file(path: &Path, identity_now: Identity) -> Option<bool> {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| identity(&m) == identity_now)
}

/// Строка длиннее этого режется на части: память под неё ограничена.
const LONGEST: u64 = 64 << 20;

/// Начало первой строки после `at`; слишком длинная строка обрывается.
pub fn next_line(file: &File, at: u64, end: u64) -> io::Result<u64> {
    let mut buffer = vec![0; 16 << 10];
    let mut from = at;
    while from < end && from - at < LONGEST {
        let read = read_at(file, &mut buffer, from)?;
        if read == 0 {
            break;
        }
        if let Some(found) = memchr::memchr(b'\n', &buffer[..read]) {
            return Ok((from + found as u64 + 1).min(end));
        }
        from += read as u64;
        if buffer.len() < 1 << 20 {
            buffer.resize(buffer.len() * 4, 0);
        }
    }
    Ok(from.min(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn last_lines() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"a\nbb\nccc\ndddd").unwrap();
        for (count, want) in [(0, 9), (1, 9), (2, 5), (3, 2), (4, 0), (99, 0)] {
            assert_eq!(lines_back(&file, 0, 13, count).unwrap(), want, "{count}");
        }
        // файл заканчивается переводом строки
        for (count, want) in [(0, 9), (1, 5), (2, 2), (3, 0), (4, 0)] {
            assert_eq!(lines_back(&file, 0, 9, count).unwrap(), want, "{count}");
        }
    }
}
