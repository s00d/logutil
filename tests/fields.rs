//! Any field of a log: details, grouping, filter, console. Keys, users and request bodies are made up here, the
//! answers are computed from them and not by the program.

mod common;

use common::screen::Screen;
use common::{counts, fields, file, temp, value};
use logutil::text::number;
use logutil::ui::app::Window;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Call {
    client: String,
    key: String,
    user: String,
    path: String,
    status: u16,
    size: u64,
    millis: u64,
    body: String,
}

/// 240 requests in the format `vhost`.
fn calls() -> Vec<Call> {
    (0..240u64)
        .map(|i| Call {
            client: format!("192.0.2.{}", i % 11 + 1),
            key: if i % 10 == 0 { "-".into() } else { format!("KEY{}", [1, 1, 1, 2, 2, 3, 4][i as usize % 7]) },
            user: format!("{}", 100 + i % 13),
            path: format!("/api/{}?service={}&id={i}", ["pay", "list", "send"][i as usize % 3], ["sms", "mail"][i as usize % 2]),
            status: [200, 200, 200, 502, 404][i as usize % 5],
            size: i * 10 + 1,
            millis: i % 900 + 1,
            body: match i % 4 {
                0 => "-".into(),
                1 => format!("amount={}&comment=%D0%9E%D0%BF%D0%BB%D0%B0%D1%82%D0%B0+%23{i}&currency=EUR", i % 3),
                2 => format!("{{\\x22order\\x22:{{\\x22id\\x22:{i},\\x22note\\x22:\\x22line\\x5Cnbreak\\x22}},\\x22amount\\x22:{}}}", i % 3),
                _ => format!("\\xD0\\x9F\\xD1\\x80\\xD0\\xB8\\xD0\\xB2\\xD0\\xB5\\xD1\\x82 {i}"),
            },
        })
        .collect()
}

fn log(dir: &tempfile::TempDir, calls: &[Call]) -> PathBuf {
    let line = |(i, c): (usize, &Call)| {
        let rt = format!("0.{:03}", c.millis);
        format!(
            "{} - \"{}|{}\" [31/Dec/2026:10:{:02}:{:02} +0000] {rt} \"shop.example\" \"POST {} HTTP/1.1\" 443 {} {} \"-\" \"curl/8.0\" \"-\" application/json \"{}\" rt={rt}  \"-\"\n",
            c.client,
            c.key,
            c.user,
            i / 60,
            i % 60,
            c.path,
            c.status,
            c.size,
            c.body
        )
    };
    file(
        dir,
        "vhost.log",
        calls.iter().enumerate().map(line).collect::<String>(),
    )
}

/// Opens the list of fields and chooses one by typing its name.
fn group_by(screen: &mut Screen, field: &str) {
    screen.keys("b").write(field).keys("Enter");
    screen.has(&format!("By {field}"));
}

/// A line of the list at the left: the name and the number of requests beside it.
#[track_caller]
fn listed(screen: &Screen, name: &str, count: u64) {
    let found = screen.text().lines().any(|l| {
        l.split('│').any(|part| {
            part.split_whitespace()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w == [name, &number(count)])
        })
    });
    assert!(
        found,
        "{name} {count} is not in the list\n{}",
        screen.text()
    );
}

