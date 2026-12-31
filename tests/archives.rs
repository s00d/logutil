//! Сжатые журналы: распаковываются программами системы, а оборванный архив не выдаётся за целый.

mod common;

use common::screen::Screen;
use common::{log, temp};
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_logutil");
const PROGRAMS: [&str; 5] = ["gzip", "zstd", "xz", "bzip2", "lz4"];

/// Сжимает той же программой, которой logutil распаковывает; `None`, если её нет.
fn pack(program: &str, text: &Path, into: &Path) -> Option<()> {
    let out = Command::new(program)
        .args(["-c", text.to_str().unwrap()])
        .output()
        .ok()?;
    assert!(out.status.success(), "{program}");
    std::fs::write(into, out.stdout).unwrap();
    Some(())
}

#[test]
fn whole_and_cut() {
    let dir = temp();
    let text = dir.path().join("plain.log");
    let line = |i: usize| {
        format!(
            "192.0.2.{} - - [31/Dec/2026:10:00:00 +0000] \"GET /{}/{} HTTP/1.1\" 200 5 \"-\" \"ua\"\n",
            i % 7,
            i * 7919 % 100_003,
            i * 31 % 9973
        )
    };
    std::fs::write(&text, (0..60_000).map(line).collect::<String>()).unwrap();
    for program in PROGRAMS {
        // имя файла похоже на ключ программы: он всё равно остаётся именем
        let path = dir.path().join(format!("-{program}.log"));
        if pack(program, &text, &path).is_none() {
            println!("{program} is not installed, skipped");
            continue;
        }
        let run = |name: &str| {
            Command::new(BIN)
                .current_dir(dir.path())
                .env("HOME", dir.path())
                .args(["--show", "ip", "--", name])
                .output()
                .unwrap()
        };
        let name = format!("-{program}.log");
        let out = run(&name);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{program}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("| 8572"),
            "{program}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let screen = Screen::whole(&path);
        assert_eq!(
            (screen.all().requests, screen.app.warning.is_none()),
            (60_000, true),
            "{program}"
        );
        // оборван посередине: прочитанное показано, но сказано, что это не всё
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() * 2 / 3]).unwrap();
        let out = run(&name);
        assert!(!out.status.success(), "{program}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("The input is damaged"),
            "{program}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut screen = Screen::whole(&path);
        screen.settle();
        screen.has("The input is damaged");
        let read = screen.all().requests;
        assert!(read < 60_000, "{program}: {read}");
        println!("{program}: {read} of 60000 after the cut");
    }
}

/// Программы нет: сказано, какой и что сделать. Рядом лежащая с тем же именем не запускается.
#[test]
fn no_program() {
    let dir = temp();
    std::fs::write(
        dir.path().join("a.zst"),
        b"\x28\xb5\x2f\xfd\x00\x00\x00\x00",
    )
    .unwrap();
    let fake = dir
        .path()
        .join(format!("zstd{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(BIN, &fake).unwrap();
    for path in ["", "."] {
        let out = Command::new(BIN)
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("PATH", path)
            .args(["a.zst", "--show", "ip"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            !out.status.success()
                && text.contains("compressed with zstd, and this program is not installed"),
            "{text}"
        );
    }
}

/// Уход во время распаковки останавливает распаковщик.
#[test]
#[cfg(unix)]
fn the_unpacker_stops_with_the_program() {
    let dir = temp();
    // «распаковщик», который никогда не кончается и пишет свой номер
    let (bin, pid) = (dir.path().join("bin"), dir.path().join("pid"));
    std::fs::create_dir(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\necho $$ > '{}'\nexec yes '192.0.2.1 - - [31/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" 200 5'\n",
        pid.display()
    );
    std::fs::write(bin.join("zstd"), script).unwrap();
    std::fs::set_permissions(
        bin.join("zstd"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("a.zst"),
        b"\x28\xb5\x2f\xfd\x00\x00\x00\x00",
    )
    .unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut child = Command::new(BIN)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("PATH", path)
        .args(["a.zst", "--show", "ip"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let id = loop {
        if let Ok(id) = std::fs::read_to_string(&pid)
            && id.ends_with('\n')
        {
            break id;
        }
        assert!(
            std::time::Instant::now() < end,
            "the unpacker has not started"
        );
        std::thread::yield_now();
    };
    child.kill().unwrap();
    child.wait().unwrap();
    // без читателя запись в канал кончает и его
    while Command::new("kill")
        .args(["-0", id.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
    {
        assert!(
            std::time::Instant::now() < end,
            "the unpacker is still running"
        );
        std::thread::yield_now();
    }
}

/// Архив виден и в окне выбора файла.
#[test]
fn a_real_archive() {
    let (store, reader) = common::load(common::options(&log("hostile/gzip.log"))).unwrap();
    assert!(store.stats.requests > 0 && !reader.name().is_empty());
}
