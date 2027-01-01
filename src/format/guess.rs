//! Lines of an unknown kind: the time is found by its look, the level and the source by their place, an HTTP request
//! by its method. Any application log is read this way, the rest of the line becomes the message.

use super::columns::{self, Layout};
use super::meaning::{self, Dictionary, Level, NO_DURATION, NO_TIME, Record};
use super::split::json::{self, Json, Keys};
use super::split::pairs;
use super::split::template::Template;
use super::{Each, time::Clock};
use memchr::memmem;
use std::borrow::Cow;
use std::sync::Arc;

pub const NAME: &str = "app log";

/// What a record begins with; the other lines continue the previous one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    Time,
    Level,
    /// Each line is on its own: text without a time or a line from an envelope.
    Any,
}

pub struct Guess {
    anchor: Anchor,
    /// Columns of a request log found by a sample of the file.
    layout: Option<Layout>,
    json: Json,
    dictionary: Arc<Dictionary>,
    /// Texts inside messages beside which a known value stands.
    inside: Arc<Vec<Template>>,
}

/// Where in a line the time may stand: further on it is the text of the message.
const TIME_WITHIN: usize = 72;

fn boundary(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'[' | b'(' | b'<' | b'>' | b'"' | b'|' | b'\t' | b'='
    )
}

/// The time at the beginning of a line: position, length, value.
pub fn locate(line: &[u8], clock: &mut Clock) -> Option<(usize, usize, i64)> {
    // continuations have an indent; a record has no more than two spaces
    if line.starts_with(b"\t") || line.starts_with(b"   ") {
        return None;
    }
    // klog: `I1231 05:15:13.238000`
    if matches!(line.first(), Some(b'I' | b'W' | b'E' | b'F'))
        && line.get(5) == Some(&b' ')
        && let Some((time, len)) = clock.klog(&line[1..])
    {
        return Some((1, len, time));
    }
    let mut words = 0;
    for at in 0..line.len().min(TIME_WITHIN) {
        let c = line[at];
        if at > 0 && !boundary(line[at - 1]) {
            continue;
        }
        if at > 0 && c != b' ' && line[at - 1] == b' ' {
            words += 1;
            if words > 5 {
                return None;
            }
        }
        if !(c.is_ascii_digit() || c.is_ascii_uppercase()) {
            continue;
        }
        if let Some((time, len)) = clock.parse_at(&line[at..]) {
            // a bare number is a time only if the line begins with it
            let number = line[at..at + len]
                .iter()
                .all(|c| c.is_ascii_digit() || *c == b'.');
            if number
                && (at > 0
                    || line[0] != b'1'
                    || !matches!(line.get(len), Some(b' ' | b':' | b'\t' | b',' | b'|')))
            {
                continue;
            }
            return Some((at, len, time));
        }
    }
    None
}

/// `INFO: ...`, `[error] ...`, `warn - ...`
pub fn starts_with_level(line: &[u8]) -> bool {
    let from = matches!(line.first(), Some(b'[' | b'<')) as usize;
    let len = line[from..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    len >= 3
        && meaning::level(&line[from..from + len]).is_some()
        && matches!(
            line.get(from + len),
            Some(b':' | b']' | b'>' | b' ' | b'|') | None
        )
        && (from == 1
            || line.get(from + len) != Some(&b' ')
            || line[..len].iter().all(u8::is_ascii_uppercase))
}

/// A level named in the text: `ERROR`, `[warn]`, `error:`.
pub fn level_in(text: &[u8]) -> Level {
    let text = &text[..text.len().min(100)];
    let mut at = 0;
    while at < text.len() {
        let from = at;
        while at < text.len() && text[at].is_ascii_alphabetic() {
            at += 1;
        }
        let word = &text[from..at];
        if word.len() >= 3 {
            let before = from.checked_sub(1).map(|i| text[i]);
            let after = text.get(at).copied();
            let marked = matches!(
                (before, after),
                (Some(b'['), Some(b']')) | (Some(b'<'), Some(b'>'))
            ) || after == Some(b':') && before != Some(b'/');
            let whole = !matches!(before, Some(b'-' | b'_' | b'.' | b'/' | b'='))
                && !matches!(after, Some(b'-' | b'_' | b'.' | b'/' | b'='));
            if (marked || (whole && word.len() > 3 && word.iter().all(u8::is_ascii_uppercase)))
                && let Some(level) = meaning::level(word)
            {
                return level;
            }
        }
        at += 1;
    }
    Level::None
}

fn identifier(word: &[u8]) -> bool {
    !word.is_empty()
        && word.len() <= 100
        && word[0] != b'/'
        && word.iter().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    b'.' | b'_'
                        | b'-'
                        | b'/'
                        | b':'
                        | b'$'
                        | b'@'
                        | b'#'
                        | b'['
                        | b']'
                        | b'<'
                        | b'>'
                        | b'\\'
                )
        })
}

