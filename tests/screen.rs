//! Scenarios: a file is read, parsed and shown. What a person sees is checked.

mod common;

use common::screen::{Screen, find, mouse};
use common::{counts, file, log, manifest, own, plan, settings, temp};
use crossterm::event::{MouseButton, MouseEventKind};
use logutil::blocks::list::Item;
use logutil::checks::attacks::Threat;
use logutil::data::condition::{Condition, Measure, Op};
use logutil::data::row::{ATTACKS, Column, Kind};
use logutil::data::view::{Query, View, Want};
use logutil::format::meaning::NO_TIME;
use logutil::mode::Settings;
use logutil::text::number;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

/// Every log is drawn on every tab and in every size, the tab is visible, the numbers in the header are right.
#[test]
fn every_file_on_every_tab() {
    for entry in manifest() {
        let mut screen = Screen::whole(&log(&entry.file));
        let stats = screen.all();
        let head = if stats.messages > stats.requests {
            format!("{} records", number(stats.records()))
        } else {
            format!("{} requests", number(stats.requests))
        };
        for (width, height) in [(200, 60), (120, 40), (80, 24), (60, 14)] {
            screen.size(width, height);
            for tab in 1..=screen.app.suiting().len() {
                // the digits reach nine tabs, the Tab key all of them
                if tab < 10 {
                    screen.write(&tab.to_string());
                } else {
                    screen.keys("Tab");
                }
                screen.keys("Down Right Down Right Down");
                let text = screen.text();
                assert!(
                    tab > 9 || text.lines().nth(1).unwrap().contains(&format!(" {tab} ")),
                    "{} {width}x{height}\n{text}",
                    entry.file
                );
                if width >= 80 {
                    assert!(
                        text.lines().next().unwrap().contains(&head),
                        "{}: {head}\n{text}",
                        entry.file
                    );
                }
                assert!(
                    !text.chars().any(|c| c.is_control() && c != '\n'),
                    "{} tab {tab}",
                    entry.file
                );
                screen.keys("Enter Down Enter Esc Esc Esc");
            }
        }
    }
}

#[test]
fn overview_shows_the_true_top() {
    let mut screen = Screen::whole(&log("nginx.combined.log"));
    screen.size(160, 45);
    for column in [0, 2] {
        for (name, count) in counts(
            plan()
                .iter()
                .map(|r| r[column].split('?').next().unwrap().to_string()),
        )
        .into_iter()
        .take(3)
        {
            // a TLS request to an open port is added to the plan, it has no address
            let row = |l: &str| {
                l.split('│').any(|part| {
                    part.split_whitespace()
                        .take(2)
                        .eq([name.as_str(), &count.to_string()])
                })
            };
            assert!(
                screen.text().lines().any(row),
                "{name} {count} is not in the top\n{}",
                screen.text()
            );
        }
    }
    screen.has("LIVE");
    screen.has("nginx.combined.log");
    // --top works on the screen too
    let mut screen = Screen::ready(Settings {
        top: Some(3),
        ..settings(&log("nginx.combined.log"))
    });
    screen.keys("End");
    assert_eq!(screen.list().len, 3);
}

#[test]
fn search_takes_every_letter_and_finds_what_grep_finds() {
    let path = log("caddy.json.log");
    let source = std::fs::read_to_string(&path).unwrap().to_lowercase();
    let mut screen = Screen::whole(&path);
    screen.keys("2 /");
    for word in ["qtdT", "Googlebot", "union", "чай", "q", "нет такого"] {
        screen.write(word);
        // on the screen the address is decoded, in the file it is in per cent signs: what is visible is what is
        // looked for
        let percent: String = word
            .to_lowercase()
            .bytes()
            .map(|b| {
                if b.is_ascii() {
                    (b as char).to_string()
                } else {
                    format!("%{b:02x}")
                }
            })
            .collect();
        let want = source
            .lines()
            .filter(|l| l.contains(&word.to_lowercase()) || l.contains(&percent))
            .count();
        screen.has(&format!("/{word}█"));
        screen.has(&format!("{want} found"));
        assert_eq!(screen.rows().len(), want, "{word}");
        while !screen.list().find.is_empty() {
            screen.keys("Backspace");
        }
    }
    let all = screen.store().data.len() as usize;
    assert_eq!(screen.rows().len(), all);
    // Enter leaves the field, letters are commands again; Esc clears the search
    screen.write("union").keys("Enter ? Esc");
    screen.has("/union");
    let (x, y) = find(&screen.buffer, "UNION")
        .or_else(|| find(&screen.buffer, "union+"))
        .or_else(|| find(&screen.buffer, "union%"))
        .unwrap_or_else(|| screen.find("union"));
    assert!(y > 1 && x > 1);
    screen.keys("Esc");
    assert!(screen.list().find.is_empty() && screen.rows().len() == all);
}