#[test]
fn group_by_key_and_go_deeper() {
    let dir = temp();
    let calls = calls();
    let path = log(&dir, &calls);
    let mut screen = Screen::whole(&path);
    screen.size(200, 50);
    screen.settle();
    screen.has("vhost");
    // at the top of Overview: the most frequent keys beside the clients
    let top = counts(calls.iter().map(|c| {
        if c.key == "-" {
            "(none)".into()
        } else {
            c.key.clone()
        }
    }));
    screen.has("Top by apikey");
    listed(&screen, &top[0].0, top[0].1);
    group_by(&mut screen, "apikey");
    for (name, count) in &top {
        listed(&screen, name, *count);
    }
    let line = screen.line("│ KEY1");
    let of: Vec<&Call> = calls.iter().filter(|c| c.key == "KEY1").collect();
    let errors = of.iter().filter(|c| c.status >= 400).count();
    assert!(
        line.contains(&logutil::text::percent(errors as u64, of.len() as u64)),
        "{errors} errors: {line}"
    );
    // Enter: clients, addresses and statuses of this key
    assert_eq!(screen.list().at, 0);
    screen.keys("Enter");
    screen.has("apikey KEY1");
    screen.has(&format!("{} requests", of.len()));
    let clients = counts(of.iter().map(|c| c.client.clone()));
    listed(&screen, &clients[0].0, clients[0].1);
    // f: this key on all tabs; together with a status
    screen.keys("Esc f");
    screen.has("Filter ");
    screen.has("apikey = KEY1");
    screen.has(&format!("{} requests", of.len()));
    screen.keys("F").write("status = 5xx").keys("Enter");
    let failed = of.iter().filter(|c| c.status == 502).count();
    screen.has(&format!("{failed} requests"));
    group_by(&mut screen, "user_id");
    let users = counts(
        of.iter()
            .filter(|c| c.status == 502)
            .map(|c| c.user.clone()),
    );
    for (name, count) in users.iter().take(5) {
        listed(&screen, name, *count);
    }
    screen.keys("Esc Esc");
    screen.hasnt("Filter ");
    // back to the clients
    screen.keys("b").write("client").keys("Enter");
    screen.hasnt("By apikey");
    let all = counts(calls.iter().map(|c| c.client.clone()));
    listed(&screen, &all[0].0, all[0].1);
}

/// Arguments of the address, fields of a body as a form and as JSON, without a value and with Cyrillic.
#[test]
fn arguments_and_bodies() {
    let dir = temp();
    let calls = calls();
    let path = log(&dir, &calls);
    let mut screen = Screen::whole(&path);
    screen.size(180, 50);
    screen.keys("b");
    for name in [
        "client",
        "apikey",
        "user_id",
        "host",
        "arg.service",
        "arg.id",
        "body.amount",
        "body.comment",
    ] {
        screen.has(name);
    }
    screen.keys("Esc");
    group_by(&mut screen, "arg.service");
    listed(&screen, "sms", 120);
    listed(&screen, "mail", 120);
    group_by(&mut screen, "body.amount");
    for (amount, count) in counts(calls.iter().enumerate().map(|(i, _)| {
        if i % 4 == 1 || i % 4 == 2 {
            (i % 3).to_string()
        } else {
            "(none)".into()
        }
    })) {
        listed(&screen, &amount, count);
    }
    group_by(&mut screen, "body.order.id");
    listed(&screen, "2", 1);
    // in the details the body is decoded and shown whole
    let got = fields(screen.store(), 2);
    assert_eq!(
        (
            value(&got, "body.order.note"),
            value(&got, "apikey"),
            value(&got, "user_id")
        ),
        ("line\nbreak", "KEY1", "102")
    );
    assert_eq!(
        value(&fields(screen.store(), 1), "body.comment"),
        "Оплата #1"
    );
    screen
        .keys("2 G F")
        .write("body.order.id = 2")
        .keys("Enter");
    screen.has("1 request");
    screen.keys("Enter");
    for what in [
        "apikey",
        "KEY1",
        "user_id",
        "102",
        "arg.service",
        "sms",
        "\"note\": \"line\\nbreak\"",
        "content_type",
        "application/json",
    ] {
        screen.has(what);
    }
    // a value is copied whole, Enter on a field opens its group
    screen.keys("Home");
    let Some(Window::Record(record)) = screen.app.windows.last() else {
        panic!("no window")
    };
    let at = record
        .lines
        .iter()
        .position(|l| l.name == "apikey")
        .unwrap();
    for _ in 0..at {
        screen.keys("Down");
    }
    screen.keys("y");
    assert_eq!(screen.copied(), "KEY1");
    screen.keys("f");
    assert_eq!(screen.app.filter.len(), 2);
}