fn numeric(word: &[u8]) -> bool {
    !word.is_empty()
        && word
            .iter()
            .all(|c| c.is_ascii_digit() || matches!(c, b'#' | b':' | b'.' | b'*'))
}

/// `1#1:` of nginx, process and thread.
fn connection(word: &[u8]) -> bool {
    word.ends_with(b":") && word.contains(&b'#') && numeric(word)
}

/// The code of a message: `MY-010116`.
fn is_code(word: &[u8]) -> bool {
    let dash = memchr::memchr(b'-', word).unwrap_or(0);
    dash > 1
        && dash + 1 < word.len()
        && word[..dash].iter().all(u8::is_ascii_uppercase)
        && word[dash + 1..].iter().all(u8::is_ascii_digit)
}

/// Between the time and the message stand the level, the thread, the process number and the module name in any order.
/// Returns where the message begins. `named`: the module is known already.
fn header<'a>(text: &'a [u8], mut named: bool, record: &mut Record<'a>) -> usize {
    let mut at = 0;
    let mut dashed = false;
    for _ in 0..10 {
        // `--initialize` is already a word of the message
        let option = |i: usize| {
            text[i..].starts_with(b"--") && text.get(i + 2).is_some_and(u8::is_ascii_alphabetic)
        };
        at += text[at..]
            .iter()
            .enumerate()
            .take_while(|(i, c)| {
                matches!(
                    c,
                    b' ' | b'-' | b'|' | b':' | b'>' | b'\t' | b',' | b']' | b')'
                ) && !option(at + i)
            })
            .count();
        let rest = &text[at..];
        let Some(&first) = rest.first() else {
            return at;
        };
        let close = match first {
            b'[' => b']',
            b'(' => b')',
            b'<' => b'>',
            b'{' => b'}',
            _ => 0,
        };
        if close != 0 {
            let Some(end) = memchr::memchr(close, &rest[..rest.len().min(160)]) else {
                return at;
            };
            let inside = rest[1..end].trim_ascii();
            if let Some(client) = inside.strip_prefix(b"client ") {
                record.client = meaning::client(Cow::Borrowed(client));
            } else if let Some(level) = (record.level == Level::None)
                .then(|| meaning::level(inside))
                .flatten()
                .filter(|_| !numeric(inside))
            {
                record.level = level;
            } else if let Some(colon) = memchr::memrchr(b':', inside).filter(|c| {
                record.level == Level::None
                    && meaning::level(&inside[c + 1..]).is_some()
                    && !numeric(&inside[c + 1..])
            }) {
                // Apache: `[core:notice]`
                record.level = meaning::level(&inside[colon + 1..]).unwrap_or(Level::None);
                record.source = Cow::Borrowed(&inside[..colon]);
            } else if first == b'[' && is_code(inside) {
                // MySQL: `[MY-010116]`, the name of the subsystem stands further on
            } else if first == b'{' && !inside.is_empty() && !identifier(inside) {
                return at;
            } else if record.source.is_empty()
                && identifier(inside)
                && !numeric(inside)
                && !inside.starts_with(b"pid")
                && first != b'{'
            {
                record.source = Cow::Borrowed(inside);
            } else if inside.len() > 60 && first == b'[' {
                return at;
            }
            at += end + 1;
            continue;
        }
        let len = rest
            .iter()
            .take_while(|c| !matches!(c, b' ' | b'\t'))
            .count();
        let word = &rest[..len];
        let bare = word.strip_suffix(b":").unwrap_or(word);
        let next = rest[len..].trim_ascii_start();
        if record.level == Level::None
            && !numeric(bare)
            && let Some(level) =
                meaning::level(bare).filter(|_| bare.len() > 2 || word.len() == bare.len())
        {
            // `Error: something` after the module name is already text
            if bare.len() > 1 || bare[0].is_ascii_uppercase() {
                record.level = level;
                at += len;
                continue;
            }
        }
        // Laravel, Symfony: `local.ERROR:`
        if record.level == Level::None
            && word.len() > bare.len()
            && let Some(dot) = memchr::memrchr(b'.', bare)
                .filter(|dot| *dot > 0 && bare[dot + 1..].iter().all(u8::is_ascii_uppercase))
            && let Some(level) = meaning::level(&bare[dot + 1..])
        {
            record.level = level;
            record.source = Cow::Borrowed(&bare[..dot]);
            return at + len;
        }
        // tracing: `checkout{user="alice"}: `
        if let Some(brace) =
            memchr::memchr(b'{', word).filter(|b| *b > 0 && identifier(&word[..*b]))
            && let Some(end) = memmem::find(&rest[..rest.len().min(300)], b"}: ")
            && end > brace
        {
            at += end + 2;
            continue;
        }
        // Python: `INFO:shop.orders:order 1 created`
        if record.level == Level::None
            && let Some(colon) =
                memchr::memchr(b':', word).filter(|c| *c > 2 && *c + 1 < word.len())
            && word[..colon].iter().all(u8::is_ascii_uppercase)
            && let Some(level) = meaning::level(&word[..colon])
        {
            record.level = level;
            at += colon + 1;
            if let Some(end) = memchr::memchr(b':', &word[colon + 1..])
                .filter(|end| identifier(&word[colon + 1..colon + 1 + end]))
            {
                record.source = Cow::Borrowed(&word[colon + 1..colon + 1 + end]);
                at += end + 1;
            }
            return at;
        }
        // Redis: `* `, `# `, `- `
        if word == b"*" || word == b"#" || word == b"." {
            if record.level == Level::None {
                record.level = match first {
                    b'#' => Level::Warn,
                    b'*' => Level::Notice,
                    _ => Level::Debug,
                };
            }
            at += len;
            continue;
        }
        // nginx: after `1#1:` always comes the message
        if record.level != Level::None && connection(word) {
            return at + len;
        }
        if let Some(len) =
            explained(rest).filter(|_| record.level != Level::None && record.source.is_empty())
        {
            record.source = Cow::Borrowed(&rest[..len]);
            return at + len + 1;
        }
        if numeric(bare)
            && (word.len() > bare.len()
                || word.contains(&b'#')
                || matches!(next.first(), Some(b'[' | b'-' | b'<')))
        {
            // CoreDNS: `127.0.0.1:40812 - 64148 "A IN ...`
            let (from, to) = meaning::client_range(bare);
            if record.client.is_empty() && meaning::is_ip(bare) {
                record.client = Cow::Borrowed(&bare[from..to]);
            }
            at += len;
            continue;
        }
        if named || dashed {
            return at;
        }
        // `name: text`, `file.go:12] text`, `name - text`, `name > text`, `user@base LOG:`
        let next_word = &next[..next.iter().take_while(|c| **c != b' ').count()];
        let next_level = record.level == Level::None
            && next_word.len() > 2
            && meaning::level(next_word.strip_suffix(b":").unwrap_or(next_word)).is_some()
            && !numeric(next_word);
        let separated = next.starts_with(b"- ")
            || next.starts_with(b"-- ")
            || next.starts_with(b"> ")
            || next.starts_with(b"\xe2\x80\x94 ")
            || next.starts_with(b": ")
            || rest[len..].starts_with(b"\t");
        let titled = word.len() > bare.len() || word.ends_with(b"]");
        if identifier(bare)
            && meaning::level(bare).is_none()
            && !bare[0].is_ascii_digit()
            && (titled || separated || next_level)
            && !word.contains(&b'=')
        {
            // `postgres@shop LOG:  duration: 1.379 ms`: the source is known, this is already the message
            if titled && record.source.contains(&b'@') {
                return at;
            }
            // a word with a colon and no level beside it may be the beginning of the message: there it stays a clear
            // source too
            if record.source.is_empty() || !titled {
                record.source = Cow::Borrowed(
                    bare.strip_suffix(b"]")
                        .filter(|b| !b.contains(&b'['))
                        .unwrap_or(bare),
                );
            }
            at += len;
            named = titled;
            dashed = !titled && !next_level;
            continue;
        }
        return at;
    }
    at
}

