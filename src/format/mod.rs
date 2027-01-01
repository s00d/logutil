//! Parsing lines. All go one way: `peel` takes off colours and envelopes, `split` divides a line into named pieces,
//! `meaning` turns them into a record. The formats themselves are data, see `config/formats.toml`.

mod columns;
pub mod detect;
pub mod guess;
pub mod meaning;
pub mod peel;
pub mod servers;
pub mod split {
    pub mod json;
    pub mod lines;
    pub mod pairs;
    pub mod table;
    pub mod template;
    pub mod words;
}
pub mod time;

pub use columns::Layout;
use meaning::{Dictionary, Level, NO_DURATION, NO_SIZE, NO_TIME, Record, Text, micros};
use peel::{Wrap, strip_ansi};
use split::json::{self, Json, Keys};
use split::{lines::Lines, pairs, table::Table, template::Template};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use time::Clock;

/// Where the fields of a line go: a name and a decoded value.
pub type Each<'f> = dyn FnMut(&str, &[u8]) + 'f;
/// Which names are needed: the others are not decoded.
pub type Need<'f> = dyn Fn(&str) -> bool + 'f;

pub enum Rule {
    Line(Template),
    /// A line of an application log: the message is read further by its look.
    Message(Box<(Template, guess::Guess)>),
    Lines(Box<Lines>),
    Json(Json),
    Pairs(Arc<Dictionary>),
    Table(Table),
    /// An application log: time, level, source and message are found by their looks.
    Text(guess::Guess),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Origin {
    BuiltIn,
    /// From the user's file.
    User(PathBuf),
    /// From the settings of a server.
    Server(PathBuf),
}

pub struct Format {
    pub name: String,
    /// Programs that write this way: their names fit `--preset` too.
    pub programs: Vec<String>,
    pub about: String,
    pub origin: Origin,
    pub time: Option<Arc<str>>,
    pub rule: Rule,
}

impl Format {
    /// A format found in the file itself.
    fn found(name: &str, rule: Rule) -> Arc<Format> {
        Arc::new(Format {
            name: name.into(),
            programs: Vec::new(),
            about: String::new(),
            origin: Origin::BuiltIn,
            time: None,
            rule,
        })
    }

    pub fn is_named(&self, name: &str) -> bool {
        self.programs
            .iter()
            .chain([&self.name])
            .any(|n| n.eq_ignore_ascii_case(name))
    }

    pub fn is_text(&self) -> bool {
        matches!(self.rule, Rule::Text(_))
    }

    #[inline]
    fn parse<'a>(&self, line: &'a [u8], keys: &mut Keys, clock: &mut Clock) -> Option<Record<'a>> {
        clock.follow(self.time.as_ref());
        match &self.rule {
            Rule::Line(rule) => rule.parse(line, clock),
            Rule::Message(rule) => {
                let mut record = rule.0.parse(line, clock)?;
                rule.1.complete(line, &mut record, keys, clock);
                Some(record)
            }
            Rule::Lines(rule) => rule.parse(line, clock),
            Rule::Json(rule) => rule.parse(line, keys, clock),
            Rule::Pairs(dictionary) => pairs::parse(line, dictionary, clock),
            Rule::Table(rule) => rule.parse(line, clock),
            Rule::Text(rule) => rule.parse(line, keys, clock),
        }
    }

    /// Fields the program calls its own way.
    fn fields(&self, record: &Record, need: &Need, clock: &mut Clock, each: &mut Each) {
        let line = record.inner;
        match &self.rule {
            Rule::Line(rule) => rule.fields(line, record.wide, need, clock, each),
            Rule::Message(rule) => {
                rule.0.fields(line, record.wide, need, clock, each);
                guess::inner_fields(line, each);
            }
            Rule::Lines(rule) => rule.fields(line, need, clock, each),
            Rule::Json(rule) => rule.fields(line, each),
            Rule::Pairs(_) => pairs::fields(line, each),
            Rule::Table(rule) => rule.fields(line, need, each),
            Rule::Text(rule) => rule.fields(record, clock, each),
        }
    }
}

/// Fields that records of any format have.
pub const COMMON: [&str; 11] = [
    "client", "method", "url", "query", "status", "host", "agent", "referer", "level", "source",
    "message",
];

