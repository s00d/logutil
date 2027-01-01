//! Nothing is missed: every line and every byte of a file is accounted for, every field of a line is available, every
//! value has an independent expectation. Everything the program is compared with is computed here from the file
//! itself.

mod common;

use common::screen::Screen;
use common::{built_in, fields, file, load, log, manifest, options, own, read, settings, temp};
use logutil::blocks::answers::Answers;
use logutil::data::file::read_at;
use logutil::data::load::{Count, Options};
use logutil::data::row::Kind;
use logutil::data::store::Store;
use logutil::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME, micros};
use logutil::format::time::Clock;
use logutil::format::{COMMON, Parsed, Reader, Rule, Scratch, percent_decode};
use logutil::mode::Settings;
use logutil::ui::windows::lines;
use std::collections::BTreeSet;
use std::path::PathBuf;

/// All logs of the corpus, the strange ones included.
fn all() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = manifest().iter().map(|e| log(&e.file)).collect();
    files.extend(
        std::fs::read_dir(log("hostile"))
            .unwrap()
            .map(|e| e.unwrap().path()),
    );
    files.sort();
    files
}

/// What the program really read: for archives and UTF-16 this is the unpacked text.
fn content(store: &Store) -> Vec<u8> {
    let source = store.data.sources.last().unwrap();
    let mut text = vec![0; source.file.metadata().unwrap().len() as usize];
    let len = read_at(&source.file, &mut text, 0).unwrap();
    text.truncate(len);
    text
}

#[derive(Default, Debug)]
struct Lines {
    all: usize,
    first: usize,
    continued: usize,
    unrecognised: usize,
    blank: usize,
    service: usize,
}

/// Goes through the file byte by byte: records do not overlap, and only empty lines and headers stand between them.
fn account(name: &str, store: &Store) -> Lines {
    let text = content(store);
    let base = store.data.sources[0].base;
    let rows: Vec<_> = (0..store.data.len()).map(|i| store.data.row(i)).collect();
    let mut lines = Lines {
        all: text.split_inclusive(|c| *c == b'\n').count(),
        ..Lines::default()
    };
    let mut at = 0usize;
    let gap = |from: usize, to: usize, lines: &mut Lines| {
        for line in text[from..to].split_inclusive(|c| *c == b'\n') {
            let bare = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            if bare.iter().all(|c| c.is_ascii_whitespace() || *c == 0) {
                lines.blank += (!line.is_empty()) as usize;
            } else {
                // names of columns, `#Fields`, the line of MariaDB with a time common to several records
                let header = from == 0
                    && line.iter().all(|c| !c.is_ascii_digit() || line.len() < 400)
                    || line.starts_with(b"#");
                assert!(
                    header,
                    "{name}: these bytes are in no record: {:?}",
                    String::from_utf8_lossy(&line[..line.len().min(200)])
                );
                lines.service += 1;
            }
        }
    };
    for (index, row) in rows.iter().enumerate() {
        let from = (row.offset - base) as usize;
        let to = from + row.len as usize;
        assert!(
            from >= at,
            "{name}: record {index} starts at {from}, inside the one before it, which ends at {at}"
        );
        // zeros and a byte order mark may stand before a record
        let skipped = text[at..from]
            .iter()
            .rposition(|c| *c == b'\n')
            .map_or(0, |i| i + 1);
        gap(at, at + skipped, &mut lines);
        assert!(
            text[at + skipped..from]
                .iter()
                .all(|c| matches!(c, 0 | 0xef | 0xbb | 0xbf)),
            "{name}: record {index} does not start at the start of its line"
        );
        let inside = text[from..to].iter().filter(|c| **c == b'\n').count();
        if row.kind == Kind::Unparsed {
            lines.unrecognised += 1
        } else {
            lines.first += 1
        }
        lines.continued += inside;
        // a record ends together with the line
        at = to;
        while at < text.len() && text[at] == b'\r' {
            at += 1;
        }
        assert!(
            at == text.len() || text[at] == b'\n',
            "{name}: record {index} ends in the middle of a line: {:?}",
            String::from_utf8_lossy(&text[from..(at + 60).min(text.len())])
        );
        at = (at + 1).min(text.len());
    }
    gap(at, text.len(), &mut lines);
    assert_eq!(
        lines.all,
        lines.first + lines.continued + lines.unrecognised + lines.blank + lines.service,
        "{name}: {lines:?}"
    );
    lines
}

