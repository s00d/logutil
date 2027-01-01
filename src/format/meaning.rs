//! The meaning of values: which field means what, numbers, durations, addresses, levels. Only here a name and a text
//! become a part of a record.

use super::is_none;
use super::time::Clock;
use crate::config::{Names, Words};
use anyhow::{Context, Result};
use hashbrown::HashMap;
use indexmap::IndexMap;
use serde::Deserialize;
use std::borrow::Cow;

pub const NO_TIME: i64 = i64::MIN;
pub const NO_SIZE: u64 = u64::MAX;
pub const NO_DURATION: u32 = u32::MAX;
const MILLIS: u32 = 1 << 31;

/// A duration as it is stored: microseconds up to 35 minutes, milliseconds with the high bit further on. A longer
/// time is always a larger number, so they can be compared without unpacking.
pub fn pack(micros: u64) -> u32 {
    if micros < MILLIS as u64 {
        micros as u32
    } else {
        MILLIS | (micros / 1000).min(MILLIS as u64 - 2) as u32
    }
}

pub fn micros(packed: u32) -> u64 {
    if packed < MILLIS {
        packed as u64
    } else {
        (packed ^ MILLIS) as u64 * 1000
    }
}

pub type Text<'a> = Cow<'a, [u8]>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
pub enum Unit {
    #[serde(rename = "s")]
    Seconds,
    #[serde(rename = "ms")]
    Millis,
    #[serde(rename = "us")]
    Micros,
    #[serde(rename = "ns")]
    Nanos,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The user's own field: a record has no place for it.
    #[serde(skip)]
    Own,
    Time,
    Day,
    Clock,
    Client,
    /// `GET /path HTTP/1.1` as one field.
    Request,
    Method,
    Url,
    Query,
    Status,
    Size,
    Duration,
    Agent,
    Referer,
    Host,
    Level,
    Source,
    Message,
}

impl Role {
    /// What this field is called in the details, the filter and `--show`.
    pub fn name(self) -> &'static str {
        match self {
            Role::Own => "",
            Role::Time | Role::Day | Role::Clock => "time",
            Role::Client => "client",
            Role::Request => "request",
            Role::Method => "method",
            Role::Url => "url",
            Role::Query => "query",
            Role::Status => "status",
            Role::Size => "size",
            Role::Duration => "duration",
            Role::Agent => "agent",
            Role::Referer => "referer",
            Role::Host => "host",
            Role::Level => "level",
            Role::Source => "source",
            Role::Message => "message",
        }
    }
}

const ROLES: usize = Role::Message as usize + 1;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Level {
    None,
    Trace,
    Debug,
    Info,
    Notice,
    Warn,
    Error,
    Fatal,
}

/// In the order of the numbers.
pub const LEVELS: [(Level, &str); 8] = [
    (Level::None, ""),
    (Level::Trace, "trace"),
    (Level::Debug, "debug"),
    (Level::Info, "info"),
    (Level::Notice, "notice"),
    (Level::Warn, "warn"),
    (Level::Error, "error"),
    (Level::Fatal, "fatal"),
];

impl Level {
    pub fn name(self) -> &'static str {
        LEVELS[self as usize].1
    }
}

/// A parsed line. The fields refer to it; only what was escaped is copied.
#[derive(Clone, Debug)]
pub struct Record<'a> {
    pub time: i64,
    pub client: Text<'a>,
    pub method: Text<'a>,
    /// As in the log: a path or a full address, with the query after `?`.
    pub target: Text<'a>,
    pub query: Text<'a>,
    pub host: Text<'a>,
    pub agent: Text<'a>,
    pub referer: Text<'a>,
    pub source: Text<'a>,
    pub message: Text<'a>,
    pub status: u16,
    pub size: u64,
    pub duration: u32,
    pub level: Level,
    /// There was a request line, but it is not HTTP (garbage, TLS to an open port).
    pub bad_request: bool,
    /// The format itself says that this is a request, even without a method and a status.
    pub request: bool,
    /// The line matched the format to the last character.
    pub exact: bool,
    /// Gaps between the columns were read as one separator, see `Template::parse`.
    pub wide: bool,
    /// The line without envelopes and the number of the format that read it: the other fields are taken from here,
    /// see `Reader::fields`.
    pub inner: &'a [u8],
    /// The line together with its envelopes.
    pub outer: &'a [u8],
    pub format: u8,
    /// The date and the time while they are in different fields, see `settle`.
    pub day: Text<'a>,
    pub clock: Text<'a>,
}