/// Conditions typed in words.
#[test]
fn typed_filters() {
    let dir = temp();
    let calls = calls();
    let path = log(&dir, &calls);
    let mut screen = Screen::whole(&path);
    let count = |want: &dyn Fn(usize, &Call) -> bool| {
        calls
            .iter()
            .enumerate()
            .filter(|(i, c)| want(*i, c))
            .count()
    };
    for (text, want) in [
        ("apikey = KEY2", count(&|_, c| c.key == "KEY2")),
        ("apikey = (none)", count(&|_, c| c.key == "-")),
        ("user_id=105", count(&|_, c| c.user == "105")),
        ("arg.service = mail", count(&|i, _| i % 2 == 1)),
        ("body contains привет", count(&|i, _| i % 4 == 3)),
        ("body.comment contains оплата", count(&|i, _| i % 4 == 1)),
        ("body ~ order", count(&|i, _| i % 4 == 2)),
        ("status = 404", count(&|_, c| c.status == 404)),
        ("ip = 192.0.2.3", count(&|_, c| c.client == "192.0.2.3")),
        ("url = /api/pay", count(&|i, _| i % 3 == 0)),
        ("url contains PAY", count(&|i, _| i % 3 == 0)),
        ("apikey = nobody", 0),
        ("status != 200", count(&|_, c| c.status != 200)),
        ("apikey != KEY1", count(&|_, c| c.key != "KEY1")),
        ("status >= 500", count(&|_, c| c.status >= 500)),
        ("status<404", count(&|_, c| c.status < 404)),
        ("size > 1kb", count(&|_, c| c.size > 1024)),
        ("size <= 101", count(&|_, c| c.size <= 101)),
        ("duration >= 0.2", count(&|_, c| c.millis >= 200)),
        ("duration < 50ms", count(&|_, c| c.millis < 50)),
        ("arg.id > 230", 9),
        ("error", count(&|_, c| c.status >= 400)),
    ] {
        screen.keys("F").write(text).keys("Enter");
        screen.has("Filter ");
        assert_eq!(
            screen.app.stats().requests as usize,
            want,
            "{text}\n{}",
            screen.text()
        );
        screen.keys("Esc");
        screen.hasnt("Filter ");
    }
    for (text, sign) in [
        ("nonsense", "Write FIELD = VALUE"),
        ("time = 5", "Time is chosen on the chart"),
        ("apikye = 1", "maybe apikey"),
        ("durration > 1", "maybe duration"),
        ("status > many", "status"),
    ] {
        screen.keys("F").write(text).keys("Enter");
        screen.has(sign);
        screen.keys("Esc");
    }
    assert!(screen.app.filter.is_empty());
    // a search inside the body
    screen.keys("2 /").write("привет");
    assert_eq!(screen.rows().len(), count(&|i, _| i % 4 == 3));
    // the grouping grows with new lines
    screen.keys("Esc Esc");
    group_by(&mut screen, "apikey");
    let line = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .find(|l| l.contains("KEY3"))
        .unwrap()
        .to_string()
        + "\n";
    let before = calls.iter().filter(|c| c.key == "KEY3").count() as u64;
    std::io::Write::write_all(
        &mut std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap(),
        line.repeat(3).as_bytes(),
    )
    .unwrap();
    screen.wait("three more", |s| s.all().requests == 243);
    screen.settle();
    screen.wait("the group has grown", |s| {
        s.text()
            .lines()
            .any(|l| l.contains("KEY3") && l.contains(&format!(" {} ", before + 3)))
    });
}

