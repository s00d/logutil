//! Every file of the corpus is read without hints. The right answers are taken not from the program but from
//! manifest.tsv and the plan of requests the logs were made by.

mod common;

use logutil::data::row::{Column, Kind};
use logutil::data::store::Store;
use logutil::format::meaning::NO_TIME;
use logutil::format::percent_decode;
use std::collections::BTreeMap;

/// Where our count of records differs from the count of the corpus, and why.
const COUNTED_DIFFERENTLY: [(&str, u64, u64); 13] = [
    // lines of the start of Django before the first request do not count as records
    ("django.server-output.log", 71, 2),
    // the body of a wrong request that got to a line of its own
    ("aiohttp.log", 149, 1),
    // a request of Rails is one record, not six; a banner of one line stands before them
    ("puma.log", 10, 1),
    // the header of the file has a time too
    ("klog.log", 51, 0),
    // messages of the start script have a time with a space instead of T: the corpus does not count them
    ("mysql.error.log", 150, 0),
    // the corpus counted the line with the names of columns
    ("nginx.tsv.log", 200, 0),
    // the first record is stuck to "waiting for server to start...."
    ("postgres.log", 57, 15),
    // two records of Redis interrupted each other, the piece has a time of its own
    ("redis.log", 109, 0),
    // a line with a time is inside the banner of several lines
    ("rabbitmq.log", 178, 0),
    // the banner of CoreDNS before the first record
    ("coredns.log", 10, 4),
    // messages of the start script that have a level but no time
    ("jetty.stderr.log", 34, 0),
    ("opensearch.log", 169, 2),
    ("kafka.log", 59, 6),
];

