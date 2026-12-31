//! A big log made from a given seed and the answers known from how it was made.
//!
//!     cargo run --release --example biglog -- --size 5G --format vhost --profile hard OUT
//!
//! The answers are written beside it, to `OUT.expected.json`.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Vhost,
    Combined,
    Traefik,
    App,
}

pub struct Plan {
    pub size: u64,
    pub kind: Kind,
    /// Almost all clients, addresses, keys and agents occur once.
    pub hard: bool,
    pub seed: u64,
}

/// What parsing must give.
#[derive(Default)]
pub struct Tally {
    pub records: u64,
    pub unparsed: u64,
    pub statuses: HashMap<u16, u64>,
    pub levels: HashMap<&'static str, u64>,
    pub bytes: u64,
    pub slow: u64,
    pub attacks: u64,
    pub first: i64,
    pub last: i64,
    /// Repeated values by field and the number of those that occurred once.
    pub top: [HashMap<String, u64>; 3],
    pub once: [u64; 3],
}

pub const FIELDS: [&str; 3] = ["client", "url", "apikey"];
const BLOCK: usize = 4 << 20;
/// 31 December 2026, 00:00 UTC.
const START: i64 = 1_798_675_200_000;
/// How much time of the log one chunk of the file takes.
const STEP: i64 = 10_000;

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, of_1000: u64) -> bool {
        self.below(1000) < of_1000
    }

    /// Small numbers are much more frequent than big ones.
    fn popular(&mut self, n: u64) -> u64 {
        let u = self.below(1 << 24) as f64 / (1u64 << 24) as f64;
        (u.powi(4) * n as f64) as u64
    }
}

/// One to one: different numbers stay different.
fn mix(x: u64) -> u64 {
    let x = (x ^ (x >> 31)).wrapping_mul(0x7FB5_D329_728E_A185);
    (x ^ (x >> 27)).wrapping_mul(0x81DA_DEF4_BC2D_D44D)
}

fn block(plan: &Plan, number: u64) -> (Vec<u8>, Tally) {
    let mut random = Random(mix(plan.seed ^ mix(number + 1)) | 1);
    let mut out = Vec::with_capacity(BLOCK + (32 << 10));
    let mut tally = Tally {
        first: i64::MAX,
        last: i64::MIN,
        ..Tally::default()
    };
    let mut line = 0u64;
    while out.len() < BLOCK {
        // the number of the line in the whole file, it never repeats
        let id = number << 17 | line;
        line += 1;
        // lines of a chunk take their own span of time: each is a little later than the previous one
        let mut time =
            START + number as i64 * STEP + (out.len() as i64 * STEP / (BLOCK as i64 + (64 << 10)));
        if plan.hard && random.chance(50) {
            time -= random.below(3_600_000) as i64;
        }
        if plan.hard && line > 1 && random.chance(10) {
            writeln!(out, "#### broken {:x} ####", mix(id)).unwrap();
            // in an application log this continues the previous message
            tally.unparsed += (plan.kind != Kind::App) as u64;
            continue;
        }
        tally.records += 1;
        if plan.kind == Kind::App {
            tally.first = tally.first.min(time);
            tally.last = tally.last.max(time);
            app(&mut out, &mut random, &mut tally, plan.hard, id, time);
        } else {
            // many formats have time in whole seconds
            let shown = if plan.kind == Kind::Traefik {
                time
            } else {
                time / 1000 * 1000
            };
            tally.first = tally.first.min(shown);
            tally.last = tally.last.max(shown);
            request(&mut out, &mut random, &mut tally, plan, id, time);
        }
    }
    (out, tally)
}

/// A repeated value is counted by name, a unique one only by number.
fn value(tally: &mut Tally, field: usize, text: String, once: bool) -> String {
    if once {
        tally.once[field] += 1;
    } else {
        *tally.top[field].entry(text.clone()).or_default() += 1;
    }
    text
}

fn clock(time: i64) -> (i64, i64, i64, i64, i64) {
    let second = (time - START).div_euclid(1000);
    let day = second.div_euclid(86_400);
    let rest = second.rem_euclid(86_400);
    (
        day,
        rest / 3600,
        rest / 60 % 60,
        rest % 60,
        time.rem_euclid(1000),
    )
}