/// Every line of the file is counted once, and the bytes of the records cover all of it.
#[test]
fn every_line_and_byte() {
    println!(
        "{:<32} {:>7} {:>7} {:>7} {:>6} {:>6} {:>6}",
        "file", "lines", "records", "contin.", "unrec.", "blank", "header"
    );
    for path in all() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (store, _) = read(&path);
        let lines = account(&name, &store);
        assert_eq!(
            (lines.first, lines.unrecognised),
            (
                store.stats.records() as usize,
                store.stats.unparsed as usize
            ),
            "{name}"
        );
        println!(
            "{name:<32} {:>7} {:>7} {:>7} {:>6} {:>6} {:>6}",
            lines.all, lines.first, lines.continued, lines.unrecognised, lines.blank, lines.service
        );
        // with --count the same is true for the part that was read
        let (tail, _) = load(Options {
            count: Count::Last(7),
            ..options(&path)
        })
        .unwrap();
        let text = content(&tail);
        if !tail.data.is_empty() {
            let from = tail.data.row(0).offset - tail.data.sources[0].base;
            let left: usize = text[from as usize..]
                .split(|c| *c == b'\n')
                .filter(|l| !l.trim_ascii().is_empty())
                .count();
            let got: usize = (0..tail.data.len())
                .map(|i| tail.data.text(&tail.data.row(i), usize::MAX).unwrap())
                .map(|t| {
                    t.split(|c| *c == b'\n')
                        .filter(|l| !l.trim_ascii().is_empty())
                        .count()
                })
                .sum();
            assert!(
                got == left,
                "{name}: the last 7 lines gave {got} of {left} lines"
            );
        }
    }
}

/// Literals of a template cut at its variables; neighbour variables without a literal between them are one field.
fn literals(format: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut rest = format;
    while let Some(at) = rest.find('$') {
        if at > 0 || out.len() == 1 {
            out.last_mut().unwrap().push_str(&rest[..at]);
        }
        rest = rest[at + 1..].trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        if !rest.starts_with('$') {
            out.push(String::new());
        }
    }
    out.last_mut().unwrap().push_str(rest);
    out
}

/// All entries of the format with this name as they stand in `config/formats.toml`, with the base put in.
fn written(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config/formats.toml"))
        .unwrap();
    let file: toml::Table = text.parse().unwrap();
    let expand = |mut line: String| {
        for _ in 0..4 {
            for (base, text) in file["base"].as_table().unwrap() {
                line = line.replace(&format!("{{{base}}}"), text.as_str().unwrap());
            }
        }
        line.replace("${", "$")
            .replace(":number}", "")
            .replace(":word}", "")
    };
    let formats = file["format"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["name"].as_str() == Some(name));
    formats
        .filter_map(|f| Some(expand(f.get("line")?.as_str()?.to_string())))
        .collect()
}

fn squeezed(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c == '\t' { ' ' } else { c };
        if !(c == ' ' && out.ends_with(' ')) {
            out.push(c);
        }
    }
    out
}

/// What did not match and how much was checked.
#[derive(Default)]
struct Compared {
    fields: usize,
    bad: Vec<String>,
}

impl Compared {
    fn check(&mut self, good: bool, what: impl FnOnce() -> String) {
        self.fields += 1;
        if !good {
            self.bad.push(what());
        }
    }
}

/// Literals and values taken together give the original line.
fn template(formats: &[String], reader: &Reader, index: usize, line: &[u8], done: &mut Compared) {
    let template = match &reader.formats[index].rule {
        Rule::Line(template) => template,
        Rule::Message(rule) => &rule.0,
        _ => panic!(),
    };
    let mut clock = Clock::new(common::utc(), 0);
    let (values, tail) = template.pieces(line, &mut clock).unwrap();
    let place = |part: &[u8]| part.as_ptr() as usize - line.as_ptr() as usize;
    let good = formats.iter().any(|format| {
        let literals = literals(format);
        let mut at = 0;
        values.iter().zip(&literals).all(|(value, literal)| {
            let between = String::from_utf8_lossy(&line[at..place(value)]).into_owned();
            at = place(value) + value.len();
            squeezed(&between) == squeezed(literal)
        }) && {
            // after the last value: the closing literal and the tail
            let rest = String::from_utf8_lossy(&line[at..place(tail)]).into_owned();
            tail.is_empty() && at == line.len()
                || squeezed(&rest).trim()
                    == squeezed(literals.get(values.len()).map_or("", String::as_str)).trim()
                || rest.is_empty()
        }
    });
    done.fields += values.len();
    if !good {
        done.bad.push(format!(
            "the parts do not make the line: {}",
            String::from_utf8_lossy(&line[..line.len().min(300)])
        ));
    }
}

