//! Смысл значений: какое поле что означает, числа, длительности, адреса, уровни. Только здесь из имени и текста
//! получается часть записи.

use super::is_none;
use super::time::Clock;
use crate::config::{Names, Words};
use anyhow::{Context, Result};
use hashbrown::HashMap;
use serde::Deserialize;
use std::borrow::Cow;

pub const NO_TIME: i64 = i64::MIN;
pub const NO_SIZE: u64 = u64::MAX;
pub const NO_DURATION: u32 = u32::MAX;
const MILLIS: u32 = 1 << 31;

/// Длительность, как она хранится: до 35 минут это микросекунды, дальше миллисекунды со старшим битом.
/// Большее время это всегда большее число, поэтому сравнивать можно не раскрывая.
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
    /// Своё поле: в записи для него места нет.
    #[serde(skip)]
    Own,
    Time,
    Day,
    Clock,
    Client,
    /// `GET /path HTTP/1.1` одним полем.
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
    /// Как это поле зовут в подробностях, фильтре и `--show`.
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

/// По порядку номеров.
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

/// Разобранная строка. Поля ссылаются на неё; копируется только то, что было экранировано.
#[derive(Clone, Debug)]
pub struct Record<'a> {
    pub time: i64,
    pub client: Text<'a>,
    pub method: Text<'a>,
    /// Как в журнале: путь или полный адрес, с запросом после `?`.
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
    /// Строка запроса была, но это не HTTP (мусор, TLS в открытый порт).
    pub bad_request: bool,
    /// Формат сам говорит, что это запрос, даже без метода и статуса.
    pub request: bool,
    /// Строка совпала с форматом до последнего знака.
    pub exact: bool,
    /// Промежутки между столбцами читались как один разделитель, см. `Template::parse`.
    pub wide: bool,
    /// Строка без обёрток и номер прочитавшего её формата: отсюда берутся остальные поля, см. `Reader::fields`.
    pub inner: &'a [u8],
    /// Строка вместе с обёртками.
    pub outer: &'a [u8],
    pub format: u8,
    /// Дата и время, пока они лежат в разных полях, см. `settle`.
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

    /// Сколько полезных полей найдено: по этому числу выбирается формат. Порт на месте статуса и слово на месте адреса не считаются.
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

    /// Кладёт значение в поле по его роли. `false`: значение не может быть таким полем.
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
            // микро- и наносекунды без единицы бывают только целыми: по этому отличаются `%D` и `$request_time`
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

    /// `GET /path HTTP/1.1`, без протокола тоже годится.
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

    /// Запроса и сообщения в строке не нашлось: показывается она вся.
    pub fn or_line(&mut self, line: &'a [u8]) {
        if !self.is_request() && self.message.is_empty() {
            self.message = Cow::Borrowed(line);
        }
    }

    /// Статус и клиент без адреса и сообщения: сервер не смог прочитать запрос.
    pub fn settle(&mut self) {
        self.bad_request |= self.target.is_empty()
            && self.message.is_empty()
            && self.status != 0
            && !self.client.is_empty();
    }

    /// `https://shop.example:443/a`: имя сервера уходит в своё поле; у всех строк одинаковое (`site`) убирается из адреса.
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

/// Имя сервера в полном адресе и где начинается путь (`usize::MAX`: пути нет).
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

/// Методы HTTP и WebDAV; номер в этой таблице хранится в записи, 0 это «нет» или незнакомый.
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

/// Номер `POST`: так отправляют пароль.
pub const POST: u8 = 2;

pub fn method_id(method: &[u8]) -> u8 {
    METHODS
        .iter()
        .position(|m| m.as_bytes() == method)
        .unwrap_or(0) as u8
}

/// Похоже на метод: заглавные латинские буквы. Незнакомые тоже бывают.
pub fn is_method(v: &[u8]) -> bool {
    (3..=16).contains(&v.len()) && v.iter().all(|c| c.is_ascii_uppercase() || *c == b'-')
}

/// Статус, который серверы действительно отдают: порт 443 на месте статуса это не статус.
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
            // размеры вида 12.0 встречаются в JSON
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