/// 31 December and the days around it: chunks of ten seconds never add up to more than a month and a half.
fn date(day: i64) -> (i64, usize, i64) {
    if day <= 0 {
        (2026, 11, 31 + day)
    } else {
        (2027, 0, day)
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn request(
    out: &mut Vec<u8>,
    random: &mut Random,
    tally: &mut Tally,
    plan: &Plan,
    id: u64,
    time: i64,
) {
    let mut once = |of_1000| plan.hard && random.chance(of_1000);
    let (own_client, own_url, own_key, own_agent) = (once(850), once(850), once(850), once(850));
    let unique = mix(id);
    let client = if own_client {
        // the numbers are shorter than 32 bits, multiplying by an odd one does not mix them up
        let v4 = (id as u32).wrapping_mul(0x9E37_79B1);
        if id & 1 == 0 {
            std::net::Ipv4Addr::from(v4).to_string()
        } else {
            std::net::Ipv6Addr::from((0x2001_0db8u128 << 96) | unique as u128 | 1 << 64).to_string()
        }
    } else {
        let n = random.popular(50_000);
        if plan.hard {
            format!("2001:db8:ffff::{:x}", n + 1)
        } else {
            format!("10.{}.{}.{}", 1 + n / 60_000, n / 250 % 250, n % 250 + 1)
        }
    };
    let client = value(tally, 0, client, own_client);
    let page = random.popular(10_000);
    let path = if own_url {
        format!("/item/{unique:016x}")
    } else {
        format!(
            "/{}/{}/{page}",
            ["api", "catalog", "static", "user"][page as usize % 4],
            ["list", "view", "get", "search", "edit"][page as usize % 5]
        )
    };
    let path = value(tally, 1, path, own_url);
    let key = if own_key {
        format!("k{unique:016x}")
    } else {
        format!("key-{:05}", random.popular(3_000))
    };
    let user = random.popular(20_000);
    let key = if plan.kind == Kind::Vhost {
        value(tally, 2, key, own_key)
    } else {
        key
    };
    let agent = if own_agent {
        unique
    } else {
        random.popular(300)
    };
    let agent = format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{}.0.{}.0 Safari/537.36",
        100 + agent % 40,
        agent / 40
    );
    let attack = random.chance(1);
    tally.attacks += attack as u64;
    let mut query = format!("apikey={key}&user_id={user}&page={}", random.below(50));
    if plan.hard {
        query += &format!(
            "&t={unique:x}&q=%D1%87%D0%B0%D0%B9%20{}",
            random.below(1000)
        );
    }
    if attack {
        query += "&s=1+union+select+password+from+users";
    }
    let method = ["GET", "GET", "GET", "POST", "PUT"][random.below(5) as usize];
    let status = match random.below(100) {
        0..=88 => 200,
        89..=92 => 304,
        93..=96 => 404,
        97 => 403,
        98 => 500,
        _ => 502,
    };
    *tally.statuses.entry(status).or_default() += 1;
    let size = random.popular(100_000) + 1;
    tally.bytes += size;
    let slow = random.chance(10);
    let millis = if slow {
        1_001 + random.below(20_000)
    } else {
        1 + random.popular(900)
    };
    if plan.kind != Kind::Combined {
        tally.slow += slow as u64;
    }
    let (day, h, m, s, ms) = clock(time);
    let (year, month, day) = date(day);
    match plan.kind {
        Kind::Traefik => {
            writeln!(
                out,
                r#"{{"ClientAddr":"{client}:{}","ClientHost":"{client}","ClientPort":"{}","ClientUsername":"-","DownstreamContentSize":{size},"DownstreamStatus":{status},"Duration":{},"GzipRatio":0,"OriginContentSize":{size},"OriginDuration":{},"OriginStatus":{status},"Overhead":30898,"RequestAddr":"shop.example","RequestContentSize":0,"RequestCount":{id},"RequestHost":"shop.example","RequestMethod":"{method}","RequestPath":"{path}?{query}","RequestPort":"-","RequestProtocol":"HTTP/1.1","RequestScheme":"https","RetryAttempts":0,"RouterName":"web@docker","StartLocal":"{year}-{:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}000000Z","StartUTC":"{year}-{:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}000000Z","TLSVersion":"1.3","entryPointName":"websecure","level":"info","msg":"","request_User-Agent":"{agent}","time":"{year}-{:02}-{day:02}T{h:02}:{m:02}:{s:02}Z"}}"#,
                1024 + id % 60_000, 1024 + id % 60_000, millis * 1_000_000, millis * 999_000, month + 1, month + 1, month + 1
            )
            .unwrap();
        }
        Kind::Combined => {
            writeln!(out, r#"{client} - - [{day:02}/{}/{year}:{h:02}:{m:02}:{s:02} +0000] "{method} {path}?{query} HTTP/1.1" {status} {size} "https://shop.example/" "{agent}""#, MONTHS[month]).unwrap();
        }
        _ => {
            write!(
                out,
                r#"{client} - "{key}|{user}" [{day:02}/{}/{year}:{h:02}:{m:02}:{s:02} +0000] {}.{:03} "shop.example" "{method} {path}?{query} HTTP/1.1" 443 {status} {size} "https://shop.example/" "{agent}" "-" application/json ""#,
                MONTHS[month], millis / 1000, millis % 1000
            )
            .unwrap();
            body(out, random, plan.hard);
            writeln!(out, r#"" rt={}.{:03}  "-""#, millis / 1000, millis % 1000).unwrap();
        }
    }
}

/// A request body as nginx writes it.
fn body(out: &mut Vec<u8>, random: &mut Random, hard: bool) {
    match random.below(10) {
        0..=4 => out.push(b'-'),
        5..=8 => {
            for field in 0..random.below(12) + 1 {
                write!(
                    out,
                    "{}field{field}=value+{}",
                    if field == 0 { "" } else { "&" },
                    random.next()
                )
                .unwrap();
            }
        }
        _ => {
            out.extend_from_slice(b"{\\x22items\\x22:[");
            for item in 0..random.below(20) + 1 {
                write!(
                    out,
                    "{}{{\\x22id\\x22:{},\\x22name\\x22:\\x22\\xD1\\x87\\xD0\\xB0\\xD0\\xB9\\x22}}",
                    if item == 0 { "" } else { "," },
                    random.next()
                )
                .unwrap();
            }
            out.extend_from_slice(b"]}");
        }
    }
    if hard && random.chance(30) {
        for _ in 0..(2000 + random.below(18_000)) / 8 {
            write!(out, "{:08x}", random.next() as u32).unwrap();
        }
    }
}

fn app(out: &mut Vec<u8>, random: &mut Random, tally: &mut Tally, hard: bool, id: u64, time: i64) {
    let (day, h, m, s, ms) = clock(time);
    let (year, month, day) = date(day);
    let level = match random.below(100) {
        0..=79 => "INFO",
        80..=94 => "WARN",
        _ => "ERROR",
    };
    *tally.levels.entry(level).or_default() += 1;
    let class = random.popular(200);
    let source = format!("com.example.shop.Service{class}");
    *tally.top[0].entry(source.clone()).or_default() += 1;
    let word = if hard { mix(id) } else { random.popular(500) };
    writeln!(out, "{year}-{:02}-{day:02} {h:02}:{m:02}:{s:02}.{ms:03} {level} [worker-{}] {source} - Order {word} processed in {} ms", month + 1, random.below(32), random.below(5000)).unwrap();
    if level == "ERROR" {
        writeln!(
            out,
            "java.lang.IllegalStateException: order {word} is closed"
        )
        .unwrap();
        for depth in 0..5 + random.below(20) {
            writeln!(
                out,
                "\tat com.example.shop.Service{class}.step{depth}(Service{class}.java:{})",
                10 + depth * 7
            )
            .unwrap();
        }
    }
}

/// Writes the log and returns the answers.
pub fn write(plan: &Plan, to: &mut impl Write) -> std::io::Result<serde_json::Value> {
    let blocks = plan.size.div_ceil(BLOCK as u64).max(1);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) as u64;
    let next = AtomicU64::new(0);
    let mut total = Tally {
        first: i64::MAX,
        last: i64::MIN,
        ..Tally::default()
    };
    let mut written = 0u64;
    std::thread::scope(|scope| -> std::io::Result<()> {
        let (sender, blocks_done) = std::sync::mpsc::sync_channel(threads as usize * 2);
        for _ in 0..threads {
            let (sender, next) = (sender.clone(), &next);
            scope.spawn(move || {
                loop {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    if number >= blocks || sender.send((number, block(plan, number))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let mut waiting = HashMap::new();
        let mut number = 0;
        for (index, done) in blocks_done {
            waiting.insert(index, done);
            while let Some((bytes, tally)) = waiting.remove(&number) {
                to.write_all(&bytes)?;
                written += bytes.len() as u64;
                merge(&mut total, tally);
                number += 1;
            }
        }
        Ok(())
    })?;
    let mut top = serde_json::Map::new();
    for (field, name) in FIELDS.iter().enumerate() {
        let mut found: Vec<_> = total.top[field].iter().collect();
        let unique = found.len() as u64 + total.once[field];
        found.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        top.insert(name.to_string(), serde_json::json!({ "unique": unique, "top": found.into_iter().take(20).collect::<Vec<_>>() }));
    }
    Ok(serde_json::json!({
        "size": written, "records": total.records, "unparsed": total.unparsed, "statuses": total.statuses, "levels": total.levels, "bytes": total.bytes,
        "slow": total.slow, "attacks": total.attacks, "first": total.first, "last": total.last, "fields": top,
    }))
}

fn merge(total: &mut Tally, part: Tally) {
    total.records += part.records;
    total.unparsed += part.unparsed;
    total.bytes += part.bytes;
    total.slow += part.slow;
    total.attacks += part.attacks;
    total.first = total.first.min(part.first);
    total.last = total.last.max(part.last);
    part.statuses
        .into_iter()
        .for_each(|(k, v)| *total.statuses.entry(k).or_default() += v);
    part.levels
        .into_iter()
        .for_each(|(k, v)| *total.levels.entry(k).or_default() += v);
    for (field, found) in part.top.into_iter().enumerate() {
        found
            .into_iter()
            .for_each(|(k, v)| *total.top[field].entry(k).or_default() += v);
        total.once[field] += part.once[field];
    }
}

pub fn parse_size(text: &str) -> Option<u64> {
    let digits = text.trim_end_matches(['K', 'M', 'G']);
    let unit = match &text[digits.len()..] {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        _ => return None,
    };
    Some(digits.parse::<u64>().ok()? << unit)
}

pub fn parse_kind(text: &str) -> Option<Kind> {
    Some(match text {
        "vhost" => Kind::Vhost,
        "combined" => Kind::Combined,
        "traefik" => Kind::Traefik,
        "app" => Kind::App,
        _ => return None,
    })
}

fn main() {
    let mut plan = Plan {
        size: 1 << 30,
        kind: Kind::Vhost,
        hard: false,
        seed: 1,
    };
    let mut out = None;
    let mut args = std::env::args().skip(1);
    let usage = || -> ! {
        eprintln!(
            "biglog [--size 5G] [--format vhost|combined|traefik|app] [--profile real|hard] [--seed N] OUT"
        );
        std::process::exit(2)
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--size" => plan.size = parse_size(&value()).unwrap_or_else(|| usage()),
            "--format" => plan.kind = parse_kind(&value()).unwrap_or_else(|| usage()),
            "--profile" => plan.hard = value() == "hard",
            "--seed" => plan.seed = value().parse().unwrap_or_else(|_| usage()),
            path if !path.starts_with('-') => out = Some(path.to_string()),
            _ => usage(),
        }
    }
    let Some(out) = out else { usage() };
    let started = std::time::Instant::now();
    let mut file = std::fs::File::create(&out).unwrap();
    let expected = write(&plan, &mut file).unwrap();
    std::fs::write(
        format!("{out}.expected.json"),
        serde_json::to_string_pretty(&expected).unwrap(),
    )
    .unwrap();
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "{} bytes, {} records, {:.1} s, {:.2} GB/s",
        expected["size"],
        expected["records"],
        seconds,
        expected["size"].as_f64().unwrap() / 1e9 / seconds
    );
}