/// The request body, whatever it is called: `$request_body`, `requestBody`, `body`.
pub fn is_body(name: &str) -> bool {
    let name = name.as_bytes();
    name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(b"body")
}

/// Pairs `a=1&b=2` from an address or a body, decoded. `want`: only this one is needed.
pub fn form(text: &[u8], want: Option<&str>, each: &mut Each) {
    let decode = |value: &[u8]| {
        let spaced: Vec<u8> = value
            .iter()
            .map(|c| if *c == b'+' { b' ' } else { *c })
            .collect();
        let mut out = Vec::with_capacity(value.len());
        percent_decode(&spaced, &mut out);
        out
    };
    for pair in text.split(|c| *c == b'&') {
        let (name, value) = pair.split_at(memchr::memchr(b'=', pair).unwrap_or(pair.len()));
        // a binary body and XML also contain `=`, but they have no names
        if name.is_empty() || name.len() > 200 || name.iter().any(|c| *c <= b' ' || *c == b'<') {
            continue;
        }
        let name = if memchr::memchr2(b'%', b'+', name).is_some() {
            Cow::Owned(decode(name))
        } else {
            Cow::Borrowed(name)
        };
        let name = String::from_utf8_lossy(&name);
        if want.is_none_or(|want| want.eq_ignore_ascii_case(&name)) {
            each(&name, &decode(value.get(1..).unwrap_or_default()));
        }
    }
}

/// Fields of a body: JSON or pairs of a form.
pub fn body(text: &[u8], want: Option<&str>, each: &mut Each) {
    let text = text.trim_ascii_start();
    if text.starts_with(b"{") {
        json::fields(text, &mut |name, value| {
            if want.is_none_or(|want| want.eq_ignore_ascii_case(name)) {
                each(name, value);
            }
        });
    } else if memchr::memchr(b'=', text).is_some() {
        form(text, want, each);
    }
}

/// The path without the query: `/a?b` and `/a?c` are one page.
pub fn split_target<'a>(target: &'a Text) -> (&'a [u8], &'a [u8]) {
    match memchr::memchr2(b'?', b'#', target) {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, b""),
    }
}

/// What a line turned into. One value lives per thread, so the record is not in the heap.
#[allow(clippy::large_enum_variant)]
pub enum Parsed<'a> {
    Record(Record<'a>),
    /// A table header, a W3C comment, an empty line: neither a record nor an error.
    Service,
    Unknown,
}

/// How to read a particular file: envelopes from the outside in, then formats in order.
#[derive(Default)]
pub struct Reader {
    pub wraps: Vec<Wrap>,
    pub formats: Vec<Arc<Format>>,
    /// Remove the colour codes of a terminal.
    ansi: bool,
    /// The name of the server the addresses of almost all requests begin with: in a list it is only in the way.
    site: Option<Vec<u8>>,
    /// Texts inside messages beside which a known value stands.
    pub inside: Arc<Vec<Template>>,
    /// The number of the format for messages of a start script, `WARNING: ...`: they occur only before the first
    /// record with a time.
    pub starting: Option<u8>,
}

/// Working memory of one thread.
#[derive(Default)]
pub struct Scratch {
    unwrapped: [Vec<u8>; 4],
    keys: Keys,
}

impl Reader {
    /// All fields of a record with their names: those common to any format, the format's own fields, `arg.NAME` from
    /// the address and `body.NAME` from the request body. `want`: only one of them is needed.
    pub fn fields(&self, record: &Record, want: Option<&str>, clock: &mut Clock, each: &mut Each) {
        let number = match want {
            Some(want) if want.eq_ignore_ascii_case("size") && record.size != NO_SIZE => {
                record.size.to_string()
            }
            Some(want)
                if want.eq_ignore_ascii_case("duration") && record.duration != NO_DURATION =>
            {
                format!("{} s", micros(record.duration) as f64 / 1e6)
            }
            _ => return self.texts(record, want, clock, each),
        };
        // in the log this field usually has another name (`$request_time`); if it is the same, it is shown as written
        let mut found = false;
        self.texts(record, want, clock, &mut |name, value| {
            found = true;
            each(name, value);
        });
        if !found {
            each(want.unwrap_or_default(), number.as_bytes());
        }
    }