impl Default for Record<'_> {
    fn default() -> Self {
        const EMPTY: Cow<'static, [u8]> = Cow::Borrowed(b"");
        Record {
            time: NO_TIME,
            client: EMPTY,
            method: EMPTY,
            target: EMPTY,
            query: EMPTY,
            host: EMPTY,
            agent: EMPTY,
            referer: EMPTY,
            source: EMPTY,
            message: EMPTY,
            status: 0,
            size: NO_SIZE,
            duration: NO_DURATION,
            level: Level::None,
            bad_request: false,
            request: false,
            exact: true,
            wide: true,
            inner: b"",
            outer: b"",
            format: u8::MAX,
            day: EMPTY,
            clock: EMPTY,
        }
    }
}

impl<'a> Record<'a> {
    pub fn is_request(&self) -> bool {
        self.bad_request
            || (!self.target.is_empty()
                && (self.request || self.status != 0 || !self.method.is_empty()))
    }

    /// How many useful fields are found: the format is chosen by this number. A port at the place of the status and a
    /// word at the place of the address do not count.
    pub fn richness(&self) -> u32 {
        let texts = [&self.host, &self.source, &self.message];
        texts.iter().filter(|t| !t.is_empty()).count() as u32
            + is_ip(&self.client) as u32
            + (method_id(&self.method) != 0) as u32
            + matches!(self.target.first(), Some(b'/' | b'*' | b'h')) as u32
            + self.referer.starts_with(b"http") as u32
            + (!self.agent.is_empty() && !self.agent.starts_with(b"http")) as u32
            + (self.time != NO_TIME) as u32
            + is_status(self.status) as u32
            + (self.size != NO_SIZE) as u32
            + (self.duration != NO_DURATION) as u32
            + (self.level != Level::None) as u32
            + self.bad_request as u32
    }

    /// Puts a value into the field by its role. `false`: the value cannot be such a field.
    pub fn set(&mut self, role: Role, unit: Unit, value: Text<'a>, clock: &mut Clock) -> bool {
        let v = value.as_ref();
        let absent = is_none(v);
        match role {
            Role::Own => return true,
            Role::Request => return self.set_request(value),
            Role::Status => {
                if absent || v == b"000" || v == b"0" || v == b"-1" {
                    return true;
                }
                return match number(v) {
                    Some(status @ 100..=999) if v.len() == 3 => {
                        self.status = status as u16;
                        true
                    }
                    _ => false,
                };
            }
            _ if absent => return true,
            Role::Time => match clock.parse(v) {
                Some(time) => self.time = time,
                None => return false,
            },
            Role::Day => self.day = value,
            Role::Clock => self.clock = value,
            Role::Client => self.client = client(value),
            Role::Method => {
                if !is_method(v) {
                    return false;
                }
                self.method = value;
            }
            Role::Url => self.target = value,
            Role::Query => self.query = value,
            Role::Size => self.size = number(v).unwrap_or(NO_SIZE),
            // microseconds and nanoseconds without a unit are always whole: this tells `%D` from `$request_time`
            Role::Duration
                if matches!(unit, Unit::Micros | Unit::Nanos)
                    && v.contains(&b'.')
                    && v.last().is_some_and(u8::is_ascii_digit) =>
            {
                return false;
            }
            Role::Duration => self.duration = duration(v, unit).unwrap_or(NO_DURATION),
            Role::Agent => self.agent = value,
            Role::Referer => self.referer = value,
            Role::Host => self.host = value,
            Role::Level => self.level = level(v).unwrap_or(Level::None),
            Role::Source => self.source = value,
            Role::Message => self.message = value,
        }
        true
    }

