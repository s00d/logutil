//! Параметры запуска, записанные в `[options]` файла `.logutil.toml`.

mod common;

use common::{file, temp};
use logutil::config::FILE;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// `piped`: что подано на вход. Домашняя папка это `home` внутри `dir`, у разработчика ничего не читается.
fn run(dir: &Path, args: &[&str], piped: Option<&str>) -> (bool, String, String) {
    let home = dir.join("home");
    let mut child = Command::new(env!("CARGO_BIN_EXE_logutil"))
        .args(args)
        .current_dir(dir)
        .envs([("HOME", &home), ("USERPROFILE", &home)])
        .stdin(if piped.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = piped {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_start()
            .to_string(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn lines(url: &str, count: usize) -> String {
    (0..count).map(|i| format!("192.0.2.{} - - [31/Dec/2026:10:00:{i:02} +0000] \"GET {url}{i} HTTP/1.1\" {} 5 \"-\" \"x\"\n", i % 4, if i % 2 == 0 { 200 } else { 500 })).collect()
}

/// Папка с журналом, домашним файлом и файлом рядом с журналом.
fn place(home: &str, here: &str) -> tempfile::TempDir {
    let dir = temp();
    std::fs::create_dir(dir.path().join("home")).unwrap();
    file(&dir, "a.log", lines("/a", 20));
    file(&dir, "b.log", lines("/b", 20));
    file(&dir, &format!("home/{FILE}"), home);
    file(&dir, FILE, here);
    dir
}

/// Командная строка, потом текущая папка, потом домашняя, потом обычное: каждый параметр отдельно.
#[test]
fn the_nearest_wins() {
    let dir = place(
        "[options]\nfile = \"b.log\"\nshow = \"url\"\ntop = 3\n",
        "[options]\nfile = \"a.log\"\nfilter = [\"status >= 500\"]\n",
    );
    let get = |args: &[&str]| {
        let (good, out, err) = run(dir.path(), args, None);
        assert!(good && err.is_empty(), "{args:?} {err}");
        out
    };
    let written = get(&[]);
    assert!(
        written.starts_with("Top 3 URLs (total unique: 10):")
            && written.contains("/a1 ")
            && !written.contains("/a2 "),
        "{written}"
    );
    assert!(get(&["b.log"]).contains("/b1 "));
    assert!(get(&["--top", "5"]).starts_with("Top 5 URLs"));
    // переданный список заменяет записанный
    assert!(get(&["--show", "ip"]).starts_with("Top 3 IPs"));
    assert!(get(&["--filter", "status = 200"]).contains("/a2 "));
    assert!(get(&["--count=4"]).contains("(total unique: 2)"));
    // поданное на вход важнее записанного файла
    let (good, out, _) = run(dir.path(), &[], Some(&lines("/piped", 4)));
    assert!(good && out.contains("/piped1 "), "{out}");
}

#[test]
fn a_written_option_is_cancelled() {
    let dir = place(
        "",
        "[options]\nfile = \"a.log\"\npreset = \"json\"\nfilter = \"status >= 500\"\nshow = [\"ip,url\", \"status\"]\nfollow = true\nlog-to-file = true\n",
    );
    let args = [
        "--follow=false",
        "--preset",
        "auto",
        "--filter",
        "",
        "--log-to-file=false",
    ];
    let (good, out, err) = run(dir.path(), &args, None);
    assert!(good && err.is_empty(), "{err}");
    assert!(
        out.contains("Top 10 IPs")
            && out.contains("Top 10 URLs (total unique: 20)")
            && out.contains("by status"),
        "{out}"
    );
    assert!(!dir.path().join("app.log").exists());
    // печатать нечего, остаётся экран, а здесь не терминал
    let (good, out, err) = run(dir.path(), &[&args[..], &["--show", ""]].concat(), None);
    assert!(
        !good && out.is_empty() && err.contains("not a terminal"),
        "{err}"
    );
}

#[test]
fn a_wrong_value_is_named_with_its_line() {
    for (text, line, want) in [
        ("count = -5", 3, "the least is -1"),
        ("top = 0", 3, "the least is 1"),
        ("top = \"many\"", 3, "expected i64"),
        ("show = 5", 3, "a text or a list of texts"),
        ("folow = true", 3, "unknown field `folow`"),
        // эти проверяются, когда прочитаны все форматы и поля: назван весь раздел
        ("preset = \"nope\"", 2, "Unknown format «nope»"),
        ("filter = \"status\"", 2, "is not a filter"),
    ] {
        let dir = place("", &format!("\n[options]\n{text}\n"));
        let (good, out, err) = run(dir.path(), &["a.log", "--show", "ip"], None);
        assert!(good && out.contains("192.0.2.1"), "{text}: {err}");
        assert!(
            err.contains(&format!("{FILE}:{line}: ")) && err.contains(want),
            "{text}: {err}"
        );
    }
}
