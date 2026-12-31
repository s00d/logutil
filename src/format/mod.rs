//! Разбор строк. Путь у всех один: `peel` снимает цвета и обёртки, `split` делит строку на названные куски,
//! `meaning` превращает их в запись. Сами форматы это данные, см. `config/formats.toml`.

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

/// Куда складываются поля строки: имя и раскодированное значение.
pub type Each<'f> = dyn FnMut(&str, &[u8]) + 'f;
/// Какие имена нужны: остальные не раскодируются.
pub type Need<'f> = dyn Fn(&str) -> bool + 'f;

pub enum Rule {
    Line(Template),
    Lines(Box<Lines>),
    Json(Json),
    Pairs(Arc<Dictionary>),
    Table(Table),
    /// Журнал приложения: время, уровень, источник и сообщение находятся по форме.
    Text(guess::Guess),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Origin {
    BuiltIn,
    /// Из файла пользователя.
    User(PathBuf),
    /// Из настроек сервера.
    Server(PathBuf),
}

pub struct Format {
    pub name: String,
    /// Программы, которые так пишут: их имена тоже годятся для `--preset`.
    pub programs: Vec<String>,
    pub about: String,
    pub origin: Origin,
    pub time: Option<Arc<str>>,
    pub rule: Rule,
}

impl Format {
    /// Формат, найденный в самом файле.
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
            Rule::Lines(rule) => rule.parse(line, clock),
            Rule::Json(rule) => rule.parse(line, keys, clock),
            Rule::Pairs(dictionary) => pairs::parse(line, dictionary, clock),
            Rule::Table(rule) => rule.parse(line, clock),
            Rule::Text(rule) => rule.parse(line, keys, clock),
        }
    }

    /// Поля, которые программа называет по-своему.
    fn fields(&self, record: &Record, need: &Need, clock: &mut Clock, each: &mut Each) {
        let line = record.inner;
        match &self.rule {
            Rule::Line(rule) => rule.fields(line, record.wide, need, clock, each),
            Rule::Lines(rule) => rule.fields(line, need, clock, each),
            Rule::Json(_) => {
                json::fields(line, each);
            }
            Rule::Pairs(_) => pairs::fields(line, each),
            Rule::Table(rule) => rule.fields(line, need, each),
            Rule::Text(rule) => rule.fields(record, clock, each),
        }
    }
}

/// Поля, которые есть у записей любого формата.
pub const COMMON: [&str; 11] = [
    "client", "method", "url", "query", "status", "host", "agent", "referer", "level", "source",
    "message",
];

/// Тело запроса, как бы его ни назвали: `$request_body`, `requestBody`, `body`.
pub fn is_body(name: &str) -> bool {
    let name = name.as_bytes();
    name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(b"body")
}

/// Пары `a=1&b=2` из адреса или тела, раскодированные. `want`: нужна только эта.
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
        // двоичное тело и XML тоже содержат `=`, но имён в них нет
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

/// Поля тела: JSON или пары формы.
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

/// Путь без запроса: `/a?b` и `/a?c` это одна страница.
pub fn split_target<'a>(target: &'a Text) -> (&'a [u8], &'a [u8]) {
    match memchr::memchr2(b'?', b'#', target) {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, b""),
    }
}

/// Что получилось из строки. Живёт одно значение на поток, поэтому запись не в куче.
#[allow(clippy::large_enum_variant)]
pub enum Parsed<'a> {
    Record(Record<'a>),
    /// Заголовок таблицы, комментарий W3C, пустая строка: не запись и не ошибка.
    Service,
    Unknown,
}

/// Как читать конкретный файл: обёртки снаружи внутрь, затем форматы по порядку.
#[derive(Default)]
pub struct Reader {
    pub wraps: Vec<Wrap>,
    pub formats: Vec<Arc<Format>>,
    /// Убирать цветовые коды терминала.
    ansi: bool,
    /// Имя сервера, с которого начинаются адреса почти всех запросов: в списке оно только мешает.
    site: Option<Vec<u8>>,
    /// Номер формата для сообщений сценария запуска, `WARNING: ...`: они бывают только до первой записи со временем.
    pub starting: Option<u8>,
}

