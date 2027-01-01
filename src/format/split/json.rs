//! JSON in one pass, without building a tree.

use crate::format::meaning::{Alias, Builder, Dictionary, Record, Role, Unit, normalize};
use crate::format::{Each, time::Clock, unescape};
use anyhow::{Result, ensure};
use indexmap::IndexMap;
use memchr::memmem::Finder;
use std::borrow::Cow;
use std::sync::Arc;

pub struct Json {
    /// The first of `fields`: most lines of other programs are rejected by it at once.
    first: Option<Finder<'static>>,
    /// A bit for each of `fields`: a line of this program has them all. Zero: any JSON fits.
    all: u64,
    /// The user's own names of fields: the path in JSON and the name.
    names: Arc<[(String, String)]>,
    unit: Option<Unit>,
    dictionary: Arc<Dictionary>,
}

/// The name of a field together with the names of the objects it stands in; everything as it is written in the line.
struct Path<'a, 'p> {
    name: &'a [u8],
    outer: Option<&'p Path<'a, 'p>>,
    depth: u8,
}

enum Value<'a> {
    /// Without quotes, still escaped.
    Text(&'a [u8]),
    /// A number, true, null, a list or an object as a whole.
    Raw(&'a [u8]),
}

pub struct Cursor<'a> {
    pub line: &'a [u8],
    pub at: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(line: &'a [u8]) -> Self {
        Cursor { line, at: 0 }
    }

    pub fn peek(&mut self) -> Option<u8> {
        while let Some(&c) = self.line.get(self.at) {
            if !matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                return Some(c);
            }
            self.at += 1;
        }
        None
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        (self.peek()? == c).then(|| self.at += 1)
    }

    /// A string without quotes, still escaped.
    fn string(&mut self) -> Option<&'a [u8]> {
        self.eat(b'"')?;
        let from = self.at;
        loop {
            self.at += memchr::memchr2(b'"', b'\\', self.line.get(self.at..)?)?;
            if self.line[self.at] == b'"' {
                self.at += 1;
                return Some(&self.line[from..self.at - 1]);
            }
            self.at += 2;
        }
    }

    /// Skips a value of any depth without recursion.
    fn skip(&mut self) -> Option<()> {
        let mut open = 0usize;
        loop {
            match self.peek()? {
                b'"' => {
                    self.string()?;
                }
                b'{' | b'[' => {
                    open += 1;
                    self.at += 1;
                    continue;
                }
                b'}' | b']' => {
                    open = open.checked_sub(1)?;
                    self.at += 1;
                }
                b',' | b':' if open > 0 => {
                    self.at += 1;
                    continue;
                }
                _ => {
                    let len = self.line[self.at..]
                        .iter()
                        .take_while(|c| {
                            !matches!(c, b',' | b'}' | b']' | b' ' | b'"' | b'{' | b'[' | b':')
                        })
                        .count();
                    if len == 0 {
                        return None;
                    }
                    self.at += len;
                }
            }
            if open == 0 {
                return Some(());
            }
        }
    }
}

/// Divides an object into fields. `enter`: whether to go into this nested object or give it out in one piece. `None`:
/// the JSON is broken off or spoilt, the fields up to that place have been given out.
fn split<'a>(
    line: &'a [u8],
    mut enter: impl FnMut(&Path<'a, '_>) -> bool,
    mut each: impl FnMut(&Path<'a, '_>, Value<'a>),
) -> Option<()> {
    object(&mut Cursor::new(line), None, &mut enter, &mut each)
}