    fn texts(&self, record: &Record, want: Option<&str>, clock: &mut Clock, each: &mut Each) {
        let wanted = |name: &str| want.is_none_or(|want| want.eq_ignore_ascii_case(name));
        let (path, query) = split_target(&record.target);
        let query = if record.query.is_empty() {
            query
        } else {
            &record.query
        };
        let status = record.status.to_string();
        let status = if record.status == 0 { "" } else { &status };
        let common: [&[u8]; COMMON.len()] = [
            &record.client,
            &record.method,
            path,
            query,
            status.as_bytes(),
            &record.host,
            &record.agent,
            &record.referer,
            record.level.name().as_bytes(),
            &record.source,
            &record.message,
        ];
        let known = |name: &str| {
            COMMON
                .iter()
                .position(|c| c.eq_ignore_ascii_case(name))
                .map(|at| common[at])
                .filter(|v| !is_none(v))
        };
        for (name, value) in COMMON.iter().zip(common) {
            if !is_none(value) && wanted(name) {
                each(name, value);
            }
        }
        // the part of a name after `arg.` or `body.`; `None`: these fields are not needed
        let inside = |prefix: &str| match want {
            None => Some(None),
            Some(want) => want.strip_prefix(prefix).map(Some),
        };
        if let Some(want) = inside("arg.") {
            form(query, want, &mut |name, value| {
                each(&format!("arg.{name}"), value)
            });
        }
        let body_want = inside("body.");
        if want.is_some_and(|w| known(w).is_some()) || want.is_some() && inside("arg.").is_some() {
            return;
        }
        self.outer_fields(record, &wanted, clock, each);
        let Some(format) = self.formats.get(record.format as usize) else {
            return;
        };
        clock.follow(format.time.as_ref());
        let need = |name: &str| wanted(name) || body_want.is_some() && is_body(name);
        format.fields(record, &need, clock, &mut |name, value| {
            // an own field with the same name need not be repeated, but only if the value is the same too
            if wanted(name) && known(name).is_none_or(|v| !v.eq_ignore_ascii_case(value)) {
                each(name, value);
            }
            if let Some(want) = body_want.filter(|_| is_body(name)) {
                body(value, want, &mut |name, value| {
                    each(&format!("body.{name}"), value)
                });
            }
        });
        guess::named(&self.inside, &record.message, &wanted, clock, each);
    }

    /// What is written on the envelopes.
    fn outer_fields(
        &self,
        record: &Record,
        wanted: &dyn Fn(&str) -> bool,
        clock: &mut Clock,
        each: &mut Each,
    ) {
        let mut line = Cow::Borrowed(record.outer);
        for wrap in &self.wraps {
            let mut buffer = Vec::new();
            let Some(outer) = wrap.open(&line, &mut buffer, clock) else {
                continue;
            };
            if *wrap == Wrap::DockerJson {
                json::fields(&line, &mut |name, value| {
                    if name != "log" && wanted(name) {
                        each(name, value);
                    }
                });
            }
            outer
                .more
                .into_iter()
                .filter(|(name, value)| !is_none(value) && wanted(name))
                .for_each(|(name, value)| each(name, value));
            line = Cow::Owned(outer.text.to_vec());
        }
    }

    /// Why the line did not fit the template.
    pub fn explain(&self, line: &[u8], clock: &mut Clock) -> Option<String> {
        let (format, template) = self.formats.iter().find_map(|f| {
            if let Rule::Line(t) = &f.rule {
                Some((f, t))
            } else {
                None
            }
        })?;
        clock.follow(format.time.as_ref());
        if self.wraps.is_empty() {
            template.explain(line, clock)
        } else {
            None
        }
    }

    /// Whether the format has such a field: only where the fields are listed beforehand.
    pub fn has(&self, name: &str) -> bool {
        self.formats.iter().any(|f| match &f.rule {
            Rule::Line(rule) => rule.has(name),
            Rule::Message(rule) => rule.0.has(name),
            Rule::Table(rule) => rule.has(name),
            _ => false,
        })
    }

    /// Whether the program itself has given the field its name.
    pub fn describes(&self, name: &str) -> bool {
        self.formats
            .iter()
            .filter(|f| f.origin == Origin::BuiltIn)
            .any(|f| match &f.rule {
                Rule::Line(rule) => rule.has(name),
                Rule::Message(rule) => rule.0.has(name),
                Rule::Lines(rule) => rule.has(name),
                Rule::Json(rule) => rule.has(name),
                _ => false,
            })
    }

