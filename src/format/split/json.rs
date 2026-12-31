//! JSON за один проход без построения дерева.

use crate::format::meaning::{Alias, Builder, Dictionary, Record, Role, Unit, normalize};
use crate::format::{Each, time::Clock, unescape};
use memchr::memmem::Finder;
use std::borrow::Cow;
use std::sync::Arc;

pub struct Json {
    /// Подстроки, по которым узнаётся программа. Пусто: подходит любой JSON.
    marks: Vec<Finder<'static>>,
    unit: Option<Unit>,
    dictionary: Arc<Dictionary>,
}

/// Имя поля вместе с именами объектов, внутри которых оно стоит; всё, как записано в строке.
struct Path<'a, 'p> {
    name: &'a [u8],
    outer: Option<&'p Path<'a, 'p>>,
    depth: u8,
}

enum Value<'a> {
    /// Без кавычек, ещё экранированное.
    Text(&'a [u8]),
    /// Число, true, null, список или объект целиком.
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

    /// Строка без кавычек, ещё экранированная.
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

    /// Пропускает значение любой вложенности без рекурсии.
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

/// Делит объект на поля. `enter`: входить ли в этот вложенный объект, или отдать его одним куском.
/// `None`: JSON оборван или испорчен, поля до этого места уже отданы.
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

/// Первая строка списка `["значение", ...]` и единственная ли она: так Caddy пишет заголовки.
fn first(list: &[u8]) -> Option<(&[u8], bool)> {
    let mut cursor = Cursor::new(list.strip_prefix(b"[")?);
    let text = cursor.string()?;
    Some((text, cursor.peek() == Some(b']')))
}

/// Глубже полезных для записи полей не бывает.
const DEPTH: u8 = 3;

/// Смысл уже встреченных полей. Программа пишет их почти в одном порядке, поэтому следующее обычно и стоит следующим.
#[derive(Default)]
pub struct Keys {
    known: Vec<(Tag, Vec<u8>, Option<Alias>)>,
    next: usize,
}

/// Глубина, длина, первая и последняя буквы имени: разные имена почти всегда различаются уже этим.
type Tag = [u8; 4];

impl Keys {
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
        // в строках с большим числом разных полей помнить все незачем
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

    /// Имена от внутреннего к внешнему через кавычку: внутри имени она всегда экранирована.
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
        // в заголовках запроса остальные слова значат другое
        let headers = outer.ends_with(b"headers");
        let short = dictionary.get(name).filter(|a| {
            !a.top
                && name != b"name"
                && (!headers
                    || matches!(
                        a.role,
                        Role::Agent | Role::Referer | Role::Host | Role::Size
                    ))
        });
        // `req.headers.content-length` это размер запроса, а не ответа
        let sent = outer.starts_with(b"req") || outer.ends_with(b"request");
        let alias = full
            .or(short)
            .filter(|a| !(sent && a.role == Role::Size && a.rank > 0))?;
        Some(alias)
    }
}

impl Json {
    pub fn new(marks: &[String], unit: Option<Unit>, dictionary: Arc<Dictionary>) -> Self {
        Json {
            marks: marks.iter().map(|m| Finder::new(m).into_owned()).collect(),
            unit,
            dictionary,
        }
    }

    /// То же без примет программы: для строк, записанных чуть иначе.
    pub fn general(&self) -> Json {
        Json::new(&[], self.unit, self.dictionary.clone())
    }

    pub fn is_general(&self) -> bool {
        self.marks.is_empty()
    }

    pub fn parse<'a>(
        &self,
        line: &'a [u8],
        keys: &mut Keys,
        clock: &mut Clock,
    ) -> Option<Record<'a>> {
        if line.first() != Some(&b'{') || self.marks.iter().any(|mark| mark.find(line).is_none()) {
            return None;
        }
        let mut builder = Builder::new(self.unit);
        keys.next = 0;
        // заголовки ответа (resp_headers) только путают: там свои Date и Server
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
        Some(builder.finish(line))
    }
}

/// Глубже поля показываются одним куском JSON: рекурсия должна где-то кончиться.
const DEEPEST: u8 = 64;

/// Все поля по порядку: `request.method` -> `GET`. У обрезанного JSON видны поля до обрыва; ответ: дочитан ли он.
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

/// С отступами, по строке на значение. `None`: это не целый JSON.
pub fn pretty(text: &[u8]) -> Option<String> {
    let mut cursor = Cursor::new(text);
    if !matches!(cursor.peek()?, b'{' | b'[') || cursor.skip().is_none() || cursor.peek().is_some()
    {
        return None;
    }
    let mut cursor = Cursor::new(text);
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    // очень глубокая вложенность не должна съесть память отступами
    let line = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        out.resize(out.len() + depth.min(20) * 2, b' ');
    };
    while let Some(c) = cursor.peek() {
        let from = cursor.at;
        match c {
            b'"' => {
                let value = unescape(cursor.string()?);
                // значение с кавычками внутри остаётся экранированным, остальное читается как текст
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

    /// Наш проход и serde_json видят одни и те же строки: ключи, экранирование, вложенность.
    #[test]
    fn agrees_with_serde_json() {
        // маленький генератор случайных чисел: одинаковый при каждом запуске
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
                    // заголовок в Caddy: список из одной строки показан как строка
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
            // обрезанный JSON не принимается
            assert!(
                !fields(&text.as_bytes()[..text.len() - 1], &mut |_, _| {}),
                "{text}"
            );
            assert!(
                pretty(&text.as_bytes()[..text.len() - 1]).is_none(),
                "{text}"
            );
            // с отступами это тот же самый JSON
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
        let record = Json::new(
            &["\"DownstreamStatus\"".to_string()],
            Some(Unit::Nanos),
            Config::built_in().dictionary,
        )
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