fn object<'a>(
    cursor: &mut Cursor<'a>,
    outer: Option<&Path<'a, '_>>,
    enter: &mut impl FnMut(&Path<'a, '_>) -> bool,
    each: &mut impl FnMut(&Path<'a, '_>, Value<'a>),
) -> Option<()> {
    cursor.eat(b'{')?;
    if cursor.peek()? == b'}' {
        cursor.at += 1;
        return Some(());
    }
    loop {
        let path = Path {
            name: cursor.string()?,
            outer,
            depth: outer.map_or(0, |o| o.depth + 1),
        };
        cursor.eat(b':')?;
        match cursor.peek()? {
            b'"' => each(&path, Value::Text(cursor.string()?)),
            b'{' if enter(&path) => object(cursor, Some(&path), enter, each)?,
            _ => {
                let from = cursor.at;
                cursor.skip()?;
                each(&path, Value::Raw(&cursor.line[from..cursor.at]));
            }
        }
        match cursor.peek()? {
            b',' => cursor.at += 1,
            b'}' => {
                cursor.at += 1;
                return Some(());
            }
            _ => return None,
        }
    }
}

/// The first string of a list `["value", ...]` and whether it is the only one: this is how Caddy writes headers.
fn first(list: &[u8]) -> Option<(&[u8], bool)> {
    let mut cursor = Cursor::new(list.strip_prefix(b"[")?);
    let text = cursor.string()?;
    Some((text, cursor.peek() == Some(b']')))
}

/// Fields useful for a record are never deeper.
const DEPTH: u8 = 3;

/// The meaning of the fields met before. A program writes them in almost one order, so the next one is usually the
/// next here too.
#[derive(Default)]
pub struct Keys {
    known: Vec<(Tag, Vec<u8>, Option<Alias>)>,
    next: usize,
    /// Whose meanings these are: formats have different dictionaries.
    of: Option<Arc<Dictionary>>,
}

/// Depth, length, first and last letters of a name: this alone almost always tells different names apart.
type Tag = [u8; 4];

impl Keys {
    fn start(&mut self, dictionary: &Arc<Dictionary>) {
        self.next = 0;
        if !self
            .of
            .as_ref()
            .is_some_and(|of| Arc::ptr_eq(of, dictionary))
        {
            self.known.clear();
            self.of = Some(dictionary.clone());
        }
    }

    #[inline]
    fn alias(&mut self, path: &Path, dictionary: &Dictionary) -> Option<Alias> {
        let tag = [
            path.depth,
            path.name.len() as u8,
            *path.name.first().unwrap_or(&0),
            *path.name.last().unwrap_or(&0),
        ];
        let is = |known: &(Tag, Vec<u8>, Option<Alias>)| known.0 == tag && path.is(&known.1);
        let found = Some(self.next)
            .filter(|at| self.known.get(*at).is_some_and(is))
            .or_else(|| self.known.iter().position(is));
        // in lines with a great number of different fields there is no point in remembering all
        let at = match found {
            Some(at) => at,
            None if self.known.len() < 256 => {
                self.known
                    .push((tag, path.joined(), path.alias(dictionary)));
                self.known.len() - 1
            }
            None => return path.alias(dictionary),
        };
        self.next = at + 1;
        self.known[at].2
    }
}

impl Path<'_, '_> {
    fn outer(&self) -> impl Iterator<Item = &[u8]> {
        std::iter::successors(Some(self), |path| path.outer).map(|path| path.name)
    }

    /// Names from the inner to the outer one through a quote: inside a name it is always escaped.
    fn joined(&self) -> Vec<u8> {
        self.outer().collect::<Vec<_>>().join(&b'"')
    }

    fn is(&self, joined: &[u8]) -> bool {
        let mut rest = Some(joined);
        for name in self.outer() {
            let Some(after) = rest.and_then(|r| r.strip_prefix(name)) else {
                return false;
            };
            rest = after.strip_prefix(b"\"");
            if rest.is_none() && !after.is_empty() {
                return false;
            }
        }
        rest.is_none()
    }