    pub fn read<'a>(
        &self,
        line: &'a [u8],
        scratch: &'a mut Scratch,
        clock: &mut Clock,
    ) -> Parsed<'a> {
        // copytruncate leaves a hole of zeros at the beginning of the file
        let line = &line[line.iter().take_while(|&&c| c == 0).count()..];
        if line.iter().all(|c| c.is_ascii_whitespace())
            || matches!(self.formats.first().map(|f| &f.rule), Some(Rule::Table(table)) if table.is_service(line))
        {
            return Parsed::Service;
        }
        let Scratch {
            unwrapped: [ansi, rest @ ..],
            keys,
        } = scratch;
        let line = if self.ansi && memchr::memchr(0x1b, line).is_some() {
            strip_ansi(line, ansi)
        } else {
            line
        };
        match self.unwrap(line, &self.wraps, rest, keys, clock) {
            Parsed::Record(record) => Parsed::Record(Record {
                outer: line,
                ..record
            }),
            other => other,
        }
    }

    fn unwrap<'a>(
        &self,
        line: &'a [u8],
        wraps: &[Wrap],
        buffers: &'a mut [Vec<u8>],
        keys: &mut Keys,
        clock: &mut Clock,
    ) -> Parsed<'a> {
        let (Some((wrap, inner)), Some((buffer, rest))) =
            (wraps.split_first(), buffers.split_first_mut())
        else {
            return self.parse(line, keys, clock);
        };
        let Some(outer) = wrap.open(line, buffer, clock) else {
            return self.unwrap(line, inner, rest, keys, clock);
        };
        let mut record = match self.unwrap(outer.text, inner, rest, keys, clock) {
            Parsed::Record(record) => record,
            _ => Record {
                message: Cow::Borrowed(outer.text),
                inner: outer.text,
                ..Record::default()
            },
        };
        if record.time == NO_TIME {
            record.time = outer.time;
        }
        if record.source.is_empty() {
            record.source = Cow::Borrowed(outer.source);
        }
        if record.level == Level::None && !record.is_request() {
            record.level = outer.level;
        }
        Parsed::Record(record)
    }

    fn parse<'a>(&self, line: &'a [u8], keys: &mut Keys, clock: &mut Clock) -> Parsed<'a> {
        for (index, format) in self.formats.iter().enumerate() {
            if let Some(mut record) = format.parse(line, keys, clock) {
                (record.inner, record.format) = (line, index as u8);
                if matches!(format.rule, Rule::Json(_)) && !record.is_request() {
                    self.measure(&mut record, clock);
                }
                if record.target.starts_with(b"http") {
                    record.split_site(self.site.as_deref());
                }
                return Parsed::Record(record);
            }
        }
        Parsed::Unknown
    }

    /// What a message in JSON says in words; the fields of JSON itself matter more.
    fn measure(&self, record: &mut Record, clock: &mut Clock) {
        let found = guess::measures(&self.inside, &record.message, clock);
        let (client, status, duration) = (
            (record.client.is_empty() && !found.client.is_empty())
                .then(|| found.client.into_owned()),
            found.status,
            found.duration,
        );
        if let Some(client) = client {
            record.client = Cow::Owned(client);
        }
        if record.status == 0 {
            record.status = status;
        }
        if record.duration == NO_DURATION {
            record.duration = duration;
        }
    }

    /// For the header: "nginx combined · docker".
    pub fn name(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for format in &self.formats {
            if !format.name.is_empty() && !names.contains(&format.name.as_str()) {
                names.push(&format.name);
            }
        }
        let shown = names.len().min(3);
        let mut name = names[..shown].join(" + ");
        if names.len() > shown {
            name.push_str(" + …");
        }
        for wrap in &self.wraps {
            name.push_str(" · ");
            name.push_str(wrap.name());
        }
        name
    }

    fn lines(&self) -> Option<&Lines> {
        self.formats.iter().find_map(|f| {
            if let Rule::Lines(lines) = &f.rule {
                Some(&**lines)
            } else {
                None
            }
        })
    }

    /// An unfinished piece of a record: it continues in the next line of the file.
    fn is_partial(&self, line: &[u8]) -> bool {
        self.wraps.first().is_some_and(|wrap| wrap.is_partial(line))
    }

    /// Whether this log has records of several lines of the file that are parsed only as a whole.
    pub fn is_long(&self) -> bool {
        self.lines().is_some() || self.wraps.first().is_some_and(|w| w.cuts())
    }

    /// Whether a border of records passes between these lines. The beginning and the end of a record are determined
    /// nowhere else.
    pub fn is_border(&self, previous: &[u8], line: &[u8], clock: &mut Clock) -> bool {
        !self.is_partial(previous)
            && self
                .lines()
                .is_none_or(|lines| lines.starts(previous, line, clock))
    }

    /// After this line the record may still go on.
    pub fn is_open(&self, line: &[u8]) -> bool {
        self.is_partial(line) || self.lines().is_some()
    }

    /// Where the record that begins at `from` ends, without empty lines at the end, and where the next one begins.
    pub fn whole(&self, data: &[u8], from: usize, clock: &mut Clock) -> (usize, usize) {
        let (mut line, mut next) = line_at(data, from);
        let mut end = from + line.len();
        while next < data.len() {
            let (following, after) = line_at(data, next);
            if self.is_border(line, following, clock) {
                break;
            }
            if !following.trim_ascii().is_empty() {
                end = next + following.len();
            }
            (line, next) = (following, after);
        }
        (end, next)
    }

    /// A record as the parser sees it: the pieces Docker cut it into are joined.
    pub fn logical<'a>(&self, raw: &'a [u8]) -> Text<'a> {
        let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
        let first = &raw[..memchr::memchr(b'\n', raw).unwrap_or(raw.len())];
        if first.len() == raw.len() || !self.is_partial(first) {
            return Cow::Borrowed(raw);
        }
        let mut whole = first.to_vec();
        raw[first.len() + 1..]
            .split(|c| *c == b'\n')
            .fold(0, |from, line| self.wraps[0].join(&mut whole, line, from));
        Cow::Owned(whole)
    }
}