#[test]
fn copy_takes_exactly_the_selected_line() {
    let path = log("nginx.combined.log");
    let source = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = source.lines().rev().collect();
    let mut screen = Screen::whole(&path);
    screen.keys("2 PgDn PgDn Down y");
    let at = screen.list().at;
    assert!(at > 40);
    assert_eq!(screen.copied(), lines[at]);
    screen.has("Copied: ");
    screen.keys("1 Right Down c");
    let top = counts(
        plan()
            .iter()
            .map(|r| r[2].split('?').next().unwrap().to_string()),
    );
    let copied = screen.copied();
    assert!(top[..4].iter().any(|(url, _)| *url == copied), "{copied}");
    *screen.broken_clipboard.borrow_mut() = true;
    screen.keys("y");
    screen.has("Cannot copy: no display");
}

/// The filter works on all tabs, and the numbers match a count over the records.
#[test]
fn filter_changes_every_tab() {
    let mut screen = Screen::whole(&log("traefik.json.log"));
    screen.keys("3 Down");
    let Some(Item::Group(condition @ Condition::Value(Column::Client, _, client))) =
        screen.app.selected()
    else {
        panic!("no client")
    };
    let store = screen.store();
    let name = String::from_utf8_lossy(store.names[Column::Client].get(client)).into_owned();
    let rows: Vec<_> = (0..store.data.len())
        .map(|i| store.data.row(i))
        .filter(|r| condition.matches(r))
        .collect();
    let errors = rows.iter().filter(|r| r.status >= 400).count() as u64;
    let slow = rows.iter().map(|r| r.duration).max().unwrap();
    screen.keys("f");
    screen.has("Filter ");
    screen.has(&format!("client = {name}"));
    screen.has(&format!("{} requests", rows.len()));
    let stats = screen.app.stats();
    assert_eq!(
        (
            stats.requests,
            stats.errors(),
            stats.durations.max,
            stats[Column::Client].unique()
        ),
        (rows.len() as u64, errors, slow, 1)
    );
    screen.keys("7");
    screen.has(&logutil::text::duration(slow));
    screen.keys("2");
    assert_eq!(screen.rows().len(), rows.len());
    // the second condition narrows the first one, Esc removes them one by one
    screen.keys("1 Right f");
    assert_eq!(screen.app.filter.len(), 2);
    screen.keys("Esc");
    assert_eq!(screen.app.stats().requests, rows.len() as u64);
    screen.keys("Esc");
    screen.hasnt("Filter ");
    assert_eq!(screen.app.stats().requests, screen.all().requests);
}

/// A query to the records gives the same as simply going through them.
#[test]
fn queries_match_brute_force() {
    let screen = Screen::whole(&log("caddy.json.log"));
    let store = screen.store();
    let first = store.stats.first;
    let status = |op, than| Condition::Measure(Measure::Status, op, than);
    for conditions in [
        vec![Condition::Measure(Measure::Class, Op::Is, 4)],
        vec![status(Op::Is, 404), Condition::Errors],
        vec![status(Op::Not, 200)],
        vec![
            status(Op::AtLeast, 500),
            Condition::Measure(Measure::Size, Op::Less, 1000),
        ],
        vec![
            Condition::is(Column::Client, 0),
            Condition::Time(first, first + 60_000),
        ],
        vec![Condition::is(Column::Bot, 1)],
        vec![Condition::Bots],
        vec![Condition::Attack(ATTACKS)],
        vec![Condition::Unparsed],
    ] {
        for text in ["", "GOOGLE"] {
            let mut view = View::new(
                Query {
                    conditions: conditions.clone(),
                    text: text.into(),
                    want: Want::Stats,
                },
                store,
            );
            view.wait(store);
            let mut list = View::new(
                Query {
                    want: Want::List,
                    ..view.query.clone()
                },
                store,
            );
            list.wait(store);
            let want: Vec<u32> = (0..store.data.len())
                .rev()
                .filter(|&i| {
                    let row = store.data.row(i);
                    let raw = store.data.text(&row, usize::MAX).unwrap();
                    conditions.iter().all(|c| c.matches(&row))
                        && String::from_utf8_lossy(&raw).to_uppercase().contains(text)
                })
                .collect();
            let got: Vec<u32> = (0..list.len()).filter_map(|i| list.at(i)).collect();
            assert_eq!(got, want, "{conditions:?} {text}");
            assert_eq!(
                view.stats.records() + view.stats.unparsed,
                want.len() as u64
            );
            assert_eq!(
                view.stats.errors(),
                want.iter()
                    .filter(|i| store.data.row(**i).status >= 400)
                    .count() as u64
            );
            assert!(
                want.iter()
                    .enumerate()
                    .all(|(at, i)| list.position(*i) == Some(at))
            );
        }
    }
}