fn console(path: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_logutil"))
        .arg(path)
        .args(args)
        .env("TZ", "UTC")
        .current_dir(path.parent().unwrap())
        .env("HOME", path.parent().unwrap())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn printed_by_any_field() {
    let dir = temp();
    let calls = calls();
    let path = log(&dir, &calls);
    let out = console(&path, &["--show", "apikey", "--top", "3"]);
    let keys = counts(calls.iter().map(|c| c.key.clone()));
    let unique = keys.iter().filter(|k| k.0 != "-").count();
    assert!(
        out.contains(&format!("Top 3 by apikey (total unique: {unique})")),
        "{out}"
    );
    let rows: Vec<Vec<&str>> = out
        .lines()
        .skip(4)
        .map(|l| l.split('|').map(str::trim).collect())
        .collect();
    assert_eq!(rows.len(), 3, "{out}");
    for (row, (name, count)) in rows.iter().zip(&keys) {
        let of: Vec<&Call> = calls.iter().filter(|c| c.key == *name).collect();
        let bytes: u64 = of.iter().map(|c| c.size).sum();
        assert_eq!(
            (row[0], row[1], row[4]),
            (
                name.as_str(),
                count.to_string().as_str(),
                logutil::text::size(bytes).as_str()
            )
        );
    }
    let tail = &calls[190..];
    let sizes = counts(calls.iter().map(|c| c.size.to_string()));
    let out = console(&path, &["--show", "SIZE", "--top", "1"]);
    assert!(
        out.contains(&format!("total unique: {})", sizes.len()))
            && out.lines().last().is_some_and(|l| l
                .split('|')
                .nth(1)
                .is_some_and(|n| n.trim() == sizes[0].1.to_string())),
        "{out}"
    );
    let out = console(&path, &["--show", "duration", "--top", "1"]);
    assert!(
        out.lines().last().is_some_and(|l| l.contains(" s ")),
        "{out}"
    );
    let out = console(&path, &["--show", "arg.service", "--count", "50"]);
    assert!(
        out.lines().any(|l| l.starts_with("sms ")
            && l.contains(&format!(
                "| {:>10} |",
                tail.iter().filter(|c| c.path.contains("sms")).count()
            ))),
        "{out}"
    );
}

/// Own fields of an application and of logs of different kinds: grouping is the same everywhere.
#[test]
fn other_formats() {
    let dir = temp();
    for (name, args, line) in [
        (
            "a.json",
            &[][..],
            &(|i: usize| {
                format!(
                    r#"{{"ts":"2026-12-31T10:00:{:02}Z","level":"info","msg":"done","tenant":{{"id":"t{}"}}}}"#,
                    i % 60,
                    i % 3
                )
            }) as &dyn Fn(usize) -> String,
        ),
        ("b.log", &[], &|i| {
            format!(
                "time=2026-12-31T10:00:{:02}Z level=info msg=\"done it\" tenant.id=t{}",
                i % 60,
                i % 3
            )
        }),
        ("c.csv", &[], &|i| {
            if i == 0 {
                "time,ip,url,status,tenant.id".into()
            } else {
                format!(
                    "2026-12-31T10:00:{:02}Z,192.0.2.1,/a,200,t{}",
                    i % 60,
                    i % 3
                )
            }
        }),
    ] {
        let path = file(
            &dir,
            name,
            (0..91).map(|i| line(i) + "\n").collect::<String>(),
        );
        let mut all = args.to_vec();
        all.extend(["--show", "tenant.id"]);
        let out = console(&path, &all);
        for tenant in ["t0", "t1", "t2"] {
            let want = (0..91)
                .filter(|i| !(name == "c.csv" && *i == 0) && format!("t{}", i % 3) == tenant)
                .count();
            assert!(
                out.lines().any(|l| l.starts_with(tenant)
                    && l.split('|').nth(1).unwrap().trim() == want.to_string()),
                "{name} {tenant} {want}\n{out}"
            );
        }
    }
}

/// Columns whose meaning is not proven stay under a number, and a foreign call in an application log does not become
/// a request.
#[test]
fn nothing_is_guessed() {
    let dir = temp();
    let write = |name: &str, line: &dyn Fn(usize) -> String| {
        file(
            &dir,
            name,
            (0..40).map(|i| line(i) + "\n").collect::<String>(),
        )
    };
    let start = |i: usize| format!("192.0.2.{i} - - [31/Dec/2026:10:{i:02}:00 +0000]");
    let path = write("upstream.log", &|i| {
        let upstream = if i % 5 == 0 { 504 } else { 200 };
        format!(
            "{} \"GET /a HTTP/1.1\" 200 {upstream} {}",
            start(i),
            1000 + i
        )
    });
    let out = console(&path, &["--show", "field 8", "--top", "1"]);
    assert!(out.contains("| ") && out.contains("10"), "{out}");
    // this log has no sizes, and a zero is not passed off as them
    assert!(!out.contains("0 B"), "{out}");
    let path = write("body.log", &|i| {
        format!(
            "{} \"POST /a HTTP/1.1\" 200 {} \"id={i}&name=x\"",
            start(i),
            1000 + i
        )
    });
    let out = console(
        &path,
        &["--show", "requests", "--filter", "referer = (none)"],
    );
    assert!(out.contains("40 requests"), "{out}");
    let path = write("app.log", &|i| {
        format!("2026-12-31 10:00:{i:02} INFO api: \"GET http://pay.example/x\" returned 502")
    });
    let out = console(&path, &["--show", "source"]);
    assert!(out.contains("api") && out.contains("40"), "{out}");
}