    fn alias(&self, dictionary: &Dictionary) -> Option<Alias> {
        let mut buffer = [0; 64];
        let name = normalize(self.name, &mut buffer);
        let Some(outer) = self.outer else {
            return dictionary.get(name);
        };
        let mut names: Vec<_> = std::iter::successors(Some(outer), |path| path.outer)
            .map(|path| normalize(path.name, &mut [0; 64]).to_vec())
            .collect();
        names.reverse();
        let outer = names.concat();
        let full = dictionary.get(&[&outer, name].concat());
        // in the headers of a request the other words mean something else
        let headers = outer.ends_with(b"headers");
        let short = dictionary.get(name).filter(|a| {
            // `status` of the format is not `upstream.status`
            a.own.is_none()
                && !a.top
                && name != b"name"
                && (!headers
                    || matches!(
                        a.role,
                        Role::Agent | Role::Referer | Role::Host | Role::Size
                    ))
        });
        // `req.headers.content-length` is the size of the request, not of the response
        let sent = outer.starts_with(b"req") || outer.ends_with(b"request");
        let alias = full
            .or(short)
            .filter(|a| !(sent && a.role == Role::Size && a.rank > 0 && a.own.is_none()))?;
        Some(alias)
    }
}

impl Json {
    /// Any JSON.
    pub fn any(unit: Option<Unit>, dictionary: Arc<Dictionary>) -> Self {
        Json {
            first: None,
            all: 0,
            names: Arc::new([]),
            unit,
            dictionary,
        }
    }

    /// JSON of one program; `fields`: what is taken from where, `client = "ClientHost"`.
    pub fn new(
        fields: &IndexMap<String, String>,
        variables: &Dictionary,
        unit: Option<Unit>,
        dictionary: &Dictionary,
    ) -> Result<Self> {
        ensure!(fields.len() < 64, "there may be at most 63 fields");
        let dictionary = dictionary.with(fields, variables, unit);
        let own = |(name, path): &(&String, &String)| {
            variables.find(name.as_bytes()).is_none() && name != path
        };
        Ok(Json {
            // `log.level` is a name with a dot or a field inside `log`: both end the same way
            first: fields.values().next().map(|path| {
                let last = path.rsplit('.').next().unwrap_or_default();
                Finder::new(&format!("{last}\"")).into_owned()
            }),
            all: (1 << fields.len()) - 1,
            names: fields
                .iter()
                .filter(own)
                .map(|(name, path)| (path.clone(), name.clone()))
                .collect(),
            unit,
            dictionary: Arc::new(dictionary),
        })
    }

    /// The same for lines of the program that lack some of the fields.
    pub fn general(&self) -> Json {
        Json {
            first: None,
            all: 0,
            names: self.names.clone(),
            unit: self.unit,
            dictionary: self.dictionary.clone(),
        }
    }

    /// Whether the format itself names this field.
    pub fn has(&self, name: &str) -> bool {
        self.names
            .iter()
            .any(|(path, own)| path.eq_ignore_ascii_case(name) || own.eq_ignore_ascii_case(name))
    }

    /// How many fields a line must have.
    pub fn required(&self) -> u32 {
        self.all.count_ones()
    }

    pub fn is_general(&self) -> bool {
        self.all == 0
    }

    pub fn fields(&self, line: &[u8], each: &mut Each) {
        fields(line, &mut |path, value| {
            let own = self.names.iter().find(|(known, _)| known == path);
            each(own.map_or(path, |(_, name)| name), value)
        });
    }