#[test]
fn details_show_every_field_and_go_deeper() {
    let mut screen = Screen::whole(&log("traefik.json.log"));
    screen.size(160, 60);
    screen.keys("2 / G o o g l e b o t Enter").keys("Enter");
    for what in [
        "Request ",
        "Time ",
        "Client ",
        "10.77.",
        "Method ",
        "URL ",
        "Status ",
        "Duration ",
        "Bot ",
        "Googlebot",
        "RequestAddr",
        "entryPointName",
        "Line",
    ] {
        screen.has(what);
    }
    // the next record, without closing the window
    let title = screen.line("Request ");
    screen.keys("Right");
    assert_ne!(screen.line("Request "), title);
    // Enter on a client opens the client, and further from there; Esc goes back step by step
    screen.keys("Home Down Enter");
    screen.has("client 10.77.");
    screen.has("sent");
    screen.keys("Enter");
    screen.has(" · url /");
    assert_eq!(screen.app.windows.len(), 3);
    screen.keys("Esc Esc Esc");
    screen.has("/Googlebot");
}

#[test]
fn sorting_by_key_and_by_click() {
    let mut screen = Screen::whole(&log("nginx.timed.log"));
    let order = |screen: &Screen| {
        let page = screen.app.page();
        page.states[page.focus]
            .table
            .lines
            .iter()
            .map(|line| {
                if let Item::Group(Condition::Value(Column::Client, _, id)) = line.item {
                    screen.all()[Column::Client].get(id)
                } else {
                    panic!()
                }
            })
            .collect::<Vec<_>>()
    };
    assert!(order(&screen).is_sorted_by_key(|k| std::cmp::Reverse(k.count)));
    screen.keys("s");
    assert!(order(&screen).is_sorted_by_key(|k| std::cmp::Reverse(k.errors)));
    let at = screen.find("Traffic");
    screen.click(at);
    screen.has("Traffic ↓");
    assert!(order(&screen).is_sorted_by_key(|k| std::cmp::Reverse(k.bytes)));
}

#[test]
fn mouse_works_everywhere() {
    let mut screen = Screen::whole(&log("nginx.combined.log"));
    let at = screen.find("7 Errors");
    screen.click(at);
    screen.has("Error codes");
    let at = screen.find("404 ");
    screen.click(at).click(at);
    screen.has("status 404");
    screen
        .app
        .mouse(mouse(MouseEventKind::Down(MouseButton::Right), 1, 1));
    screen.settle();
    screen.hasnt("status 404");
    // a click inside the details does not close them
    screen.click(at).click(at);
    screen.has("status 404");
    for y in 2..36 {
        screen.click((3, y));
        screen.has("status 404");
    }
    screen.keys("Esc");
    screen.hasnt("status 404");
    // the wheel moves the list under the mouse, and a click after scrolling gets into the visible line
    screen.keys("2");
    for _ in 0..30 {
        screen.app.mouse(mouse(MouseEventKind::ScrollDown, 20, 20));
    }
    screen.settle();
    assert_eq!(screen.list().at, 90);
    let line = screen.text().lines().nth(20).unwrap().to_string();
    screen.click((20, 20));
    screen.keys("y");
    let copied = screen.copied();
    assert!(
        line.contains(copied.split(' ').next().unwrap()),
        "{line}\n{copied}"
    );
}