/// Единица, как её пишут рядом с числом.
pub fn unit(text: &[u8]) -> Option<Unit> {
    match text {
        b"s" | b"sec" => Some(Unit::Seconds),
        b"ms" => Some(Unit::Millis),
        // два разных знака «микро»
        b"us" | b"\xc2\xb5s" | b"\xce\xbcs" => Some(Unit::Micros),
        b"ns" => Some(Unit::Nanos),
        _ => None,
    }
}

/// Длительность для `Row`, см. `pack`. Единица, написанная рядом с числом (`5ms`, `1m2.5s`), важнее единицы формата.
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

/// Адрес без порта и без записи IPv4 внутри IPv6. Из списка X-Forwarded-For берётся первый.
pub fn client(value: Text<'_>) -> Text<'_> {
    let (from, to) = client_range(&value);
    match value {
        Cow::Borrowed(v) => Cow::Borrowed(&v[from..to]),
        Cow::Owned(v) => Cow::Owned(v[from..to].to_vec()),
    }
}

fn client_range(v: &[u8]) -> (usize, usize) {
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

/// Похоже на IPv4 или IPv6 (возможно, с портом).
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
        | b"20" => Level::Debug,
        b"info" | b"inf" | b"information" | b"log" | b"note" | b"config" | b"system" | b"6"
        | b"30" => Level::Info,
        b"notice" | b"ntc" => Level::Notice,
        b"warn" | b"warning" | b"wrn" | b"4" | b"40" => Level::Warn,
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

/// Что означает имя поля. Из нескольких подходящих полей записи берётся то, у которого меньше ранг.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Alias {
    pub role: Role,
    pub rank: u8,
    /// Единица длительности; `None`: дробь это секунды, целое миллисекунды.
    pub unit: Option<Unit>,
    /// Только на верхнем уровне JSON: внутри вложенных объектов слово значит другое.
    pub top: bool,
    /// Второй смысл того же слова, если значение не подходит первому.
    pub other: Option<Role>,
}

impl Alias {
    /// Единица этого значения; `unit`: известная для всего формата.
    pub fn unit(&self, value: &[u8], unit: Option<Unit>) -> Unit {
        self.unit.or(unit).unwrap_or(if value.contains(&b'.') {
            Unit::Seconds
        } else {
            Unit::Millis
        })
    }
}

/// `Http-User_Agent` и `httpUserAgent` это одно и то же имя.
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

/// Имена из `fields.toml`.
#[derive(Default)]
pub struct Dictionary(HashMap<Box<[u8]>, Alias, foldhash::fast::FixedState>);

impl Dictionary {
    /// Добавляет имена; уже известное получает новый смысл.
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

    pub fn get(&self, normal: &[u8]) -> Option<Alias> {
        self.0.get(normal).copied()
    }

    pub fn find(&self, name: &[u8]) -> Option<Alias> {
        self.get(normalize(name, &mut [0; 64]))
    }
}

/// Собирает запись из названных значений: из нескольких подходящих полей остаётся лучшее.
pub struct Builder<'a> {
    pub record: Record<'a>,
    best: [u8; ROLES],
    unit: Option<Unit>,
}

impl<'a> Builder<'a> {
    /// `unit`: чем измеряется длительность, название которой этого не говорит.
    pub fn new(unit: Option<Unit>) -> Self {
        Builder {
            record: Record::default(),
            best: [u8::MAX; ROLES],
            unit,
        }
    }

    /// `depth`: чем глубже поле, тем меньше ему веры.
    pub fn offer(&mut self, alias: Alias, depth: u8, value: Text<'a>, clock: &mut Clock) {
        let v = value.as_ref();
        if is_none(v) {
            return;
        }
        let digit = v[0].is_ascii_digit();
        let (mut role, mut unit) = (alias.role, alias.unit(v, self.unit));
        match role {
            // роутер Heroku зовёт так время ответа: `service=12ms`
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
            // Monolog пишет и число 200, и слово INFO
            Role::Level if level(v).is_none() => return,
            Role::Status if !digit || v.len() != 3 => return,
            _ => {}
        }
        let rank = alias.rank + depth * 4;
        if rank < self.best[role as usize] && self.record.set(role, unit, value, clock) {
            self.best[role as usize] = rank;
        }
    }

    /// Готовая запись. Без адреса и без сообщения показывается вся строка.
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