/// A name with an explanation in brackets: `Access(user directories): `, `default.t (d214) (SelectExecutor): `.
/// Returns its length.
fn explained(rest: &[u8]) -> Option<usize> {
    let mut at = rest
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'/'))
        .count();
    let mut groups = 0;
    while at > 0 && groups < 4 {
        let open = at + (rest.get(at) == Some(&b' ')) as usize;
        if rest.get(open) != Some(&b'(') {
            break;
        }
        at = open + memchr::memchr(b')', &rest[open..rest.len().min(open + 100)])? + 1;
        groups += 1;
    }
    (groups > 0 && rest[at..].starts_with(b": ")).then_some(at)
}

/// Kafka writes the class at the end: `Starting controller (kafka.server.ControllerServer)`. Returns where the
/// message ends, and the class.
fn trailing_class(message: &[u8]) -> Option<(usize, &[u8])> {
    let inside = message.strip_suffix(b")")?;
    let open = memmem::rfind(inside, b" (")?;
    let class = &inside[open + 2..];
    let good = class.contains(&b'.')
        && class[0].is_ascii_lowercase()
        && class
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'$'))
        && !class.ends_with(b".");
    good.then_some((open, class))
}

impl Guess {
    pub fn new(
        anchor: Anchor,
        layout: Option<Layout>,
        dictionary: Arc<Dictionary>,
        inside: Arc<Vec<Template>>,
    ) -> Self {
        Guess {
            anchor,
            layout,
            json: Json::any(None, dictionary.clone()),
            dictionary,
            inside,
        }
    }