/// Arrows go through all panels of every tab in both directions at any width, and every key changes something.
#[test]
fn arrows_reach_every_panel() {
    let vhost = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/console/vhost.log");
    for path in [vhost, log("nginx.combined.log"), log("spring-boot.log")] {
        let mut screen = Screen::whole(&path);
        for (width, height) in [
            (200, 60),
            (149, 60),
            (115, 40),
            (94, 60),
            (80, 24),
            (60, 14),
        ] {
            screen.size(width, height);
            for tab in "123456789".chars() {
                screen.write(&tab.to_string());
                let place = |s: &Screen| (s.app.page().focus, s.app.page().hour);
                let panels = screen.app.active();
                let shown: Vec<usize> = screen
                    .app
                    .visible
                    .1
                    .iter()
                    .copied()
                    .filter(|at| screen.app.page().tab.blocks[*at].is_active())
                    .collect();
                assert!(
                    shown.iter().all(|at| panels.contains(at)),
                    "{} {width}x{height} tab {tab}: {shown:?} {panels:?}",
                    path.display()
                );
                for (arrow, end) in [
                    ("Left", panels[0]),
                    ("Right", *panels.last().unwrap()),
                    ("Left", panels[0]),
                ] {
                    let mut seen = vec![place(&screen).0];
                    loop {
                        let before = place(&screen);
                        screen.keys(arrow);
                        if place(&screen) == before {
                            break;
                        }
                        seen.push(place(&screen).0);
                        assert!(
                            screen.app.visible.1.contains(&screen.app.page().focus),
                            "the chosen panel is not drawn\n{}",
                            screen.text()
                        );
                    }
                    assert_eq!(
                        seen.last(),
                        Some(&end),
                        "{} {width}x{height} tab {tab} {arrow}\n{}",
                        path.display(),
                        screen.text()
                    );
                }
            }
        }
    }
}

/// The chart takes its whole width, however many bars there are.
#[test]
fn chart_fills_its_width() {
    let dir = temp();
    let day: String = (0..720).map(|m| format!("192.0.2.1 - - [31/Dec/2026:{:02}:{:02}:00 +0000] \"GET / HTTP/1.1\" {} 1 \"-\" \"x\"\n", m / 60, m % 60, if m % 9 == 0 { 500 } else { 200 })).collect();
    let mut screen = Screen::whole(&file(&dir, "day.log", &day));
    for width in 40..200 {
        screen.size(width, 40);
        let base = screen
            .text()
            .lines()
            .find(|line| line.contains(" 0 █"))
            .unwrap_or_else(|| panic!("{}", screen.text()))
            .to_string();
        let bars = base
            .chars()
            .skip_while(|c| *c != '█')
            .take_while(|c| *c != '│')
            .collect::<String>();
        assert!(
            bars.trim_end().chars().count() + 1 >= bars.chars().count(),
            "{width}\n{}",
            screen.text()
        );
    }
}

/// The screen works in a window of any size: the chosen line is visible while there is space at least for a frame and
/// one line.
#[test]
fn any_size() {
    let mut screen = Screen::whole(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/console/vhost.log"),
    );
    let selected = |s: &Screen| {
        s.buffer
            .content
            .iter()
            .any(|cell| cell.bg == s.app.theme.selected.bg.unwrap())
    };
    for state in [
        "1", "2", "3", "4", "5", "6", "7", "8", "9", "1 Enter", "2 Enter", "1 ?", "1 b", "1 F a",
        "2 / a",
    ] {
        screen.size(100, 40).keys("Esc Esc Esc Esc").keys(state);
        for (width, height) in
            (1..=75).flat_map(|width| (1..=24).map(move |height| (width, height)))
        {
            screen.buffer = Buffer::empty(Rect::new(0, 0, width, height));
            screen.draw();
            // what is typed in the field finds nothing, and the tab of attacks may have no lines in this log
            if width >= 20
                && height >= 5
                && !state.contains(['F', '/'])
                && screen.app.selected_text(100).is_some()
            {
                assert!(
                    selected(&screen),
                    "«{state}» {width}x{height}\n{}",
                    screen.text()
                );
            }
        }
        screen.settle();
    }
}

/// What the log does not have is not on the screen.
#[test]
fn missing_data_is_named() {
    let screen = Screen::whole(&log("nginx.combined.log"));
    screen.has("Bots");
    screen.hasnt("Performance");
    let screen = Screen::whole(&log("apache.common.log"));
    screen.has("Security");
    screen.hasnt("Bots");
    let mut screen = Screen::whole(&log("hostile/empty.log"));
    screen.has("Waiting for new lines");
    screen.keys(
        "2 Enter y f Down End 3 Enter f 4 Enter 5 Enter Right f 6 Enter 7 Enter 8 Enter 9 Enter",
    );
    screen.has("0 requests");
}