    /// `GET /path HTTP/1.1`, without a protocol is fine too.
    fn set_request(&mut self, value: Text<'a>) -> bool {
        let v = value.as_ref();
        let method = memchr::memchr(b' ', v).unwrap_or(0);
        if !is_method(&v[..method]) {
            self.bad_request = true;
            return true;
        }
        let rest = &v[method + 1..];
        let end = memchr::memmem::rfind(rest, b" HTTP/").unwrap_or(rest.len());
        let start = method + 1 + rest[..end].iter().take_while(|&&c| c == b' ').count();
        let end = method + 1 + end;
        match value {
            Cow::Borrowed(v) => {
                self.method = Cow::Borrowed(&v[..method]);
                self.target = Cow::Borrowed(&v[start.min(end)..end]);
            }
            Cow::Owned(v) => {
                self.method = Cow::Owned(v[..method].to_vec());
                self.target = Cow::Owned(v[start.min(end)..end].to_vec());
            }
        }
        self.bad_request = self.target.is_empty();
        true
    }

    /// There is neither a request nor a message in the line: all of it is shown.
    pub fn or_line(&mut self, line: &'a [u8]) {
        if !self.is_request() && self.message.is_empty() {
            self.message = Cow::Borrowed(line);
        }
    }

    /// A status and a client without an address and a message: the server could not read the request.
    pub fn settle(&mut self) {
        self.bad_request |= self.target.is_empty()
            && self.message.is_empty()
            && self.status != 0
            && !self.client.is_empty();
    }

    /// `https://shop.example:443/a`: the name of the server goes to its own field; the one that all lines share
    /// (`site`) is removed from the address.
    pub fn split_site(&mut self, site: Option<&[u8]>) {
        let Some((name, path)) = authority(&self.target) else {
            return;
        };
        let ours = site == Some(name);
        let short = name
            .strip_suffix(b":443")
            .or(name.strip_suffix(b":80"))
            .unwrap_or(name)
            .to_vec();
        if self.host.is_empty() {
            self.host = Cow::Owned(short);
        }
        if ours {
            self.target = match std::mem::take(&mut self.target) {
                _ if path == usize::MAX => Cow::Borrowed(b"/"),
                Cow::Borrowed(t) => Cow::Borrowed(&t[path..]),
                Cow::Owned(mut t) => Cow::Owned(t.split_off(path)),
            };
        }
    }

    pub fn join_time(&mut self, clock: &mut Clock, utc: bool) {
        if self.time == NO_TIME && !self.day.is_empty() && !self.clock.is_empty() {
            self.time = clock.join(&self.day, &self.clock, utc).unwrap_or(NO_TIME);
        }
    }
}

/// The name of the server in a full address and where the path begins (`usize::MAX`: there is no path).
pub fn authority(target: &[u8]) -> Option<(&[u8], usize)> {
    let start = if target.starts_with(b"http://") {
        7
    } else if target.starts_with(b"https://") {
        8
    } else {
        return None;
    };
    let end = target[start..]
        .iter()
        .position(|c| matches!(c, b'/' | b'?'))
        .map(|at| start + at);
    Some((
        &target[start..end.unwrap_or(target.len())],
        end.unwrap_or(usize::MAX),
    ))
}