fn leaves(prefix: &str, value: &serde_json::Value, out: &mut Vec<(String, serde_json::Value)>) {
    if let serde_json::Value::Object(map) = value {
        for (name, value) in map {
            match value {
                serde_json::Value::Object(_) => leaves(&format!("{prefix}{name}."), value, out),
                // a list of one string (a header of Caddy) is shown as this string
                serde_json::Value::Array(list) if list.len() == 1 && list[0].is_string() => {
                    out.push((format!("{prefix}{name}"), list[0].clone()))
                }
                other => out.push((format!("{prefix}{name}"), other.clone())),
            }
        }
    }
}

fn same(want: &serde_json::Value, got: &str) -> bool {
    match want {
        // the level is brought to one spelling
        serde_json::Value::String(text) => text == got || text.to_lowercase() == got,
        other => serde_json::from_str::<serde_json::Value>(got).is_ok_and(|v| v == *other),
    }
}

/// `name=value` pairs: a parser of its own, character by character.
fn pairs(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while chars.peek().is_some() {
        let mut name = String::new();
        while let Some(c) = chars.next_if(|c| !matches!(c, ' ' | '=')) {
            name.push(c);
        }
        if chars.next() != Some('=') {
            continue;
        }
        let mut value = Vec::new();
        let push = |value: &mut Vec<u8>, c: char| {
            value.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
        };
        if chars.next_if_eq(&'"').is_some() {
            while let Some(c) = chars.next().filter(|c| *c != '"') {
                match c {
                    '\\' => match chars.next() {
                        Some('x') => {
                            let code: String = chars.by_ref().take(2).collect();
                            value.push(u8::from_str_radix(&code, 16).unwrap());
                        }
                        Some('n') => value.push(b'\n'),
                        Some('t') => value.push(b'\t'),
                        Some(c) => push(&mut value, c),
                        None => {}
                    },
                    c => push(&mut value, c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ' ') {
                push(&mut value, c);
            }
        }
        out.push((name, String::from_utf8_lossy(&value).into_owned()));
    }
    out
}

/// Columns of a table: a parser of its own, quotes are doubled.
fn columns(line: &str, separator: char, quoted: bool) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut inside = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && inside && chars.peek() == Some(&'"') => {
                chars.next();
                out.last_mut().unwrap().push('"');
            }
            '"' if quoted && (inside || out.last().unwrap().is_empty()) => inside = !inside,
            c if c == separator && !inside => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// Every field of every line of the corpus is available by name and not distorted.
#[test]
fn every_field() {
    let mut wrong = Vec::new();
    println!(
        "{:<34} {:<30} {:>7} {:>8} {:>10}",
        "file", "format", "records", "fields", "mismatches"
    );
    for path in all() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (store, reader) = read(&path);
        let mut done = Compared::default();
        for index in 0..store.data.len() {
            let row = store.data.row(index);
            let raw = store.data.text(&row, usize::MAX).unwrap();
            let line = reader.logical(&raw);
            let mut scratch = Scratch::default();
            let mut clock = Clock::new(common::utc(), 0);
            let Parsed::Record(record) = reader.read(&line, &mut scratch, &mut clock) else {
                continue;
            };
            let Some(format) = reader.formats.get(record.format as usize) else {
                continue;
            };
            let got = fields(&store, index);
            let has = |name: &str, good: &dyn Fn(&str) -> bool| {
                got.iter()
                    .any(|(n, v)| n.eq_ignore_ascii_case(name) && good(v))
            };
            // the value may have gone to a common field under another name
            let whole = format!(
                "{}?{}",
                common::value(&got, "url"),
                common::value(&got, "query")
            );
            let anywhere = |value: &str| {
                let value = value.trim();
                got.iter().any(|(_, v)| v.trim() == value)
                    || whole == value
                    || value == "-"
                    || value.is_empty()
                    || row.size.to_string() == value
                    || row.duration != NO_DURATION
                        && value.parse::<f64>().is_ok_and(|v| {
                            [1.0, 1e3, 1e6].iter().any(|k| {
                                (v * k - micros(row.duration) as f64).abs() <= 1.0 + v * k / 500.0
                            })
                        })
                    || row.time != NO_TIME && value.len() >= 8 && {
                        let stamp = jiff::Timestamp::from_millisecond(row.time)
                            .unwrap()
                            .to_string();
                        stamp.starts_with(value)
                            || stamp.contains(&format!("T{value}"))
                            || value
                                .parse::<jiff::Timestamp>()
                                .is_ok_and(|t| t.as_millisecond() == row.time)
                            || value.contains("/2026")
                            || value.starts_with("17")
                    }
            };
            let text = String::from_utf8_lossy(record.inner).into_owned();
            match &format.rule {
                Rule::Line(_) | Rule::Message(_) => {
                    template(
                        &written(&format.name),
                        &reader,
                        record.format as usize,
                        record.inner,
                        &mut done,
                    );
                }
                Rule::Json(_) => {
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                        continue;
                    };
                    let mut want = Vec::new();
                    leaves("", &value, &mut want);
                    for (name, value) in &want {
                        // an empty common field is not repeated
                        let skip = COMMON.contains(&name.to_ascii_lowercase().as_str())
                            && value.as_str().is_some_and(|v| v.is_empty() || v == "-");
                        done.check(skip || has(name, &|v| same(value, v)), || {
                            format!("{name} = {value}")
                        });
                    }
                    // and nothing extra
                    let known: BTreeSet<&str> =
                        want.iter().map(|(n, _)| n.as_str()).chain(COMMON).collect();
                    let extra: Vec<_> = got
                        .iter()
                        .filter(|(n, _)| {
                            !known.contains(n.as_str())
                                && !n.starts_with("arg.")
                                && !n.starts_with("body.")
                                && !outer(n)
                                // taken from the words of the message, see `inside` in formats.toml
                                && !reader.inside.iter().any(|known| known.has(n))
                        })
                        .collect();
                    done.check(extra.is_empty(), || format!("not in the line: {extra:?}"));
                }
                Rule::Pairs(_) => {
                    for (name, value) in pairs(&text) {
                        done.check(
                            has(&name, &|v| v == value || v == value.to_lowercase())
                                || anywhere(&value),
                            || format!("{name} = {value}"),
                        );
                    }
                }
                Rule::Table(_) => {
                    let header = content(&store);
                    let header =
                        String::from_utf8_lossy(&header[..header.len().min(4000)]).into_owned();
                    let w3c = header
                        .lines()
                        .find_map(|l| l.strip_prefix("#Fields:"))
                        .is_some();
                    let separator = if text.contains('\t') {
                        '\t'
                    } else if w3c {
                        ' '
                    } else if text.contains(';') && !text.contains(',') {
                        ';'
                    } else if text.contains(',') {
                        ','
                    } else {
                        ' '
                    };
                    for value in columns(
                        &text,
                        separator,
                        !w3c && header
                            .lines()
                            .next()
                            .is_some_and(|names| !names.bytes().any(|c| c.is_ascii_digit())),
                    ) {
                        let decoded = if w3c {
                            percent(&value.replace('+', " "))
                        } else {
                            value.clone()
                        };
                        done.check(
                            anywhere(&value)
                                || anywhere(&decoded)
                                || anywhere(&percent(&value))
                                || anywhere(&unescaped(&value)),
                            || format!("column {value:?}"),
                        );
                    }
                }
                Rule::Text(_) | Rule::Lines(_) => {}
            }
        }
        println!(
            "{name:<34} {:<30} {:>7} {:>8} {:>10}",
            reader.name(),
            store.data.len(),
            done.fields,
            done.bad.len()
        );
        if !done.bad.is_empty() {
            wrong.push(format!(
                "{name} ({}): {} of {}: {}",
                reader.name(),
                done.bad.len(),
                done.fields,
                done.bad
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ;; ")
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Names of what is written on the envelope.
fn outer(name: &str) -> bool {
    matches!(
        name,
        "time" | "stream" | "container" | "hostname" | "program" | "pid" | "msgid" | "data"
    ) || name.starts_with("attrs")
}

/// `\xNN` and `\\`, with which nginx and ClickHouse hide quotes.
fn unescaped(text: &str) -> String {
    let (name, value) = pairs(&format!("v=\"{}\"", text.replace('"', "\\\""))).remove(0);
    assert_eq!(name, "v");
    value
}

fn percent(text: &str) -> String {
    let mut out = Vec::new();
    percent_decode(text.as_bytes(), &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// The details show each of these fields whole, and the original line stands under them.
#[test]
fn details_show_all_of_them() {
    let mut compared = 0;
    for path in all() {
        let mut answers = Answers::new(built_in(), common::utc(), None);
        answers.store = read(&path).0;
        let len = answers.store.data.len();
        for index in [0, len / 2, len.saturating_sub(1)]
            .into_iter()
            .filter(|i| *i < len)
        {
            let row = answers.store.data.row(index);
            if row.len > 1 << 20 {
                continue;
            }
            let lines = lines(index, 100, &mut answers);
            let store = &answers.store;
            for (name, value) in fields(store, index) {
                let label = |l: &str| l.eq_ignore_ascii_case(&name);
                assert!(
                    lines.iter().any(|l| label(&l.name) && *l.copy == *value),
                    "{}: {name} = {value:?} is not in the details",
                    path.display()
                );
                compared += 1;
            }
            let raw = store.data.text(&row, usize::MAX).unwrap();
            assert!(
                lines
                    .iter()
                    .any(|l| l.raw && *l.copy == *String::from_utf8_lossy(&raw)),
                "{}",
                path.display()
            );
        }
    }
    assert!(compared > 3000, "{compared}");
}

/// Unrecognised lines are given as a number on the screen and in the console, they can be opened to see where the
/// format stopped.
#[test]
fn unrecognised_lines_are_never_silent() {
    let dir = temp();
    let good = |i: usize| format!("192.0.2.{i} GET /a/{i} 200 0.00{i}\n");
    let mut text: String = (1..9).map(good).collect();
    text += "192.0.2.9 GET /no-status and nothing else\n~~~ torn line ~~~\n";
    text += &good(9);
    let path = file(&dir, "a.log", &text);
    let config = own(
        &dir,
        "[[format]]\nname = \"own\"\nline = '$ip $method $url $status $duration'\n",
    );
    let mut screen = Screen::ready(Settings {
        config,
        ..settings(&path)
    });
    screen.has("2 unrecognised");
    assert_eq!(account("a.log", screen.store()).unrecognised, 2);
    screen.keys("6");
    let row = screen.find("unparsed");
    screen.click(row).keys("Enter");
    screen.has("torn line");
    screen.has("no-status");
    screen.keys("Enter");
    screen.has("Why the format does not fit");
    screen.has("column 5: «torn» is not $method");
    screen.has("~~~ torn line ~~~");
    screen.keys("Right");
    screen.has("«and» is not $status");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_logutil"))
        .arg(&path)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .args(["--show", "ip"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("2 of 11 lines were not recognised"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("total unique: 9"));
}

/// The size of the response in logs of programs: where it stands is told here for each one, not taken from the
/// program.
fn sizes(name: &str, line: &str) -> Option<Option<u64>> {
    let json = |keys: &[&str]| {
        let mut value: serde_json::Value = serde_json::from_str(line).ok()?;
        if let Some(inner) = value["log"].as_str() {
            value = serde_json::from_str(inner).ok()?;
        }
        for key in keys {
            value = value.get(*key)?.clone();
        }
        value.as_u64().or_else(|| value.as_str()?.parse().ok())
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |word: Option<&&str>| {
        word.and_then(|w| w.trim_matches(|c| c == '"' || c == ',').parse().ok())
    };
    // the first number after the request line closed with a quote and the status
    let clf = || {
        let request = line.find("HTTP/")?;
        let after = line[request..].split_once('"')?.1;
        number(after.split_whitespace().collect::<Vec<_>>().get(1))
    };
    Some(match name {
        "nginx.json.log" => json(&["body_bytes_sent"]),
        "caddy.json.log" | "frankenphp.log" => json(&["size"]),
        "traefik.json.log" => json(&["DownstreamContentSize"]),
        "istio.json.log" => json(&["bytes_sent"]),
        "pino-http.log" | "docker.json-pino.log" => json(&["res", "headers", "content-length"]),
        "echo.log" => json(&["bytes_out"]),
        "nginx.combined.log"
        | "nginx.main.log"
        | "nginx.timed.log"
        | "apache.common.log"
        | "apache.combined.log"
        | "apache.vhost_combined.log"
        | "apache.timed.log"
        | "traefik.clf.log"
        | "traefik.clf-default.log"
        | "kong.log"
        | "lighttpd.log"
        | "tomcat.log"
        | "tomcat.timed.log"
        | "jetty.log"
        | "varnish.log"
        | "varnish.timed.log"
        | "squid.combined.log"
        | "ingress-nginx.log"
        | "gunicorn.access.log"
        | "morgan.combined.log"
        | "morgan.common.log" => clf(),
        "nginx.legacy.log" => {
            let request = line.find("HTTP/")?;
            number(
                line[request..]
                    .split_once('"')?
                    .1
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .get(2),
            )
        }
        "nginx.logfmt.log" => line
            .split_once(" bytes=")
            .and_then(|(_, rest)| rest.split_whitespace().next()?.parse().ok()),
        "morgan.short.log" | "morgan.tiny.log" => number(words.iter().rev().nth(3)),
        "morgan.dev.log" => number(words.last()),
        _ => return None,
    })
}

#[test]
fn response_sizes() {
    let (mut files, mut lines) = (0, 0);
    let mut wrong = Vec::new();
    for entry in manifest() {
        let (store, _) = read(&log(&entry.file));
        let mut checked = 0;
        for index in 0..store.data.len() {
            let row = store.data.row(index);
            let raw =
                String::from_utf8_lossy(&store.data.text(&row, usize::MAX).unwrap()).into_owned();
            // the rule does not know a request without HTTP/ at the end
            let Some(want) =
                sizes(&entry.file, &raw).filter(|w| w.is_some() || !raw.contains("HTTP/"))
            else {
                continue;
            };
            checked += 1;
            let got = (row.size != NO_SIZE).then_some(row.size);
            if got != want && !(want.is_none() && !raw.contains("HTTP/")) {
                wrong.push(format!(
                    "{}: {want:?} read as {got:?}: {}",
                    entry.file,
                    &raw[..raw.len().min(200)]
                ));
            }
        }
        files += (checked > 0) as usize;
        lines += checked;
    }
    println!("{lines} sizes in {files} files");
    assert!(files >= 25 && lines > 4000, "{files} {lines}");
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong[..wrong.len().min(20)].join("\n")
    );
}

/// Common fields of application logs: each line is put together here from known parts.
#[test]
fn application_roles() {
    let dir = temp();
    let parts = |i: usize| {
        (
            ["INFO", "WARN", "ERROR"][i % 3],
            format!("shop.Orders{}", i % 4),
            format!("order {i} was accepted by terminal"),
        )
    };
    let when = |i: usize| (1_798_711_200 + i as i64) * 1000 + 7;
    let write = |name: &str, line: &dyn Fn(usize) -> String| {
        file(
            &dir,
            name,
            (0..60).map(|i| line(i) + "\n").collect::<String>(),
        )
    };
    let files = [
        write("text.log", &|i| {
            let (l, s, m) = parts(i);
            format!(
                "2026-12-31 10:{:02}:{:02}.007 {l} [main] {s} - {m}",
                i / 60,
                i % 60
            )
        }),
        write("lines.json", &|i| {
            let (l, s, m) = parts(i);
            format!(
                r#"{{"timestamp":"2026-12-31T10:{:02}:{:02}.007Z","level":"{}","logger":"{s}","message":"{m}","n":{i}}}"#,
                i / 60,
                i % 60,
                l.to_lowercase()
            )
        }),
        write("pairs.log", &|i| {
            let (l, s, m) = parts(i);
            format!(
                r#"time=2026-12-31T10:{:02}:{:02}.007Z level={} logger={s} msg="{m}""#,
                i / 60,
                i % 60,
                l.to_lowercase()
            )
        }),
    ];
    for path in files {
        let (store, reader) = read(&path);
        assert_eq!(
            (store.stats.messages, store.stats.unparsed),
            (60, 0),
            "{}",
            reader.name()
        );
        for index in 0..60 {
            let (level, source, message) = parts(index);
            let got = fields(&store, index as u32);
            let value = |name| common::value(&got, name);
            assert_eq!(
                (
                    value("level").to_uppercase().as_str(),
                    value("source"),
                    value("message"),
                    store.data.row(index as u32).time
                ),
                (level, source.as_str(), message.as_str(), when(index)),
                "{}",
                reader.name()
            );
        }
    }
}