#[test]
fn application_log_has_its_own_words() {
    let mut screen = Screen::whole(&log("spring-boot.log"));
    screen.size(160, 45);
    for what in ["Records", "Sources", "Top messages", "Levels", "info"] {
        screen.has(what);
    }
    screen.keys("6");
    screen.has("Error codes");
    screen.has("warn");
    screen.keys("2 Enter");
    for what in ["Source ", "Message ", "Level "] {
        screen.has(what);
    }
}

/// Even single records are visible in the heatmap and the chart, weeks are counted by ISO.
#[test]
fn time_is_shown_truly() {
    let dir = temp();
    let path = dir.path().join("weeks.log");
    let line = |when: &str, status: u16| {
        format!("192.0.2.7 - - [{when} +0000] \"GET / HTTP/1.1\" {status} 5 \"-\" \"x\" rt=0.010\n")
    };
    let mut text = String::new();
    for _ in 0..3000 {
        text += &line("31/Dec/2026:23:59:59", 200);
    }
    text += &line("03/Jan/2027:10:00:00", 500);
    text += &line("04/Jan/2027:10:00:00", 200);
    std::fs::write(&path, text).unwrap();
    let mut screen = Screen::whole(&path);
    screen.keys("5");
    for what in [
        "2026-W53, 12-28",
        "2027-W01, 01-04",
        "2026-12-31 Thu",
        "2027-01-02 Sat",
        "3,001",
    ] {
        screen.has(what);
    }
    // the last hour with records is chosen at once: 4 January, 10 o'clock
    screen.has("2027-01-04 Mon 10:00–11:00   1 record, 0 errors, 5 B");
    screen.keys("Left");
    screen.has("2027-01-04 Mon 09:00–10:00   0 records, 0 errors");
    screen.keys("Right");
    screen.has("2027-01-04 Mon 10:00–11:00   1 record, ");
    screen.keys("Enter");
    screen.has("time 2027-01-04 10:00:00 – 11:00:00");
    screen.keys("Esc 4");
    screen.has("over 3 d 10 h");
    screen.has("max 3,000, min 0");
    screen.keys("7");
    // 3002 records in 3 days and 10 hours, not "per second of the last one"
    screen.has("0.01/s");
}

#[test]
fn security_explains_itself() {
    let mut screen = Screen::whole(&log("nginx.combined.log"));
    screen.keys("6");
    for what in [
        "SQL injection",
        "XSS",
        "Path traversal",
        "Suspicious clients",
        "Requests: ",
    ] {
        screen.has(what);
    }
    screen.keys("Right Enter");
    screen.has("client 10.77.");
    screen.keys("Esc / 7 7 Enter y");
    let copied = screen.copied();
    assert!(copied.starts_with("10.77."), "{copied}");
    // the original line, not what fitted
    screen.keys("Right y");
    let copied = screen.copied();
    assert!(
        std::fs::read_to_string(log("nginx.combined.log"))
            .unwrap()
            .lines()
            .any(|l| l == copied)
    );
}