    pub fn anchor(&self) -> Anchor {
        self.anchor
    }

    pub fn parse<'a>(
        &self,
        line: &'a [u8],
        keys: &mut Keys,
        clock: &mut Clock,
    ) -> Option<Record<'a>> {
        let mut record = Record::default();
        let mut text = line;
        // a name before the time (`[Nest]`) is worse than a name after it
        let mut early = Cow::Borrowed(&line[..0]);
        if self.anchor == Anchor::Level && !starts_with_level(line) {
            return None;
        }
        if let Some((at, len, time)) = locate(line, clock) {
            record.time = time;
            // the level and the source may stand before the time too; for klog the level is the first letter itself
            header(&line[..at], false, &mut record);
            early = std::mem::take(&mut record.source);
            let klog = at == 1 && line[0].is_ascii_uppercase();
            text = &line[at + len..];
            if klog {
                // the number of the thread
                text = text.trim_ascii_start();
                text = &text[text.iter().take_while(|c| c.is_ascii_digit()).count()..];
            }
        } else if self.anchor == Anchor::Time {
            return None;
        }
        if columns::is_possible(line, self.layout.as_ref()) {
            let mut probe = Record::default();
            header(text, false, &mut probe);
            let leveled = record.level != Level::None || probe.level != Level::None;
            if let Some(found) =
                columns::parse(line, self.layout.as_ref(), &self.dictionary, leveled)
            {
                return Some(Record {
                    time: record.time,
                    level: record.level,
                    ..found
                });
            }
        }
        let named = self.anchor != Anchor::Any || record.time != NO_TIME;
        let at = if named {
            header(text, false, &mut record)
        } else {
            0
        };
        self.message(text, at, early, &mut record, keys, clock);
        Some(record)
    }

    /// A line of a ready format: what it does not name is found in the message.
    pub fn complete<'a>(
        &self,
        line: &'a [u8],
        record: &mut Record<'a>,
        keys: &mut Keys,
        clock: &mut Clock,
    ) {
        if let Cow::Borrowed(text) = record.message {
            let before = line[..line.len() - text.len().min(line.len())].trim_ascii_end();
            let own = before.rsplit(|c| *c == b' ').next().is_some_and(connection);
            // after `1#1:` of nginx come the words of the message; a module that is named already is not looked for again
            let named = record.level != Level::None && !record.source.is_empty();
            let at = if own { 0 } else { header(text, named, record) };
            self.message(text, at, Cow::Borrowed(b""), record, keys, clock);
        }
    }

    /// The message, that begins at `at`, and the fields inside it.
    fn message<'a>(
        &self,
        text: &'a [u8],
        at: usize,
        early: Cow<'a, [u8]>,
        record: &mut Record<'a>,
        keys: &mut Keys,
        clock: &mut Clock,
    ) {
        if record.level == Level::None {
            record.level = level_in(&text[at..]);
        }
        if record.source.is_empty() {
            record.source = early;
        }
        let mut message = text[at..].trim_ascii();
        if let Some((end, class)) = trailing_class(message) {
            record.source = Cow::Borrowed(class);
            message = &message[..end];
        }
        record.message = Cow::Borrowed(if message.is_empty() {
            text.trim_ascii()
        } else {
            message
        });
        self.tail(message, record, keys, clock);
        let found = measures(&self.inside, message, clock);
        if record.client.is_empty() {
            record.client = found.client;
        }
        if found.status != 0 {
            record.status = found.status;
        }
        if found.duration != NO_DURATION {
            record.duration = found.duration;
        }
    }

    /// JSON or `key=value` pairs in the tail of a message (Caddy console, winston, Laravel, firewalls).
    fn tail<'a>(
        &self,
        message: &'a [u8],
        record: &mut Record<'a>,
        keys: &mut Keys,
        clock: &mut Clock,
    ) {
        let extra = if message.ends_with(b"}")
            && let Some(at) = memmem::find(message, b"{\"")
        {
            self.json
                .parse(&message[at..], keys, clock)
                .map(|r| (r, Some(at)))
        } else if memchr::memchr(b'=', message).is_some() {
            pairs::find(message, &self.dictionary, clock, 3).map(|found| (found.record, None))
        } else {
            None
        };
        let Some((extra, cut)) = extra else { return };
        if extra.is_request() {
            let (time, level, source) = (
                record.time,
                record.level,
                std::mem::take(&mut record.source),
            );
            *record = extra;
            record.time = if time == NO_TIME { record.time } else { time };
            record.level = level;
            record.source = source;
            return;
        }
        if record.duration == NO_DURATION {
            record.duration = extra.duration;
        }
        if record.client.is_empty() {
            record.client = extra.client;
        }
        if record.level == Level::None {
            record.level = extra.level;
        }
        // equal messages with different data must get into one group
        if let Some(at) = cut.filter(|at| *at > 0) {
            record.message = Cow::Borrowed(message[..at].trim_ascii_end());
        }
    }

    /// Fields that have no place in a record, each under its own name.
    pub fn fields(&self, record: &Record, clock: &mut Clock, each: &mut Each) {
        let line = record.inner;
        if record.request {
            let time = locate(line, clock).map_or(0..0, |(at, len, _)| at..at + len);
            return columns::fields(line, self.layout.as_ref(), &self.dictionary, time, each);
        }
        inner_fields(line, each);
    }
}