/// Methods of HTTP and WebDAV; a record keeps the number in this table, 0 is "none" or an unknown one.
pub const METHODS: [&str; 30] = [
    "",
    "GET",
    "POST",
    "PUT",
    "DELETE",
    "HEAD",
    "OPTIONS",
    "PATCH",
    "CONNECT",
    "TRACE",
    "PROPFIND",
    "PROPPATCH",
    "MKCOL",
    "COPY",
    "MOVE",
    "LOCK",
    "UNLOCK",
    "SEARCH",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "PURGE",
    "BAN",
    "LINK",
    "UNLINK",
    "ACL",
    "BIND",
    "MKCALENDAR",
    "QUERY",
];

/// The number of `POST`: this is how a password is sent.
pub const POST: u8 = 2;

pub fn method_id(method: &[u8]) -> u8 {
    METHODS
        .iter()
        .position(|m| m.as_bytes() == method)
        .unwrap_or(0) as u8
}

/// Looks like a method: capital Latin letters. There are unknown ones too.
pub fn is_method(v: &[u8]) -> bool {
    (3..=16).contains(&v.len()) && v.iter().all(|c| c.is_ascii_uppercase() || *c == b'-')
}

/// A status that servers really return: port 443 at the place of the status is not a status.
pub fn is_status(status: u16) -> bool {
    matches!(status, 100..=103 | 200..=208 | 218 | 226 | 300..=308 | 400..=431 | 440 | 444 | 449..=451 | 456 | 460..=464 | 494..=499 | 500..=511 | 520..=530 | 561 | 598 | 599)
}

pub fn number(v: &[u8]) -> Option<u64> {
    let v = v.strip_prefix(b"+").unwrap_or(v);
    if v.is_empty() || v.len() > 19 {
        return None;
    }
    let mut value = 0u64;
    for &c in v {
        if !c.is_ascii_digit() {
            // sizes like 12.0 occur in JSON
            return std::str::from_utf8(v)
                .ok()?
                .parse::<f64>()
                .ok()
                .filter(|f| *f >= 0.0 && *f < 1e18)
                .map(|f| f as u64);
        }
        value = value * 10 + (c - b'0') as u64;
    }
    Some(value)
}

/// A unit as it is written beside a number.
pub fn unit(text: &[u8]) -> Option<Unit> {
    match text {
        b"s" | b"sec" => Some(Unit::Seconds),
        b"ms" => Some(Unit::Millis),
        // two different signs for "micro"
        b"us" | b"\xc2\xb5s" | b"\xce\xbcs" => Some(Unit::Micros),
        b"ns" => Some(Unit::Nanos),
        _ => None,
    }
}

/// A duration for `Row`, see `pack`. A unit written beside the number (`5ms`, `1m2.5s`) matters more than the unit of
/// the format.
pub fn duration(v: &[u8], unit: Unit) -> Option<u32> {
    let mut total = 0.0;
    let mut at = 0;
    let mut found = false;
    while at < v.len() {
        let from = at;
        while at < v.len()
            && (v[at].is_ascii_digit()
                || matches!(v[at], b'.' | b'+')
                || (matches!(v[at], b'e' | b'E' | b'-') && at > from))
        {
            at += 1;
        }
        let number = decimal(&v[from..at])?;
        while v.get(at) == Some(&b' ') {
            at += 1;
        }
        let from = at;
        while at < v.len() && !v[at].is_ascii_digit() {
            at += 1;
        }
        let micros = match &v[from..at] {
            b"m" => 6e7,
            b"h" => 3.6e9,
            text => match if text.is_empty() {
                unit
            } else {
                self::unit(text)?
            } {
                Unit::Seconds => 1e6,
                Unit::Millis => 1e3,
                Unit::Micros => 1.0,
                Unit::Nanos => 1e-3,
            },
        };
        total += number * micros;
        found = true;
    }
    (found && total >= 0.0).then(|| pack(total.round() as u64))
}

fn decimal(v: &[u8]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let (mut mantissa, mut scale, mut dot) = (0u64, 1.0, false);
    if v.len() <= 17 && v.iter().all(|c| c.is_ascii_digit() || *c == b'.') {
        for &c in v {
            if c == b'.' {
                if dot {
                    return None;
                }
                dot = true;
            } else {
                mantissa = mantissa * 10 + (c - b'0') as u64;
                if dot {
                    scale *= 10.0;
                }
            }
        }
        return Some(mantissa as f64 / scale);
    }
    std::str::from_utf8(v).ok()?.parse().ok()
}