/// Strange files: how many requests and unrecognised lines, and what matters in them.
#[test]
fn hostile_files() {
    let check = |name: &str, requests: u64, unparsed: Option<u64>| {
        let mut screen = Screen::whole(&log(&format!("hostile/{name}")));
        for tab in "123456789".chars() {
            screen
                .write(&tab.to_string())
                .keys("Enter End Esc Right Enter End Esc");
            assert!(
                !screen.text().chars().any(|c| c.is_control() && c != '\n'),
                "{name} tab {tab}"
            );
        }
        let s = screen.all();
        assert_eq!(
            s.requests, requests,
            "{name}: {} messages, {} unparsed",
            s.messages, s.unparsed
        );
        if let Some(unparsed) = unparsed {
            assert_eq!(s.unparsed + s.messages, unparsed, "{name}");
        }
        screen
    };
    let bad = check("nginx-bad-requests.log", 27, Some(0));
    assert!(bad.all().errors() > 5);
    let mut raw = check("nginx-raw-bytes.log", 27, Some(0));
    assert_eq!(raw.all().errors(), bad.all().errors());
    raw.keys("3");
    // IPv4 inside IPv6 is the same client
    raw.has("2001:db8:85a3::8a2e:370:7334");
    raw.has(" 192.0.2.128 ");
    check("empty.log", 0, Some(0));
    check("no-final-newline.log", 5, Some(0));
    let crlf = check("crlf.log", 50, Some(0));
    assert!(
        (0..crlf.store().names[Column::Agent].len() as u32)
            .all(|i| !crlf.store().names[Column::Agent].get(i).contains(&b'\r'))
    );
    check("bom.log", 10, Some(0));
    check("utf16le.log", 20, Some(0));
    check("nul-bytes.log", 10, Some(0));
    check("latin1.log", 6, Some(0));
    check("long-line-1mb.log", 3, Some(0));
    check("truncated-json.log", 6, Some(2));
    check("deep-json.log", 2, Some(1));
    check("blank-lines.log", 7, Some(0));
    check(
        "gzip.log",
        std::process::Command::new("gzip")
            .arg("-dc")
            .stdin(std::fs::File::open(log("hostile/gzip.log")).unwrap())
            .output()
            .unwrap()
            .stdout
            .split(|c| *c == b'\n')
            .filter(|l| !l.is_empty())
            .count() as u64,
        Some(0),
    );
    let unordered = check("unordered.log", 25, Some(0));
    let (s, data) = (&unordered.all(), &unordered.store().data);
    let times: Vec<i64> = (0..data.len()).map(|i| data.row(i).time).collect();
    assert_eq!(
        (s.first, s.last),
        (*times.iter().min().unwrap(), *times.iter().max().unwrap())
    );
    let zones = check("timezones.log", 8, Some(0));
    let hours: std::collections::BTreeSet<i64> = (0..8)
        .map(|i| zones.store().data.row(i).time / 60_000 % 1440)
        .collect();
    assert!(hours.len() >= 6, "{hours:?}");
    // the year is taken from the modification time of the file: December stays in the previous year
    let dir = temp();
    let path = dir.path().join("year.log");
    std::fs::write(&path, "Dec 31 23:59:58 web01 app: one\nDec 31 23:59:59 web01 app: two\nJan  1 00:00:00 web01 app: three\nJan  1 00:00:02 web01 app: four\n").unwrap();
    let new_year = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_761_600 + 43_200);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(new_year)
        .unwrap();
    let year = Screen::whole(&path);
    assert_eq!(year.all().span_seconds(), Some(4.0));
    assert_eq!(
        Screen::whole(&log("hostile/syslog-new-year.log"))
            .store()
            .data
            .len(),
        6
    );
    let glued = Screen::whole(&log("hostile/docker-partial.log"));
    assert!((0..glued.store().data.len()).any(|i| glued.store().data.row(i).len > 40_000));
    let weird = Screen::whole(&log("hostile/weird-json.log"));
    let data = &weird.store().data;
    // five lines that are not objects stay a continuation of the message before them, not a single byte is lost
    assert_eq!((data.len(), weird.all().unparsed), (9, 0));
    let covered: usize = (0..9).map(|i| data.row(i).len as usize + 1).sum();
    assert_eq!(
        covered as u64,
        std::fs::metadata(log("hostile/weird-json.log"))
            .unwrap()
            .len()
    );
    assert!(data.row(0).kind == Kind::Request && data.row(8).kind == Kind::Request);
    let mixed = Screen::whole(&log("hostile/mixed-formats.log"));
    assert!(mixed.all().requests > 3 && mixed.all().messages > 2 && mixed.all().unparsed == 0);
    let mut ansi = Screen::whole(&log("hostile/ansi-colours.log"));
    ansi.keys("2");
    ansi.hasnt("[32m");
    let mut garbage = Screen::whole(&log("hostile/binary-garbage.log"));
    garbage.keys("2 Enter");
    assert_eq!(garbage.all().requests, 0);
    assert!((0..garbage.store().data.len()).all(|i| garbage.store().data.row(i).time == NO_TIME));
}

/// An own format from `.logutil.toml` is recognised by itself, without options: with names of nginx, of Apache and
/// short ones.
#[test]
fn own_formats() {
    let dir = temp();
    let text: String = (0..30)
        .map(|i| {
            format!(
                "{}|/item/{i}?q=1|0.{:03}|POST|2026-12-31 10:00:{i:02}|host-{}\n",
                if i % 3 == 0 { 503 } else { 200 },
                i + 1,
                i % 2
            )
        })
        .collect();
    let path = file(&dir, "own.log", text);
    for line in [
        "$status|$request_uri|$request_time|$request_method|$time_iso8601|$remote_addr",
        "%>s|%U|%T|%m|%{%Y-%m-%d %H:%M:%S}t|%h",
        "$status|$url|$duration|$method|$time|$ip",
    ] {
        let config = own(
            &dir,
            &format!("[[format]]\nname = \"mine\"\nline = '{line}'\n"),
        );
        for preset in [None, Some("mine".to_string())] {
            let mut screen = Screen::ready(Settings {
                config: config.clone(),
                preset,
                ..settings(&path)
            });
            let s = screen.all();
            assert_eq!(
                (
                    s.requests,
                    s.unparsed,
                    s[Column::Client].unique(),
                    s[Column::Url].unique(),
                    s.statuses[503]
                ),
                (30, 0, 2, 30, 10),
                "{line}"
            );
            assert_eq!(screen.app.format, "mine", "{line}");
            screen.keys("2");
            for what in [
                "host-1",
                "/item/29",
                "POST",
                "503",
                "12-31 10:00:29",
                "30.0 ms",
            ] {
                screen.has(what);
            }
        }
    }
}