/// The client, the status and the duration a message names in words.
pub fn measures<'a>(inside: &[Template], message: &'a [u8], clock: &mut Clock) -> Record<'a> {
    let mut all = Record::default();
    for known in inside.iter().filter(|known| known.measures) {
        let mut found = Record::default();
        if let Some(at) = known.lead.find(message)
            && known.fill(&message[at..], clock, &mut found).is_some()
        {
            if all.client.is_empty() && meaning::is_ip(&found.client) {
                all.client = found.client;
            }
            if found.status != 0 {
                all.status = found.status;
            }
            if found.duration != NO_DURATION {
                all.duration = found.duration;
            }
        }
    }
    all
}

/// The other values in the words of a message, each under its own name. Of the texts that begin the same way the
/// first fitting one is taken.
pub fn named(
    inside: &[Template],
    message: &[u8],
    wanted: &dyn Fn(&str) -> bool,
    clock: &mut Clock,
    each: &mut Each,
) {
    let mut taken: &[u8] = b"";
    for known in inside {
        let lead = known.lead.needle();
        if lead == taken {
            continue;
        }
        if let Some(at) = known.lead.find(message)
            && let Some((_, wide)) = known.fill(&message[at..], clock, &mut Record::default())
        {
            taken = lead;
            known.fields(&message[at..], wide, wanted, clock, &mut |name, value| {
                if known.has(name) {
                    each(name, value);
                }
            });
        }
    }
}

