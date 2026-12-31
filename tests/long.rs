//! Длинные строки: разбор идёт один раз по каждому байту. Сравниваются 128 КБ с 512 КБ того же вида: при линейном
//! разборе вторая строка дороже вчетверо, при квадратичном в 16 раз. Само время ни с чем не сравнивается.

mod common;

use logutil::data::batch::Parser;
use logutil::format::detect::detect;
use logutil::format::time::Clock;
use logutil::search::Finder;
use logutil::ui::app::Window;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Растёт ли время быстрее длины. Помехи только удлиняют, поэтому берётся лучшее время, а при подозрении замер
/// повторяется: настоящий квадрат останется и в лучшем из многих. Ответ: оба времени, если растёт.
fn grows(mut short: impl FnMut(), mut long: impl FnMut()) -> Option<(Duration, Duration)> {
    let time = |work: &mut dyn FnMut()| {
        let from = Instant::now();
        work();
        from.elapsed()
    };
    let (mut a, mut b) = (Duration::MAX, Duration::MAX);
    for _ in 0..15 {
        a = a.min(time(&mut short));
        b = b.min(time(&mut long));
        // пара миллисекунд это шум, а не рост
        if b <= a * 8 + Duration::from_millis(3) {
            return None;
        }
    }
    Some((a, b))
}

#[test]
fn time_grows_with_length_only() {
    let base64: String = (0..997u32)
        .map(|i| {
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
                [(i * 31 % 64) as usize] as char
        })
        .collect();
    let fill = |unit: &str, len: usize| unit.repeat(len / unit.len() + 1)[..len].to_string();
    let units = [
        base64.as_str(),
        "/",
        "a/",
        "\"",
        "{",
        "[",
        "\\",
        " ",
        "7",
        "=",
        "a=",
        ": ",
        "\\\"",
        "{\"",
        "GET /",
        " /",
        "\t",
        "%",
        "\\x",
        ",",
        "|",
        "- ",
        " HTTP/",
        "\" \"",
        "http://",
        "a b/c ",
    ];
    // начало строки задаёт формат, хвост может быть любым
    let heads: [(&str, &str, Option<&str>); 10] = [
        ("2026-12-31 10:00:00 INFO app: ", "", None),
        ("", "", None),
        (
            "192.0.2.1 - - [31/Dec/2026:10:00:00 +0000] \"GET /",
            " HTTP/1.1\" 200 5 \"-\" \"x\"",
            None,
        ),
        (
            "192.0.2.1 - - [31/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" 200 5 \"-\" \"",
            "\"",
            None,
        ),
        (
            "192.0.2.1 - \"k|1\" [31/Dec/2026:10:00:00 +0000] 0.001 \"h\" \"GET / HTTP/1.1\" 443 200 5 \"-\" \"x\" \"-\" - \"",
            "\" rt=0.001  \"-\"",
            None,
        ),
        (
            "{\"time\":\"2026-12-31T10:00:00Z\",\"level\":\"info\",\"msg\":\"",
            "\"}",
            None,
        ),
        ("time=2026-12-31T10:00:00Z level=info msg=\"", "\"", None),
        (
            "{\"log\":\"",
            "\\n\",\"stream\":\"stdout\",\"time\":\"2026-12-31T10:00:00.123456789Z\"}",
            None,
        ),
        (
            "2026-12-31 10:00:00 [",
            "] text: more",
            Some("$time [$module] $source: $message"),
        ),
        (
            "192.0.2.1 | ",
            " | 200 | GET | /a",
            Some("$ip | $x | $status | $method | $url"),
        ),
    ];
    let (mut slow, dir) = (Vec::new(), common::temp());
    for (head, tail, format) in heads {
        let config = format.map_or_else(common::built_in, |line| {
            common::own(
                &dir,
                &format!("[[format]]\nname = \"own\"\nline = '{line}'\n"),
            )
        });
        let clock = || Clock::new(common::utc(), 0);
        // формат выбирается по обычным строкам и по длинным
        let short = format!("{head}short{tail}\n").repeat(30);
        for unit in units {
            let line = |len: usize| format!("{head}{}{tail}\n", fill(unit, len));
            let (one, two) = (line(128 << 10), line(512 << 10));
            let reader = Arc::new(detect(short.as_bytes(), &[], &config, None, &mut clock()));
            let parser = || Parser::new(reader.clone(), config.checks.clone(), clock());
            let parse = |text: &str| assert!(parser().parse(text.as_bytes(), 0).bytes > 0);
            let choosing = |text: &str| {
                assert!(
                    !detect(text.as_bytes(), &[], &config, None, &mut clock())
                        .formats
                        .is_empty()
                )
            };
            // образец для выбора формата не длиннее 256 КБ
            let (part, sample) = (line(64 << 10), line(256 << 10));
            for (step, found) in [
                ("parsing", grows(|| parse(&one), || parse(&two))),
                ("detection", grows(|| choosing(&part), || choosing(&sample))),
            ] {
                if let Some((a, b)) = found {
                    slow.push(format!("{step} of {head:.30?} + {unit:.10?} as {}: {a:?}, four times as long {b:?}", reader.name()));
                }
            }
        }
    }
    let search = Finder::new("union select").unwrap();
    for unit in units {
        let (one, two) = (fill(unit, 128 << 10), fill(unit, 512 << 10));
        let find = |text: &str| assert!(!search.is_match(text.as_bytes()));
        let wrap = |text: &str| assert!(!logutil::text::wrap(text, 100).is_empty());
        for (step, found) in [
            ("search", grows(|| find(&one), || find(&two))),
            ("wrapping", grows(|| wrap(&one), || wrap(&two))),
        ] {
            if let Some((a, b)) = found {
                slow.push(format!(
                    "{step} of {unit:.10?}: {a:?}, four times as long {b:?}"
                ));
            }
        }
    }
    assert!(slow.is_empty(), "\n{}", slow.join("\n"));
}

/// Запись в мегабайт открывается в подробностях, и каждая строка окна не держит её копию.
#[test]
fn details_of_a_long_record() {
    let dir = common::temp();
    let path = common::file(
        &dir,
        "a.log",
        format!(
            "2026-12-31 10:00:00 INFO app: {}\n",
            "word /".repeat(170_000)
        ),
    );
    let mut screen = common::screen::Screen::whole(&path);
    screen.keys("2 Enter");
    screen.has("Message");
    let Some(Window::Record(record)) = screen.app.windows.last() else {
        panic!("no window")
    };
    let raw: Vec<_> = record
        .lines
        .iter()
        .filter(|l| l.raw && !l.text.is_empty())
        .collect();
    assert!(raw.len() > 7000, "{}", raw.len());
    assert!(
        raw.windows(2)
            .all(|w| std::rc::Rc::ptr_eq(&w[0].copy, &w[1].copy))
    );
    assert_eq!(
        raw[0].copy.len(),
        std::fs::metadata(&path).unwrap().len() as usize - 1
    );
}