/// An ordinary load does not look like an attack, password guessing does.
#[test]
fn ordinary_traffic_is_not_alarming() {
    let dir = temp();
    let mut text = String::new();
    let mut add = |client: u32, times: usize, method: &str, path: &str, status: u16| {
        for i in 0..times {
            text += &format!(
                "192.0.2.{client} - - [31/Dec/2026:10:{:02}:{:02} +0000] \"{method} {} HTTP/1.1\" {status} 5 \"-\" \"Mozilla/5.0\"\n",
                i / 60,
                i % 60,
                path.replace('#', &i.to_string())
            );
        }
    };
    add(1, 200, "GET", "/admin/orders", 200);
    add(2, 200, "POST", "/api/auth/refresh", 200);
    add(8, 200, "POST", "/admin/orders", 302);
    add(3, 400, "GET", "/api/list", 429);
    add(4, 300, "GET", "/img/#.png", 404);
    add(5, 200, "GET", "/login", 200);
    add(6, 200, "POST", "/login", 401);
    add(7, 200, "GET", "/admin", 403);
    std::fs::write(dir.path().join("a.log"), text).unwrap();
    let screen = Screen::whole(&dir.path().join("a.log"));
    let store = &screen.store();
    let found: Vec<(String, bool, bool)> = screen
        .app
        .answers
        .config
        .checks
        .attacks
        .suspects(&store.stats[Column::Client])
        .iter()
        .map(|s| {
            (
                String::from_utf8_lossy(store.names[Column::Client].get(s.client)).into_owned(),
                s.threat == Threat::High,
                s.reasons.iter().any(|r| r.contains("Brute force")),
            )
        })
        .collect();
    let of = |client: u32| {
        found
            .iter()
            .find(|f| f.0 == format!("192.0.2.{client}"))
            .map(|f| (f.1, f.2))
    };
    assert_eq!(
        (of(1), of(2), of(5), of(8)),
        (None, None, None, None),
        "{found:?}"
    );
    assert_eq!(
        (of(3), of(4)),
        (Some((false, false)), Some((false, false))),
        "{found:?}"
    );
    assert_eq!(
        (of(6), of(7)),
        (Some((true, true)), Some((true, true))),
        "{found:?}"
    );
}

/// The message gets the width: columns one can do without are removed.
#[test]
fn messages_can_be_told_apart() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, (0..40).map(|i| format!("2026-12-31 10:00:{i:02} INFO com.example.shop.Orders - Finished waiting for server {}\n", ["alpha", "beta"][i % 2])).collect::<String>()).unwrap();
    let mut screen = Screen::whole(&path);
    for width in [120, 140, 200] {
        screen.size(width, 45);
        for name in ["alpha", "beta"] {
            assert!(
                screen
                    .text()
                    .lines()
                    .any(|l| l.contains("Finished") && l.contains(name)),
                "{width}\n{}",
                screen.text()
            );
        }
    }
}