/// JSON or `key=value` pairs from any place of the line.
pub fn inner_fields(line: &[u8], each: &mut Each) {
    match memmem::find(line, b"{\"").filter(|_| line.trim_ascii_end().ends_with(b"}")) {
        Some(at) => {
            json::fields(&line[at..], each);
        }
        None => pairs::fields(line, each),
    }
}

#[cfg(test)]
mod tests {
    use super::super::meaning::NO_SIZE;
    use super::super::time::Zone;
    use super::*;
    use crate::config::Config;

    fn read(line: &str) -> Record<'_> {
        let mut clock = Clock::new(Zone::new(jiff::tz::TimeZone::UTC), 1_798_693_600_000);
        let anchor = if starts_with_level(line.as_bytes()) {
            Anchor::Level
        } else {
            Anchor::Time
        };
        Config::built_in()
            .guess(anchor, None)
            .parse(line.as_bytes(), &mut Keys::default(), &mut clock)
            .unwrap_or_else(|| panic!("{line}"))
    }

    /// A line with a level is a record of an application, even if it has a method and an address: no status is made
    /// up for it.
    #[test]
    fn a_level_makes_it_a_message() {
        for line in [
            "2026-12-31 10:00:00 ERROR app: GET /v1/3 failed at line 221",
            "2026-12-31 10:00:00 WARN pay: POST http://api/pay attempt 3 of 500",
            "2026-12-31 10:00:00 ERROR app: \"GET /v1/3 HTTP/1.1\" from 10.0.0.1 took 500 ms",
            "[2026-12-31 05:15:13] app.ERROR: No route found for \"GET http://shop.example/missing\" at RouterListener.php line 221",
        ] {
            let record = read(line);
            assert!(
                !record.is_request() && record.status == 0 && record.level >= Level::Warn,
                "{line}"
            );
        }
    }

    /// Time, level, source and message in logs of a dozen different programs.
    #[test]
    fn application_logs() {
        for (line, level, source, message) in [
            (
                "2026-12-31 05:15:13,238 - shop.orders - INFO - order 1 created",
                Level::Info,
                "shop.orders",
                "order 1 created",
            ),
            (
                "2026/12/31 05:06:39 [notice] 1#1: using the \"epoll\" event method",
                Level::Notice,
                "",
                "using the \"epoll\" event method",
            ),
            (
                "[Thu Dec 31 05:07:14.963289 2026] [core:notice] [pid 1:tid 1] AH00094: Command line",
                Level::Notice,
                "core",
                "Command line",
            ),
            (
                "2026-12-31 05:06:32.123 UTC [12] shop@shop ERROR:  division by zero",
                Level::Error,
                "shop@shop",
                "division by zero",
            ),
            (
                "7:M 31 Dec 2026 05:06:32.002 # Warning: no config",
                Level::Warn,
                "",
                "Warning: no config",
            ),
            (
                "[2026-12-31 05:12:17.868][1][info][main] [source/server.cc:467] initializing epoch 0",
                Level::Info,
                "main",
                "initializing epoch 0",
            ),
            (
                "I1231 05:15:13.238000       7 main.go:12] order 1 created",
                Level::Info,
                "main.go:12",
                "order 1 created",
            ),
            (
                "2026-12-31T05:15:13.238Z  WARN 7 --- [shop] [main] c.e.Shop  : stock is low",
                Level::Warn,
                "c.e.Shop",
                "stock is low",
            ),
            (
                "[31-Dec-2026 05:06:40] WARNING: [pool www] child 9 said",
                Level::Warn,
                "",
                "child 9 said",
            ),
            (
                "INFO:shop:order 1 created",
                Level::Info,
                "shop",
                "order 1 created",
            ),
            (
                "[2026-12-31 05:15:13] local.ERROR: payment failed",
                Level::Error,
                "local",
                "payment failed",
            ),
            (
                "2026-12-31T05:06:32.123Z 0 [System] [MY-010116] [Server] mysqld starting",
                Level::Info,
                "Server",
                "mysqld starting",
            ),
            (
                "2026-12-31T05:06:32.123Z 0 [Warning] [MY-010453] [Server] --initialize is on",
                Level::Warn,
                "Server",
                "--initialize is on",
            ),
            (
                "2026/12/31 05:06:39 [notice] 1#1: OS: Linux 6.10",
                Level::Notice,
                "",
                "OS: Linux 6.10",
            ),
            (
                "[2026-12-31 05:12:17,868] INFO Starting controller (kafka.server.ControllerServer)",
                Level::Info,
                "kafka.server.ControllerServer",
                "Starting controller",
            ),
            (
                "2026.12.31 05:06:32.123 [ 1 ] {} <Debug> Access(user directories): Added users",
                Level::Debug,
                "Access(user directories)",
                "Added users",
            ),
            (
                "2026-12-31 05:15:13 [warn]: stock is low: 5 left",
                Level::Warn,
                "",
                "stock is low: 5 left",
            ),
        ] {
            let record = read(line);
            let got = (
                record.level,
                String::from_utf8_lossy(&record.source),
                String::from_utf8_lossy(&record.message),
            );
            assert_eq!(
                (got.0, &*got.1, &*got.2),
                (level, source, message),
                "{line}"
            );
            assert!(!record.is_request());
        }
    }

    #[test]
    fn unknown_access_logs() {
        for (line, client, status, size, micros) in [
            (
                "[GIN] 2026/12/31 - 05:06:40 | 404 |     125.5\u{b5}s |       10.77.1.4 | GET      \"/item/7\"",
                "10.77.1.4",
                404,
                NO_SIZE,
                126,
            ),
            (
                "2026/12/31 05:06:40 \"GET http://shop.example/item/7 HTTP/1.1\" from 10.77.1.4:5000 - 404 12B in 1.5ms",
                "10.77.1.4",
                404,
                12,
                1500,
            ),
            (
                "INFO:     10.77.1.4:5000 - \"GET /item/7 HTTP/1.1\" 404 Not Found",
                "10.77.1.4",
                404,
                NO_SIZE,
                NO_DURATION,
            ),
            (
                "2026-12-31 05:06:40.123 +00:00 [INF] HTTP GET /item/7 responded 404 in 1.5000 ms",
                "",
                404,
                NO_SIZE,
                1500,
            ),
            (
                "[2026-12-31T05:06:40Z INFO  actix_web] 10.77.1.4 \"GET /item/7 HTTP/1.1\" 404 12 \"-\" \"agent/1\" 0.001500",
                "10.77.1.4",
                404,
                12,
                1500,
            ),
        ] {
            let record = read(line);
            assert!(record.is_request(), "{line}");
            assert_eq!(
                (
                    String::from_utf8_lossy(&record.client).as_ref(),
                    record.status,
                    record.size,
                    record.duration
                ),
                (client, status, size, micros),
                "{line}"
            );
            assert!(record.target.ends_with(b"/item/7"), "{line}");
        }
    }
}