/// An address without the port and without the notation of IPv4 inside IPv6. The first one is taken from a list of
/// X-Forwarded-For.
pub fn client(value: Text<'_>) -> Text<'_> {
    let (from, to) = client_range(&value);
    match value {
        Cow::Borrowed(v) => Cow::Borrowed(&v[from..to]),
        Cow::Owned(v) => Cow::Owned(v[from..to].to_vec()),
    }
}

pub fn client_range(v: &[u8]) -> (usize, usize) {
    let mut to = memchr::memchr2(b',', b' ', v).unwrap_or(v.len());
    let mut from = 0;
    if v.first() == Some(&b'[')
        && let Some(end) = memchr::memchr(b']', v)
    {
        (from, to) = (1, end);
    } else {
        let mut colons = memchr::memchr_iter(b':', &v[..to]);
        if let (Some(colon), None) = (colons.next(), colons.next()) {
            to = colon;
        }
    }
    if v[from..to].len() > 7
        && v[from..to][..7].eq_ignore_ascii_case(b"::ffff:")
        && v[from..to].contains(&b'.')
    {
        from += 7;
        if let Some(colon) = memchr::memchr(b':', &v[from..to]) {
            to = from + colon;
        }
    }
    (from, to)
}

/// Looks like IPv4 or IPv6 (maybe with a port).
pub fn is_ip(v: &[u8]) -> bool {
    let (from, to) = client_range(v);
    std::str::from_utf8(&v[from..to]).is_ok_and(|s| s.parse::<std::net::IpAddr>().is_ok())
}

pub fn level(v: &[u8]) -> Option<Level> {
    if v.is_empty() || v.len() > 11 {
        return None;
    }
    let mut buffer = [0u8; 11];
    let word = &mut buffer[..v.len()];
    word.copy_from_slice(v);
    word.make_ascii_lowercase();
    Some(match &*word {
        b"trace" | b"trc" | b"trce" | b"verbose" | b"vrb" | b"finest" | b"finer" | b"silly"
        | b"5" | b"10" => Level::Trace,
        b"debug" | b"dbg" | b"dbug" | b"fine" | b"debug1" | b"debug2" | b"debug3" | b"7"
        | b"20" | b"." => Level::Debug,
        b"info" | b"inf" | b"information" | b"log" | b"note" | b"config" | b"system" | b"6"
        | b"30" => Level::Info,
        // `*`, `#`, `.` are the levels of Redis
        b"notice" | b"ntc" | b"*" => Level::Notice,
        b"warn" | b"warning" | b"wrn" | b"4" | b"40" | b"#" => Level::Warn,
        b"error" | b"err" | b"eror" | b"severe" | b"fail" | b"e" | b"3" | b"50" => Level::Error,
        b"fatal" | b"ftl" | b"crit" | b"critical" | b"crt" | b"alert" | b"emerg" | b"emergency"
        | b"panic" | b"dpanic" | b"0" | b"1" | b"2" | b"60" => Level::Fatal,
        b"i" => Level::Info,
        b"w" => Level::Warn,
        b"f" => Level::Fatal,
        b"d" | b"d1" | b"d2" | b"d3" | b"d4" | b"d5" => Level::Debug,
        _ => return None,
    })
}

/// Rank of a field named in the format itself: it wins over the dictionary, however deep it is.
const CHOSEN: u8 = u8::MAX;

/// What the name of a field means. Of several fitting fields of a record the one with the lower rank is taken.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Alias {
    pub role: Role,
    pub rank: u8,
    /// The unit of a duration; `None`: a fraction is seconds, a whole number is milliseconds.
    pub unit: Option<Unit>,
    /// Only on the top level of JSON: inside nested objects the word means something else.
    pub top: bool,
    /// The second meaning of the same word, if the value does not fit the first one.
    pub other: Option<Role>,
    /// Number of the field in `fields` of the format.
    pub own: Option<u8>,
}