/// Рабочая память одного потока.
#[derive(Default)]
pub struct Scratch {
    unwrapped: [Vec<u8>; 4],
    keys: Keys,
}

impl Reader {
    /// Все поля записи с именами: общие для любого формата, свои поля формата, `arg.ИМЯ` из адреса и `body.ИМЯ` из тела запроса.
    /// `want`: нужно только одно из них.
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
        // в журнале это поле обычно зовётся иначе (`$request_time`); если так же, то показывается, как написано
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
        // часть имени после `arg.` или `body.`; `None`: эти поля не нужны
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
            // своё поле с тем же именем повторять не нужно, только если и значение то же
            if wanted(name) && known(name).is_none_or(|v| !v.eq_ignore_ascii_case(value)) {
                each(name, value);
            }
            if let Some(want) = body_want.filter(|_| is_body(name)) {
                body(value, want, &mut |name, value| {
                    each(&format!("body.{name}"), value)
                });
            }
        });
    }

    /// То, что написано на обёртках.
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

    /// Почему строка не подошла шаблону.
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

    /// Есть ли у формата такое поле: только там, где поля перечислены заранее.
    pub fn has(&self, name: &str) -> bool {
        self.formats.iter().any(|f| match &f.rule {
            Rule::Line(rule) => rule.has(name),
            Rule::Table(rule) => rule.has(name),
            _ => false,
        })
    }

    pub fn read<'a>(
        &self,
        line: &'a [u8],
        scratch: &'a mut Scratch,
        clock: &mut Clock,
    ) -> Parsed<'a> {
        // copytruncate оставляет в начале файла дыру из нулей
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
                if record.target.starts_with(b"http") {
                    record.split_site(self.site.as_deref());
                }
                return Parsed::Record(record);
            }
        }
        Parsed::Unknown
    }

    /// Для шапки: «nginx combined · docker».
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

    /// Незаконченный кусок записи: продолжение в следующей строке файла.
    fn is_partial(&self, line: &[u8]) -> bool {
        self.wraps.first().is_some_and(|wrap| wrap.is_partial(line))
    }

    /// Бывают ли в этом журнале записи из нескольких строк файла, которые разбираются только целиком.
    pub fn is_long(&self) -> bool {
        self.lines().is_some() || self.wraps.first().is_some_and(|w| w.cuts())
    }

    /// Проходит ли между этими строками граница записей. Больше нигде начало и конец записи не определяются.
    pub fn is_border(&self, previous: &[u8], line: &[u8], clock: &mut Clock) -> bool {
        !self.is_partial(previous)
            && self
                .lines()
                .is_none_or(|lines| lines.starts(previous, line, clock))
    }

    /// После этой строки запись ещё может продолжиться.
    pub fn is_open(&self, line: &[u8]) -> bool {
        self.is_partial(line) || self.lines().is_some()
    }

    /// Где кончается запись, которая начинается в `from`, без пустых строк в конце, и где начинается следующая.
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

    /// Запись, как её видит разбор: куски, на которые её разрезал Docker, склеены.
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

/// Строка без перевода и начало следующей.
pub fn line_at(data: &[u8], at: usize) -> (&[u8], usize) {
    let end = memchr::memchr(b'\n', &data[at..]).map_or(data.len(), |len| at + len);
    let line = &data[at..end];
    (line.strip_suffix(b"\r").unwrap_or(line), end + 1)
}

/// Так серверы пишут, что значения нет.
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

/// Обратное преобразование того, что серверы экранируют: `\xNN`, `\uNNNN`, `\"`, `\\`, `\n`.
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