#[test]
fn every_file_is_read_whole() {
    let mut wrong = Vec::new();
    for entry in common::manifest() {
        let (store, reader) = common::read(&common::log(&entry.file));
        let s = &store.stats;
        let rows: Vec<_> = (0..store.data.len()).map(|i| store.data.row(i)).collect();
        let timed = rows.iter().filter(|r| r.time != NO_TIME).count();
        let line = format!(
            "{:<30} {:<34} records {}/{} requests {} unparsed {} time {timed} status {} durations {} agents {} sources {} templates {}",
            entry.file,
            reader.name(),
            s.records(),
            entry.get("records"),
            s.requests,
            s.unparsed,
            s.with_status,
            s.durations.count,
            s[Column::Agent].unique(),
            s[Column::Source].unique(),
            s[Column::Template].unique(),
        );
        println!("{line}");
        // only lines before the first record may be unrecognised
        let banner = rows.iter().take_while(|r| r.kind == Kind::Unparsed).count() as u64;
        let known = COUNTED_DIFFERENTLY.iter().find(|x| x.0 == entry.file);
        let (records, unparsed) = known.map_or((entry.number("records"), banner), |x| (x.1, x.2));
        let mut good = s.records() == records && s.unparsed == unparsed;
        if entry.is_access() {
            // lines of the program itself between requests: the start of nginx in a container and service messages of
            // rsyslog
            let own = match entry.file.as_str() {
                "docker.json.log" | "docker.timestamps.log" => 9,
                "syslog.rfc3164-nginx.log"
                | "syslog.iso-nginx.log"
                | "syslog.rfc5424-nginx.log" => 2,
                _ => 0,
            };
            good &= s.requests + own == records && s.with_status + own == records;
        }
        if entry.number("has_duration") == 1 {
            good &= s.durations.count * 2 > records || entry.get("kind") == "app";
        }
        if !good {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// These programs do not write the address of the client.
const NO_CLIENT: [&str; 8] = [
    "php-fpm.access.log",
    "php-fpm.extended.log",
    "envoy.default.log",
    "morgan.tiny.log",
    "morgan.dev.log",
    "django.runserver.log",
    "serilog.requests.log",
    "serilog.requests-json.log",
];
/// And these write the address without the query after `?`.
const NO_QUERY: [&str; 4] = [
    "php-fpm.access.log",
    "serilog.requests.log",
    "serilog.requests-json.log",
    "gitlab-production-json.log",
];

fn count<'a>(rows: impl Iterator<Item = &'a str>) -> BTreeMap<String, u64> {
    rows.fold(BTreeMap::new(), |mut map, row| {
        *map.entry(row.to_string()).or_default() += 1;
        map
    })
}

/// `%D1%82` and `т` are one address.
fn plain(path: &[u8]) -> String {
    let mut out = Vec::new();
    percent_decode(path, &mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    // proxies write the address with the name of the server
    match text.split_once("://") {
        Some((_, rest)) => rest
            .find('/')
            .map_or("/".into(), |at| rest[at..].to_string()),
        None => text,
    }
}

fn keys(store: &Store, urls: bool) -> BTreeMap<String, u64> {
    let column = if urls { Column::Url } else { Column::Client };
    let (keys, names) = (&store.stats[column], &store.names[column]);
    let mut out = BTreeMap::new();
    for (id, key) in keys.iter() {
        *out.entry(if urls {
            plain(names.get(id))
        } else {
            String::from_utf8_lossy(names.get(id)).into_owned()
        })
        .or_default() += key.count;
    }
    out
}

/// Tops, statuses, attacks, bots and slow requests of every log match the plan.
#[test]
fn numbers_match_the_plan() {
    let plan = std::fs::read_to_string(common::corpus().join("generate/plan.tsv")).unwrap();
    let plan: Vec<Vec<&str>> = plan
        .lines()
        .filter(|l| l.starts_with("10."))
        .map(|l| l.split('\t').collect())
        .collect();
    assert_eq!(plan.len(), 498);
    let (mut wrong, config) = (Vec::new(), common::built_in());
    for entry in common::manifest().iter().filter(|e| e.is_access()) {
        let (store, _) = common::read(&common::log(&entry.file));
        let is_odd = |row: &Vec<&str>, column: &str| {
            let kind = if row[2].contains("..") {
                "dotdot"
            } else if !row[2].is_ascii() {
                "utf8"
            } else {
                return false;
            };
            entry.get(column).split('+').any(|k| k == kind)
                || (entry.file == "aiohttp.log" && kind == "utf8")
        };
        let rows: Vec<_> = plan
            .iter()
            .take(entry.number("plan_rows") as usize - (entry.file == "aiohttp.log") as usize)
            .filter(|r| !is_odd(r, "unlogged"))
            .collect();
        let named: Vec<_> = rows.iter().filter(|r| !is_odd(r, "refused")).collect();
        let mut check = |what: &str, got: BTreeMap<String, u64>, want: BTreeMap<String, u64>| {
            // extra ones are allowed (a health check, TLS to an open port), missing ones are not
            let missing: Vec<_> = want
                .iter()
                .filter(|(k, v)| got.get(*k) != Some(v))
                .map(|(k, v)| format!("{k}: {v}, got {:?}", got.get(k)))
                .collect();
            if !missing.is_empty() {
                wrong.push(format!(
                    "{} {what}: {} of {} wrong: {}",
                    entry.file,
                    missing.len(),
                    want.len(),
                    missing[..missing.len().min(4)].join("; ")
                ));
            }
        };
        let urls = count(named.iter().map(|r| r[2].split('?').next().unwrap()));
        // in aiohttp.log an unparsed request is written with the address /
        if entry.file != "aiohttp.log" {
            check(
                "urls",
                keys(&store, true),
                urls.into_iter()
                    .map(|(k, v)| (plain(k.as_bytes()), v))
                    .collect(),
            );
        }
        if !NO_CLIENT.contains(&entry.file.as_str()) {
            check(
                "clients",
                keys(&store, false),
                count(rows.iter().map(|r| r[0])),
            );
        }
        let statuses = |code: usize| store.stats.statuses[code];
        let with = |path: &str| named.iter().filter(|r| r[2] == path).count() as u64;
        let mut statuses_got = BTreeMap::new();
        let mut statuses_want = BTreeMap::new();
        for (code, path) in [(500, "/status/500"), (301, "/status/301")] {
            statuses_got.insert(code.to_string(), statuses(code));
            statuses_want.insert(code.to_string(), with(path));
        }
        if entry.file != "webrick.log" {
            // the application behind WEBrick answers all this with 404
            check("statuses", statuses_got, statuses_want);
        }
        if entry.number("has_duration") == 1 {
            let slow = named.iter().filter(|r| r[2].starts_with("/slow")).count() as u64;
            check(
                "slow",
                [("slow".into(), store.stats.durations.slow)].into(),
                [("slow".into(), slow)].into(),
            );
        }
        if entry.number("has_ua") == 1 {
            let bot = |name: &str| {
                store.names[Column::Bot]
                    .find(name.as_bytes())
                    .map_or(0, |id| store.stats[Column::Bot].get(id).count)
            };
            // nginx and Jetty reject a request with `..` without reading its headers: the line has no agent, only the
            // plan has it
            let raw = std::fs::read_to_string(common::log(&entry.file)).unwrap_or_default();
            let unread = rows
                .iter()
                .filter(|r| r[2].contains("..") && r[3].contains("sqlmap"))
                .count() as u64;
            let in_file = raw.lines().filter(|l| l.contains("sqlmap")).count() as u64;
            let want = |word: &str| {
                let planned = rows.iter().filter(|r| r[3].contains(word)).count() as u64;
                if word == "sqlmap" && in_file == planned - unread {
                    in_file
                } else {
                    planned
                }
            };
            let names = [
                ("Googlebot", "Googlebot"),
                ("Bingbot", "bingbot"),
                ("sqlmap", "sqlmap"),
            ];
            check(
                "bots",
                names.map(|(name, _)| (name.to_string(), bot(name))).into(),
                names
                    .map(|(name, word)| (name.to_string(), want(word)))
                    .into(),
            );
        }
        let attack = |word: &str| named.iter().filter(|r| r[2].contains(word)).count() as u64;
        if NO_QUERY.contains(&entry.file.as_str()) {
            continue;
        }
        check(
            "attacks",
            config
                .checks
                .attacks
                .kinds()
                .map(|(bit, name)| {
                    (
                        name.to_string(),
                        store.stats.attacks[bit.trailing_zeros() as usize],
                    )
                })
                .collect(),
            [
                ("SQL injection".to_string(), attack("union")),
                ("XSS".to_string(), attack("script")),
                ("Path traversal".to_string(), attack("..")),
            ]
            .into(),
        );
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