    pub fn parse<'a>(
        &self,
        line: &'a [u8],
        keys: &mut Keys,
        clock: &mut Clock,
    ) -> Option<Record<'a>> {
        if line.first() != Some(&b'{')
            || self.first.as_ref().is_some_and(|f| f.find(line).is_none())
        {
            return None;
        }
        let mut builder = Builder::new(self.unit);
        keys.start(&self.dictionary);
        let mut seen = 0u64;
        // the headers of the response (resp_headers) only confuse: they have a Date and a Server of their own
        let enter = |path: &Path| {
            path.depth < DEPTH && {
                let start = path.name.get(..4).unwrap_or_default();
                !start.eq_ignore_ascii_case(b"resp") || path.name.eq_ignore_ascii_case(b"response")
            }
        };
        split(line, enter, |path, value| {
            let Some(alias) = keys.alias(path, &self.dictionary) else {
                return;
            };
            if let Some(number) = alias.own {
                seen |= 1 << number;
            }
            if alias.role == Role::Own {
                return;
            }
            let value = match value {
                Value::Text(text) => unescape(text),
                Value::Raw(raw) if raw[0].is_ascii_digit() => Cow::Borrowed(raw),
                Value::Raw(raw) => match first(raw) {
                    Some((text, _)) => unescape(text),
                    None => return,
                },
            };
            builder.offer(alias, path.depth, value, clock);
        })?;
        (seen & self.all == self.all).then(|| builder.finish(line))
    }
}

/// Deeper fields are shown as one piece of JSON: recursion must end somewhere.
const DEEPEST: u8 = 64;

/// All fields in order: `request.method` -> `GET`. A cut JSON shows the fields before the cut; returns whether it was
/// read to the end.
pub fn fields(line: &[u8], each: &mut Each) -> bool {
    split(
        line,
        |path| path.depth < DEEPEST,
        |path, value| {
            let mut names: Vec<_> = path
                .outer()
                .map(|name| String::from_utf8_lossy(&unescape(name)).into_owned())
                .collect();
            names.reverse();
            each(
                &names.join("."),
                &match value {
                    Value::Text(text) => unescape(text),
                    Value::Raw(raw) => first(raw)
                        .filter(|(_, only)| *only)
                        .map_or(Cow::Borrowed(raw), |(text, _)| unescape(text)),
                },
            );
        },
    )
    .is_some()
}