/// Languages: search, filter, cutting of columns and highlighting, each as it is and in per cent signs inside an
/// address.
#[test]
fn every_language() {
    // a word in the log and how it is looked for; the case does not matter where characters have one
    let words = [
        ("ΟΔΟΣ", "οδοσ"),
        ("λόγος", "ΛΌΓΟΣ"),
        ("straße", "STRAßE"),
        ("İstanbul", "İSTANBUL"),
        ("чай", "ЧАЙ"),
        ("日本語テスト", "本語"),
        ("中文搜索", "搜索"),
        ("مرحبا", "رحب"),
        ("שלום", "לום"),
        ("हिन्दी", "हिन्दी"),
        ("ภาษาไทย", "ไทย"),
        ("👩‍👩‍👧family", "👩‍👩‍👧"),
        ("ﬁancé", "ANCÉ"),
        ("e\u{301}tude", "E\u{301}TUDE"),
    ];
    let dir = temp();
    let percent = |text: &str, upper: bool| {
        text.bytes()
            .map(|b| {
                if b.is_ascii() {
                    (b as char).to_string()
                } else if upper {
                    format!("%{b:02X}")
                } else {
                    format!("%{b:02x}")
                }
            })
            .collect::<String>()
    };
    for (index, (word, needle)) in words.iter().enumerate() {
        let urls = [
            format!("/a/{word}/x"),
            format!("/b/{}/x", percent(word, true)),
            format!("/c?q={}", percent(word, false)),
            "/d/other/x".into(),
        ];
        let line = |url: &str, client: usize| {
            format!(
                "192.0.2.{client} - - [31/Dec/2026:10:00:0{client} +0000] \"GET {url} HTTP/1.1\" 200 5 \"-\" \"ua\"\n"
            )
        };
        // a long address of the same word: it has to be cut
        let long = format!("/long/{}", word.repeat(60));
        let text: String = urls
            .iter()
            .chain([&long])
            .enumerate()
            .map(|(i, u)| line(u, i + 1))
            .collect();
        let path = dir.path().join(format!("{index}.log"));
        std::fs::write(&path, text).unwrap();
        let mut screen = Screen::whole(&path);
        screen.keys("2 /").write(needle);
        assert_eq!(
            screen.rows().len(),
            4,
            "{word} by {needle}\n{}",
            screen.text()
        );
        // the match is highlighted in at least three short addresses
        let marked = |screen: &Screen, y: u16| {
            (0..screen.buffer.area.width)
                .filter(|x| screen.buffer[(*x, y)].bg != screen.buffer[(1, y)].bg)
                .count()
        };
        let rows: Vec<u16> = (0..screen.buffer.area.height)
            .filter(|y| {
                marked(&screen, *y) > 0
                    && screen
                        .text()
                        .lines()
                        .nth(*y as usize)
                        .unwrap()
                        .contains("12-31 10:00:0")
            })
            .collect();
        assert!(rows.len() >= 3, "{word}: {rows:?}\n{}", screen.text());
        screen.keys("Enter Esc");
        // the right frame stands at its place, whatever is in the line
        for width in [60, 77, 120, 141] {
            screen.size(width, 30);
            for y in 3..27 {
                let edge = screen.buffer[(width - 1, y)].symbol();
                assert!(
                    matches!(edge, "│" | "┃" | "╯" | "╮" | "┤"),
                    "{word} at {width}, line {y}: {edge:?}\n{}",
                    screen.text()
                );
            }
        }
        screen.size(140, 45);
        screen
            .keys("F")
            .write(&format!("url contains {needle}"))
            .keys("Enter");
        // the fourth address has the word in its parameters, this is a separate field
        assert_eq!(screen.app.stats().requests, 3, "{word}");
        screen
            .keys("Esc F")
            .write(&format!("arg.q contains {needle}"))
            .keys("Enter");
        assert_eq!(screen.app.stats().requests, 1, "{word}");
    }
}

/// The filter being typed and the answer to it are visible also where there is no space for the line of details.
#[test]
fn typing_is_seen_on_a_low_screen() {
    let mut screen = Screen::whole(&log("nginx.combined.log"));
    for (width, height) in [(24, 6), (30, 8), (100, 8), (100, 5)] {
        // the answer to the previous key does not hinder the typing
        screen.size(width, height).keys("y F").write("status !=");
        screen.has("status !=");
        screen.keys("Enter");
        screen.has("has no va");
        screen.write(" 200").keys("Enter");
        screen.hasnt("has no va");
        assert_eq!(screen.app.filter.len(), 1);
        screen.keys("Esc");
        assert!(screen.app.filter.is_empty());
    }
}

/// The window of formats has no equal answers.
#[test]
fn equal_formats_are_listed_once() {
    let mut screen = Screen::whole(&log("nginx.combined.log"));
    screen.keys("p");
    let text = screen.text();
    let notes: Vec<&str> = text
        .lines()
        .filter_map(|line| Some(&line[line.find("% ")? - 3..line.find(" fields")?]))
        .collect();
    let unique: std::collections::HashSet<_> = notes.iter().collect();
    assert!(!notes.is_empty() && unique.len() == notes.len(), "{text}");
}