impl Alias {
    /// The unit of this value; `unit`: known for the whole format.
    pub fn unit(&self, value: &[u8], unit: Option<Unit>) -> Unit {
        self.unit.or(unit).unwrap_or(if value.contains(&b'.') {
            Unit::Seconds
        } else {
            Unit::Millis
        })
    }
}

/// `Http-User_Agent` and `httpUserAgent` are one and the same name.
pub fn normalize<'b>(name: &[u8], buffer: &'b mut [u8; 64]) -> &'b [u8] {
    let mut len = 0;
    for &c in name {
        if c.is_ascii_alphanumeric() && len < buffer.len() {
            buffer[len] = c.to_ascii_lowercase();
            len += 1;
        }
    }
    &buffer[..len]
}

/// Names from `fields.toml`.
#[derive(Default, Clone)]
pub struct Dictionary(HashMap<Box<[u8]>, Alias, foldhash::fast::FixedState>);

impl Dictionary {
    /// Adds names; a known one gets the new meaning.
    pub fn extend(&mut self, words: &Words) -> Result<()> {
        let mut new: HashMap<Box<[u8]>, Alias, foldhash::fast::FixedState> = HashMap::default();
        for (&role, names) in words {
            let keys: Vec<(&str, &Vec<String>)> = match names {
                Names::List(list) => vec![("first", list)],
                Names::Ranks(ranks) => ranks
                    .iter()
                    .map(|(key, list)| (key.as_str(), list))
                    .collect(),
            };
            for (key, list) in keys {
                let mut alias = Alias {
                    role,
                    rank: 0,
                    unit: None,
                    top: false,
                    other: None,
                    own: None,
                };
                for word in key.split(' ') {
                    match word {
                        "first" | "auto" => {}
                        "second" => alias.rank = 1,
                        "third" => alias.rank = 2,
                        "fourth" => alias.rank = 3,
                        "top" => alias.top = true,
                        word => {
                            alias.unit = Some(unit(word.as_bytes()).with_context(|| format!(
                                "«{word}» in «{key}»: expected first, second, third, fourth, top, auto, s, ms, us or ns"
                            ))?)
                        }
                    }
                }
                for name in list {
                    let name = normalize(name.as_bytes(), &mut [0; 64]).into();
                    new.entry(name)
                        .and_modify(|known| known.other = Some(role))
                        .or_insert(alias);
                }
            }
        }
        self.0.extend(new);
        Ok(())
    }

    /// The dictionary of a format that says itself what its fields are: `client = "ClientHost"`. The names on the left are
    /// those allowed in `line` (`variables`); any other name there is the user's own field.
    pub fn with(
        &self,
        fields: &IndexMap<String, String>,
        variables: &Dictionary,
        unit: Option<Unit>,
    ) -> Dictionary {
        let mut all = self.clone();
        for (number, (name, field)) in fields.iter().enumerate() {
            let known = variables.find(name.as_bytes());
            let usual = self.find(field.as_bytes());
            let mut alias = match (known, usual) {
                (Some(known), _) => Alias {
                    role: known.role,
                    rank: CHOSEN,
                    unit: if name == "duration" {
                        unit.or(usual.and_then(|a| a.unit))
                    } else {
                        known.unit
                    },
                    top: false,
                    other: None,
                    own: None,
                },
                // the user's own name does not take away what the field means by itself
                (None, Some(usual)) => usual,
                (None, None) => Alias {
                    role: Role::Own,
                    rank: 0,
                    unit: None,
                    top: false,
                    other: None,
                    own: None,
                },
            };
            alias.own = Some(number as u8);
            all.0
                .insert(normalize(field.as_bytes(), &mut [0; 64]).into(), alias);
        }
        all
    }