/// With indents, one line for a value. `None`: this is not a whole JSON.
pub fn pretty(text: &[u8]) -> Option<String> {
    let mut cursor = Cursor::new(text);
    if !matches!(cursor.peek()?, b'{' | b'[') || cursor.skip().is_none() || cursor.peek().is_some()
    {
        return None;
    }
    let mut cursor = Cursor::new(text);
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    // a very deep nesting must not eat the memory with indents
    let line = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        out.resize(out.len() + depth.min(20) * 2, b' ');
    };
    while let Some(c) = cursor.peek() {
        let from = cursor.at;
        match c {
            b'"' => {
                let value = unescape(cursor.string()?);
                // a value with quotes inside stays escaped, the others are read as text
                if value
                    .iter()
                    .any(|c| matches!(c, b'"' | b'\\') || c.is_ascii_control())
                {
                    out.extend_from_slice(&text[from..cursor.at]);
                } else {
                    out.push(b'"');
                    out.extend_from_slice(&value);
                    out.push(b'"');
                }
                continue;
            }
            b'{' | b'[' => {
                cursor.at += 1;
                out.push(c);
                depth += 1;
                if !matches!(cursor.peek(), Some(b'}' | b']')) {
                    line(&mut out, depth);
                }
                continue;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if !matches!(out.last(), Some(b'{' | b'[')) {
                    line(&mut out, depth);
                }
                out.push(c);
            }
            b',' => {
                out.push(c);
                line(&mut out, depth);
            }
            b':' => out.extend_from_slice(b": "),
            c => out.push(c),
        }
        cursor.at += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::format::time::Zone;

    /// Our pass and serde_json see the same strings: keys, escaping, nesting.
    #[test]
    fn agrees_with_serde_json() {
        // a small generator of random numbers: the same at every run
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        fn value(next: &mut impl FnMut(u64) -> u64, depth: u32) -> serde_json::Value {
            use serde_json::Value;
            match next(if depth > 2 { 5 } else { 7 }) {
                0 => Value::Null,
                1 => (next(2) == 0).into(),
                2 => next(1 << 40).into(),
                3 | 4 => {
                    let alphabet = [
                        'a', '"', '\\', '\n', 'я', '😀', '\u{1}', '/', '{', '}', '[', ',', ':', ' ',
                    ];
                    (0..next(12))
                        .map(|_| alphabet[next(alphabet.len() as u64) as usize])
                        .collect::<String>()
                        .into()
                }
                5 => (0..next(4))
                    .map(|_| value(next, depth + 1))
                    .collect::<Vec<_>>()
                    .into(),
                _ => Value::Object(
                    (0..next(5))
                        .map(|i| (format!("k\"{i}"), value(next, depth + 1)))
                        .collect(),
                ),
            }
        }
        fn expected(
            prefix: &str,
            value: &serde_json::Map<String, serde_json::Value>,
            depth: u32,
            out: &mut Vec<(String, String)>,
        ) {
            for (name, value) in value {
                match value {
                    serde_json::Value::Object(map) if depth < DEEPEST as u32 => {
                        expected(&format!("{prefix}{name}."), map, depth + 1, out)
                    }
                    serde_json::Value::String(text) => {
                        out.push((format!("{prefix}{name}"), text.clone()))
                    }
                    // a header in Caddy: a list of one string is shown as a string
                    serde_json::Value::Array(list) if list.len() == 1 && list[0].is_string() => out
                        .push((
                            format!("{prefix}{name}"),
                            list[0].as_str().unwrap().to_string(),
                        )),
                    other => out.push((format!("{prefix}{name}"), other.to_string())),
                }
            }
        }
        for _ in 0..3000 {
            let map: serde_json::Map<_, _> = (0..next(6))
                .map(|i| (format!("ключ{i}"), value(&mut next, 0)))
                .collect();
            let text = serde_json::to_string(&map).unwrap();
            let mut want = Vec::new();
            expected("", &map, 0, &mut want);
            let mut got = Vec::new();
            assert!(
                fields(text.as_bytes(), &mut |k, v| got
                    .push((k.to_string(), String::from_utf8(v.to_vec()).unwrap()))),
                "{text}"
            );
            assert_eq!(got, want, "{text}");
            // a cut JSON is not accepted
            assert!(
                !fields(&text.as_bytes()[..text.len() - 1], &mut |_, _| {}),
                "{text}"
            );
            assert!(
                pretty(&text.as_bytes()[..text.len() - 1]).is_none(),
                "{text}"
            );
            // with indents it is the very same JSON
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&pretty(text.as_bytes()).unwrap())
                    .unwrap(),
                serde_json::Value::Object(map),
                "{text}"
            );
        }
    }

    #[test]
    fn the_owner_example() {
        let line = br#"{"ClientAddr":"203.0.113.7:55036","ClientHost":"203.0.113.7","DownstreamContentSize":19,"DownstreamStatus":404,"Duration":30898,"OriginStatus":0,"RequestHost":"192.0.2.1","RequestMethod":"GET","RequestPath":"/","StartUTC":"2026-12-30T12:48:52.210977528Z","level":"info","msg":"","time":"2026-12-30T12:48:52Z"}"#;
        let mut clock = Clock::new(Zone::new(jiff::tz::TimeZone::UTC), 0);
        let config = Config::built_in();
        let format = config
            .formats
            .iter()
            .find(|f| f.name == "traefik_json")
            .unwrap();
        let record = format
            .parse(line, &mut Keys::default(), &mut clock)
            .unwrap();
        assert!(record.is_request());
        assert_eq!(
            (
                &*record.client,
                &*record.method,
                &*record.target,
                &*record.host
            ),
            (
                &b"203.0.113.7"[..],
                &b"GET"[..],
                &b"/"[..],
                &b"192.0.2.1"[..]
            )
        );
        assert_eq!(
            (record.status, record.size, record.duration, record.time),
            (404, 19, 31, 1_798_634_932_210)
        );
    }
}