/// The line without its line feed and the beginning of the next one.
pub fn line_at(data: &[u8], at: usize) -> (&[u8], usize) {
    let end = memchr::memchr(b'\n', &data[at..]).map_or(data.len(), |len| at + len);
    let line = &data[at..end];
    (line.strip_suffix(b"\r").unwrap_or(line), end + 1)
}

/// This is how servers write that there is no value.
pub fn is_none(value: &[u8]) -> bool {
    value.is_empty() || value == b"-"
}

/// `%27` -> `'`.
pub fn percent_decode(value: &[u8], out: &mut Vec<u8>) {
    let hex = |at: usize| value.get(at).and_then(|c| (*c as char).to_digit(16));
    let mut at = 0;
    while at < value.len() {
        if value[at] == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(value[at]);
            at += 1;
        }
    }
}

/// The reverse of what servers escape: `\xNN`, `\uNNNN`, `\"`, `\\`, `\n`.
pub fn unescape(value: &[u8]) -> Text<'_> {
    let Some(first) = memchr::memchr(b'\\', value) else {
        return Cow::Borrowed(value);
    };
    let mut out = Vec::with_capacity(value.len());
    out.extend_from_slice(&value[..first]);
    let hex = |from: usize, len: usize| {
        value
            .get(from..from + len)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u32::from_str_radix(h, 16).ok())
    };
    let mut at = first;
    while at < value.len() {
        if value[at] != b'\\' || at + 1 == value.len() {
            out.push(value[at]);
            at += 1;
            continue;
        }
        let code = value[at + 1];
        at += 2;
        match code {
            b'x' if hex(at, 2).is_some() => {
                out.push(hex(at, 2).unwrap_or(0) as u8);
                at += 2;
            }
            b'u' if hex(at, 4).is_some() => {
                let mut c = hex(at, 4).unwrap_or(0);
                at += 4;
                if (0xd800..0xdc00).contains(&c)
                    && value.get(at..at + 2) == Some(b"\\u")
                    && let Some(low @ 0xdc00..0xe000) = hex(at + 2, 4)
                {
                    c = 0x10000 + ((c - 0xd800) << 10) + (low - 0xdc00);
                    at += 6;
                }
                let c = char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'"' | b'\\' | b'/' | b'\'' => out.push(code),
            _ => out.extend_from_slice(&[b'\\', code]),
        }
    }
    Cow::Owned(out)
}