    pub fn get(&self, normal: &[u8]) -> Option<Alias> {
        self.0.get(normal).copied()
    }

    pub fn find(&self, name: &[u8]) -> Option<Alias> {
        self.get(normalize(name, &mut [0; 64]))
    }
}

/// Builds a record from named values: of several fitting fields the best one stays.
pub struct Builder<'a> {
    pub record: Record<'a>,
    best: [u8; ROLES],
    unit: Option<Unit>,
}

impl<'a> Builder<'a> {
    /// `unit`: what a duration is measured in when its name does not tell it.
    pub fn new(unit: Option<Unit>) -> Self {
        Builder {
            record: Record::default(),
            best: [u8::MAX; ROLES],
            unit,
        }
    }

    /// `depth`: the deeper a field, the less it is trusted.
    pub fn offer(&mut self, alias: Alias, depth: u8, value: Text<'a>, clock: &mut Clock) {
        let v = value.as_ref();
        if is_none(v) {
            return;
        }
        let digit = v[0].is_ascii_digit();
        let (mut role, mut unit) = (alias.role, alias.unit(v, self.unit));
        match role {
            // the Heroku router calls the response time this: `service=12ms`
            Role::Source if digit && v.ends_with(b"ms") => {
                (role, unit) = (Role::Duration, Unit::Millis)
            }
            Role::Url if !matches!(v[0], b'/' | b'*') && !v.starts_with(b"http") => {
                match alias.other {
                    Some(other) => role = other,
                    None => return,
                }
            }
            Role::Request if !is_method(&v[..memchr::memchr(b' ', v).unwrap_or(0)]) => return,
            // Monolog writes both the number 200 and the word INFO
            Role::Level if level(v).is_none() => return,
            Role::Status if !digit || v.len() != 3 => return,
            _ => {}
        }
        let rank = match alias.rank {
            CHOSEN => 0,
            rank => 1 + rank + depth * 4,
        };
        if rank < self.best[role as usize] && self.record.set(role, unit, value, clock) {
            self.best[role as usize] = rank;
        }
    }

    /// A finished record. Without an address and a message the whole line is shown.
    pub fn finish(mut self, line: &'a [u8]) -> Record<'a> {
        self.record.settle();
        self.record.or_line(line);
        self.record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_with_and_without_unit() {
        for (text, unit, micros) in [
            ("0.026", Unit::Seconds, 26_000),
            ("30898", Unit::Nanos, 31),
            ("2.5", Unit::Millis, 2500),
            ("10131", Unit::Micros, 10_131),
            ("5ms", Unit::Seconds, 5000),
            ("1m2.5s", Unit::Millis, 62_500_000),
            ("12.5µs", Unit::Seconds, 13),
            ("3.0898e-05", Unit::Seconds, 31),
            ("0.030000s", Unit::Millis, 30_000),
            ("1.793 ms", Unit::Seconds, 1793),
            ("+15", Unit::Millis, 15_000),
        ] {
            assert_eq!(duration(text.as_bytes(), unit), Some(micros), "{text}");
        }
        for text in ["", "-", "abc", "5 apples"] {
            assert_eq!(duration(text.as_bytes(), Unit::Seconds), None, "{text}");
        }
    }

    #[test]
    fn clients() {
        for (text, ip) in [
            ("10.77.1.1:57922", "10.77.1.1"),
            ("::ffff:10.77.1.1", "10.77.1.1"),
            ("[2001:db8::1]:443", "2001:db8::1"),
            ("2001:db8::1", "2001:db8::1"),
            ("1.2.3.4, 5.6.7.8", "1.2.3.4"),
            ("host.example", "host.example"),
        ] {
            assert_eq!(
                client(Cow::Borrowed(text.as_bytes())).as_ref(),
                ip.as_bytes()
            );
        }
    }
}
