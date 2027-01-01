//! A line by a pattern: fields and the texts between them, `$remote_addr - [$time_local] "$request"`.

use super::words;
use crate::format::meaning::{
    self, Dictionary, NO_DURATION, NO_SIZE, NO_TIME, Record, Role, Unit, micros, pack,
};
use crate::format::{COMMON, Each, Need, is_none, time::Clock, unescape};
use anyhow::{Result, ensure};
use memchr::memmem::{self, Finder};
use std::borrow::Cow;

enum Step {
    /// The text of the format as it is, see `literal`.
    Text(Vec<u8>),
    Field(Field),
}

struct Field {
    role: Role,
    unit: Unit,
    /// What the user calls the field, see `plain`.
    name: String,
    /// A record has no place for this value: it is available only by name.
    extra: bool,
    /// There may be several values, separated by a comma or a colon with a space.
    list: bool,
    only: Only,
    end: End,
}

enum End {
    Line,
    Byte(u8),
    /// A status with the next field right after it.
    Digits(usize),
    Text(Vec<u8>),
    /// A field in quotes; everything between the closing quote and the next field is kept here.
    Quote(Vec<u8>),
}

pub struct Template {
    /// The text a line begins with.
    pub lead: Finder<'static>,
    steps: Vec<Step>,
    /// After this step a missing or an extra tail does not hinder the line.
    required: usize,
    has_request: bool,
    has_method: bool,
    /// A format from server settings or from a person: the meaning of each field is known. In a ready format it is
    /// only a guess.
    given: bool,
    /// It has something all records are counted by, not only names of its own.
    pub measures: bool,
}

/// A field in the text of a format.
struct Name<'t> {
    name: &'t str,
    role: Role,
    unit: Unit,
    only: Only,
}

/// What the value of an own field may be.
#[derive(Clone, Copy, PartialEq)]
enum Only {
    Any,
    /// `${name:number}`: digits or a dash.
    Number,
    /// `${name:word}`: letters and spaces.
    Word,
}

enum Token<'t> {
    Text(Cow<'t, str>),
    Field(Name<'t>),
}

/// The name for what stands in the line after the last field of the format.
const REST: &str = "rest";
const PROTOCOL: &str = "protocol";

impl Template {
    pub fn new(format: &str, variables: &Dictionary, given: bool) -> Result<Self> {
        let tokens = tokens(format, variables);
        ensure!(
            tokens.iter().any(|t| matches!(t, Token::Field(_))),
            "The format has no fields: write them as nginx variables ($remote_addr), short names ($ip $time $status $level $message, any other $name) or Apache directives (%h)"
        );
        Ok(Self::compile(merge(tokens, format)?, given))
    }

    fn compile(tokens: Vec<Token>, given: bool) -> Self {
        let has = |role: Role| {
            tokens
                .iter()
                .any(|t| matches!(t, Token::Field(f) if f.role == role))
        };
        let has_request = has(Role::Request) || has(Role::Url);
        let last_of = |roles: &[Role]| {
            tokens
                .iter()
                .position(|t| matches!(t, Token::Field(f) if roles.contains(&f.role)))
                .map_or(0, |i| i + 1)
        };
        let required = if !has_request {
            tokens.len()
        } else if has(Role::Time) || has(Role::Clock) {
            last_of(&[Role::Time])
                .max(last_of(&[Role::Clock]))
                .max(last_of(&[Role::Request, Role::Url]))
        } else {
            last_of(&[Role::Status]).max(last_of(&[Role::Request, Role::Url]))
        };
        let json =
            matches!(tokens.first(), Some(Token::Text(t)) if t.trim_start().starts_with('{'));
        let mut steps = Vec::new();
        let mut used: Vec<String> = COMMON
            .into_iter()
            .chain(["time", "size", "duration", REST])
            .chain(has(Role::Request).then_some(PROTOCOL))
            .map(String::from)
            .collect();
        let mut roles = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            steps.push(match token {
                Token::Text(text) => Step::Text(text.as_bytes().to_vec()),
                Token::Field(Name {
                    name,
                    role,
                    unit,
                    only,
                }) => {
                    let text = index
                        .checked_sub(1)
                        .and_then(|i| {
                            if let Token::Text(t) = &tokens[i] {
                                Some(t.as_ref())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    let end = match tokens.get(index + 1) {
                        Some(Token::Text(after))
                            if text.ends_with('"') && after.starts_with('"') =>
                        {
                            End::Quote(after.as_bytes()[1..].to_vec())
                        }
                        Some(Token::Text(after)) if after.len() == 1 => {
                            End::Byte(after.as_bytes()[0])
                        }
                        Some(Token::Text(after)) => End::Text(after.as_bytes().to_vec()),
                        Some(Token::Field(..)) if *role == Role::Status => End::Digits(3),
                        Some(Token::Field(..)) => End::Byte(b'/'),
                        None => End::Line,
                    };
                    // `escape=json`: the field is called by the key it stands under in the log
                    let mut own = json
                        .then(|| key_before(text))
                        .flatten()
                        .map_or_else(|| plain(name), String::from);
                    let extra = own != "_" && (*role == Role::Own || roles.contains(role));
                    roles.push(*role);
                    // the name is taken already (`$request_time` for the second time): the label before the field
                    // (`rt=`) or the full name of the variable is used
                    if extra && used.contains(&own) {
                        let label = text
                            .trim_end_matches(['=', ':', '"', ' '])
                            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .next()
                            .unwrap_or_default();
                        let full = name;
                        let numbered = (2..).map(|n| format!("{full}_{n}"));
                        own = [label.to_string(), full.to_string()]
                            .into_iter()
                            .chain(numbered)
                            .find(|n| !n.is_empty() && !used.contains(n))
                            .unwrap_or(own);
                    } else if *role == Role::Client && own == "client" {
                        // one address is shown under this name, and here may be a list or a port
                        own = "client_address".into();
                    }
                    used.push(own.clone());
                    Step::Field(Field {
                        role: *role,
                        unit: *unit,
                        name: own,
                        extra,
                        list: name.starts_with("upstream_") || name.contains("forwarded_for"),
                        only: *only,
                        end,
                    })
                }
            });
        }
        let lead = Finder::new(if let Some(Step::Text(text)) = steps.first() {
            text.as_slice()
        } else {
            b""
        })
        .into_owned();
        Template {
            lead,
            steps,
            required,
            has_request,
            has_method: has(Role::Method),
            measures: [Role::Client, Role::Status, Role::Duration]
                .map(has)
                .contains(&true),
            given,
        }
    }

    fn named(&self) -> impl Iterator<Item = &Field> {
        self.steps.iter().filter_map(|s| {
            if let Step::Field(f) = s {
                Some(f)
            } else {
                None
            }
        })
    }

    pub fn has(&self, name: &str) -> bool {
        self.named().any(|f| f.extra && f.name == name)
    }

    pub fn has_role(&self, role: Role) -> bool {
        self.named().any(|f| f.role == role)
    }

    /// How much constant text the format has.
    pub fn fixed(&self) -> usize {
        self.steps
            .iter()
            .map(|s| if let Step::Text(t) = s { t.len() } else { 0 })
            .sum()
    }

    pub fn parse<'a>(&self, line: &'a [u8], clock: &mut Clock) -> Option<Record<'a>> {
        let mut record = Record::default();
        let (exact, wide) = self.read(line, true, clock, &mut record).or_else(|| {
            record = Record::default();
            doubled(line)
                .then(|| self.read(line, false, clock, &mut record))
                .flatten()
        })?;
        (record.exact, record.wide) = (exact, wide);
        self.finish(record, line, clock)
    }

    /// Adds the values of the line to the record. A line that did not fit may leave there those that stand before the
    /// mismatch.
    pub fn fill<'a>(
        &self,
        line: &'a [u8],
        clock: &mut Clock,
        record: &mut Record<'a>,
    ) -> Option<(bool, bool)> {
        self.read(line, true, clock, record).or_else(|| {
            if doubled(line) {
                self.read(line, false, clock, record)
            } else {
                None
            }
        })
    }

    /// Whether the line looks like this format. Values are not read: the border of records is looked for at every
    /// line of the file.
    pub fn fits(&self, line: &[u8], clock: &mut Clock) -> bool {
        // a word at the place of the level must be a level: otherwise it is any text with a colon
        let mut fits = |wide| {
            self.split(line, clock, wide, |field, value, _, _| {
                field.role != Role::Level || meaning::level(value).is_some()
            })
            .is_some()
        };
        // continuations have an indent
        let start = if self.lead.needle().is_empty() {
            !line.starts_with(b" ")
        } else {
            line.starts_with(self.lead.needle())
        };
        start && (fits(true) || doubled(line) && fits(false))
    }

    /// Returns whether the line matched to the last character and how the gaps were read: two spaces in a row are
    /// either aligned columns or an empty field between them.
    #[inline]
    fn read<'a>(
        &self,
        line: &'a [u8],
        wide: bool,
        clock: &mut Clock,
        record: &mut Record<'a>,
    ) -> Option<(bool, bool)> {
        self.split(line, clock, wide, |field, value, time, clock| {
            // a word at the place of the level in a ready format: this is a line of another program
            let alien = !self.given
                && field.role == Role::Level
                && !is_none(value)
                && meaning::level(value).is_none();
            !alien && take(record, field, value, time, clock)
        })
        .map(|(exact, _)| (exact, wide))
    }

    /// Fields that the record does not have or that went into it only in part. The line is not read past the last one
    /// needed.
    pub fn fields(&self, line: &[u8], wide: bool, need: &Need, clock: &mut Clock, each: &mut Each) {
        let wanted = |f: &Field| need(&f.name) || f.role == Role::Request && need(PROTOCOL);
        // the tail is needed also when a name was asked for that the format does not have: `field 7`
        let rest = need(REST) || !self.given && !self.named().any(wanted);
        let mut left = self.named().filter(|f| wanted(f)).count() + rest as usize;
        if left == 0 {
            return;
        }
        let end = self.split(line, clock, wide, |field, value, _, _| {
            if wanted(field) {
                let value = unescape(value);
                if field.name != "_" && (field.extra || is_lossy(field, &value)) {
                    each(&field.name, &value);
                }
                if field.role == Role::Request
                    && need(PROTOCOL)
                    && let Some(at) = memmem::rfind(&value, b" HTTP/")
                {
                    each(PROTOCOL, &value[at + 1..]);
                }
                left -= 1;
            }
            left > 0
        });
        if let Some((_, end)) = end.filter(|(_, end)| rest && !line[*end..].trim_ascii().is_empty())
        {
            if self.given {
                each(REST, line[end..].trim_ascii())
            } else {
                words::tail(line, end, each)
            }
        }
    }

    /// The values do not look like what the ready format calls them: this log has other columns.
    pub fn is_doubtful(&self, sample: &[Vec<u8>], clock: &mut Clock) -> bool {
        if self.given {
            return false;
        }
        let (mut read, mut doubts) = (0, 0);
        // `%D` at the end of a line: a whole number without a label could also be a port or a connection number
        let (mut last, mut zero) = (Vec::new(), false);
        for line in sample {
            let Some(record) = self.parse(line, clock) else {
                continue;
            };
            let (mut doubt, mut passed) = (false, 0);
            self.split(line, clock, record.wide, |field, value, _, _| {
                let after = &line[value.as_ptr() as usize - line.as_ptr() as usize + value.len()..];
                doubt |= !is_none(value) && is_odd(field, value, after);
                passed += 1;
                match (&field.role, &field.end) {
                    (Role::Duration, End::Line) if field.unit == Unit::Micros => {
                        last.extend(meaning::number(value))
                    }
                    // Apache writes an empty response as `-`, and a zero is written by nginx, which has no
                    // microseconds
                    (Role::Size, _) => zero |= value == b"0",
                    _ => {}
                }
                true
            });
            read += 1;
            // a format that was not read to the end has a shorter and correct one
            doubts += (doubt || passed < self.named().count()) as usize;
        }
        // a port is always the same, a connection number only grows
        let counts = last.len() > 9 && last.is_sorted();
        doubts * 2 > read || !last.is_empty() && (zero || counts)
    }

    /// The texts of the format and the values of the fields in order: together with the tail this is the whole line.
    pub fn pieces<'a>(
        &self,
        line: &'a [u8],
        clock: &mut Clock,
    ) -> Option<(Vec<&'a [u8]>, &'a [u8])> {
        let wide = self.fill(line, clock, &mut Record::default())?.1;
        let mut values = Vec::new();
        let (_, end) = self.split(line, clock, wide, |_, value, _, _| {
            values.push(value);
            true
        })?;
        Some((values, &line[end..]))
    }

    /// Where and why the line did not fit; `None`: it did.
    pub fn explain(&self, line: &[u8], clock: &mut Clock) -> Option<String> {
        if self.parse(line, clock).is_some() {
            return None;
        }
        let mut record = Record::default();
        let (mut passed, mut end, mut wrong) = (0usize, 0, None);
        self.split(line, clock, true, |field, value, time, clock| {
            let from = value.as_ptr() as usize - line.as_ptr() as usize;
            if !take(&mut record, field, value, time, clock) {
                wrong = Some((from, field.name.clone(), value));
                return false;
            }
            (passed, end) = (passed + 1, from + value.len());
            true
        });
        let show = |text: &[u8]| String::from_utf8_lossy(&text[..text.len().min(40)]).into_owned();
        let column = |at: usize| String::from_utf8_lossy(&line[..at]).chars().count() + 1;
        if let Some((at, name, value)) = wrong {
            return Some(format!(
                "column {}: «{}» is not ${name}",
                column(at),
                show(value)
            ));
        }
        let places: Vec<(usize, &Field)> = self
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                if let Step::Field(f) = s {
                    Some((i, f))
                } else {
                    None
                }
            })
            .collect();
        let before = passed.checked_sub(1).map(|n| places[n]);
        let after = before.map_or(String::new(), |(_, field)| {
            format!(" after ${}", field.name)
        });
        let mut at = end;
        if let Some(Step::Text(text)) = self.steps.get(before.map_or(0, |(i, _)| i + 1)) {
            match literal(&line[at..], text, true) {
                Some(len) => at += len,
                None => return Some(format!("column {}: no «{}»{after}", column(at), show(text))),
            }
        }
        let next = places.get(passed);
        Some(match next.and_then(|(i, _)| self.steps.get(i + 1)) {
            Some(Step::Text(text)) => format!(
                "column {}: ${} has no end, «{}» is not found",
                column(at),
                next.map_or("", |(_, f)| &f.name),
                show(text)
            ),
            _ => "the request is empty".to_string(),
        })
    }

    /// Goes along the line by steps. `each` gets a field, its text as it is and the time if the clock has read it
    /// already; `false` from it stops the parsing. Returns whether the line matched to the last character and how far
    /// it was read.
    #[inline(always)]
    fn split<'a>(
        &self,
        line: &'a [u8],
        clock: &mut Clock,
        wide: bool,
        mut each: impl FnMut(&Field, &'a [u8], Option<i64>, &mut Clock) -> bool,
    ) -> Option<(bool, usize)> {
        let mut exact = true;
        let mut at = 0;
        // the length of the text already found while looking for the end of the field before it
        let mut found_text = None;
        for (index, step) in self.steps.iter().enumerate() {
            let done = index >= self.required;
            match step {
                Step::Text(text) => match found_text
                    .take()
                    .or_else(|| literal(&line[at..], text, wide))
                {
                    Some(len) => at += len,
                    // the line ended before the format but did not differ from it
                    None if done && text.starts_with(line[at..].trim_ascii_end()) => {
                        exact = false;
                        break;
                    }
                    // the line is broken off right before the closing text
                    None if index + 1 == self.required && at == line.len() => break,
                    None => return None,
                },
                Step::Field(field) => {
                    let Field {
                        role, list, end, ..
                    } = field;
                    let rest = &line[at..];
                    // there are spaces inside a time too: only the clock knows where it ends
                    if *role == Role::Time
                        && (matches!(end, End::Line | End::Byte(b' '))
                            || matches!(end, End::Text(t) if t[0] == b' '))
                        && let Some((time, len)) = clock.measure(rest)
                    {
                        if !each(field, &rest[..len], Some(time), clock) {
                            return None;
                        }
                        at += len;
                        continue;
                    }
                    let found = match end {
                        End::Line if *list => Some(rest.len()),
                        // unknown fields may follow the last one
                        End::Line
                            if !matches!(
                                role,
                                Role::Own
                                    | Role::Agent
                                    | Role::Message
                                    | Role::Request
                                    | Role::Source
                            ) =>
                        {
                            Some(memchr::memchr(b' ', rest).unwrap_or(rest.len()))
                        }
                        End::Line => Some(rest.len()),
                        End::Byte(byte) if *list => list_end(rest, *byte),
                        // `$request` without quotes
                        End::Byte(b' ') if *role == Role::Request => memmem::find(rest, b" HTTP/")
                            .and_then(|http| {
                                memchr::memchr(b' ', &rest[http + 1..]).map(|len| http + 1 + len)
                            }),
                        End::Byte(b' ') if wide => memchr::memchr2(b' ', b'\t', rest),
                        End::Byte(byte) => memchr::memchr(*byte, rest),
                        End::Digits(len) => (rest.len() > *len).then_some(*len),
                        End::Text(text) => find(rest, text, wide).map(|(at, len)| {
                            found_text = Some(len);
                            at
                        }),
                        End::Quote(after) => quote(rest, after, wide).map(|(at, len)| {
                            found_text = len;
                            at
                        }),
                    };
                    let len = match found {
                        Some(len) => len,
                        // the last field of a shortened line ends together with it; the closing text is no longer
                        // there
                        None if index + 1 >= self.required => match end {
                            End::Quote(_) if done => return Some((false, at)),
                            End::Quote(_) => return None,
                            _ => memchr::memchr(b' ', rest).unwrap_or(rest.len()),
                        },
                        None => return None,
                    };
                    if !each(field, &rest[..len], None, clock) {
                        return None;
                    }
                    at += len;
                }
            }
        }
        Some((exact && line[at..].trim_ascii().is_empty(), at))
    }

    /// The last checks, when all fields are collected.
    pub fn finish<'a>(
        &self,
        mut record: Record<'a>,
        line: &'a [u8],
        clock: &mut Clock,
    ) -> Option<Record<'a>> {
        record.join_time(clock, false);
        record.request = self.has_request;
        if !self.has_request && record.message.is_empty() {
            // the format has no request: the whole line is shown
            record.message = Cow::Borrowed(line);
        } else if self.given {
            // the method and the address are separate fields and both are empty: the server did not parse the request
            record.settle();
        }
        // an empty address in a format with a request: this is just a similar text
        (!self.has_request
            || record.is_request()
                && (!self.has_method || record.bad_request || !record.method.is_empty()))
        .then_some(record)
    }
}

/// Puts the value of a field into the record. `false`: the value cannot be this field.
#[inline(always)]
fn take<'a>(
    record: &mut Record<'a>,
    field: &Field,
    value: &'a [u8],
    time: Option<i64>,
    clock: &mut Clock,
) -> bool {
    let fits = match field.only {
        Only::Any => true,
        Only::Number => value == b"-" || !value.is_empty() && value.iter().all(u8::is_ascii_digit),
        Only::Word => value.iter().all(|c| c.is_ascii_alphabetic() || *c == b' '),
    };
    if !fits {
        return false;
    }
    match field.role {
        Role::Own => return true,
        // there may be several addresses: the main one is written first, the others are for the case when it is empty
        Role::Client if !record.client.is_empty() => {}
        role if field.extra && role != Role::Client => {}
        Role::Time if time.is_some() => record.time = time.unwrap_or(NO_TIME),
        Role::Duration if field.list => {
            let parts = value
                .split(|c| matches!(c, b',' | b':' | b' '))
                .filter_map(|v| meaning::duration(v, field.unit));
            record.duration = parts
                .map(micros)
                .reduce(|a, b| a + b)
                .map_or(NO_DURATION, pack);
        }
        role => {
            // a word at the place of the size or the duration: this is a similar but foreign line
            return record.set(role, field.unit, unescape(value), clock)
                && (is_none(value)
                    || !(role == Role::Size && record.size == NO_SIZE
                        || role == Role::Duration && record.duration == NO_DURATION));
        }
    }
    true
}

/// The value is not at its place. `after`: the line behind it.
fn is_odd(field: &Field, value: &[u8], after: &[u8]) -> bool {
    // quotes where the format has none
    if value.starts_with(b"\"") && !matches!(field.end, End::Quote(_)) {
        return true;
    }
    let integer = value.iter().all(u8::is_ascii_digit);
    match field.role {
        // `$request_time` always has a fraction, `%D` is always the last
        Role::Duration if field.unit == Unit::Seconds => integer,
        Role::Duration if matches!(field.end, End::Line) => {
            integer && !after.trim_ascii().is_empty()
        }
        // of two numbers in a row any may be the size
        Role::Size if matches!(field.end, End::Line) => words::starts_with_integer(after),
        Role::Status => !meaning::number(value).is_some_and(|v| meaning::is_status(v as u16)),
        Role::Host => integer || meaning::is_ip(value),
        // two addresses in a row
        Role::Client if field.name == "forwarded_for" => !meaning::is_ip(value),
        Role::Client => value.contains(&b' ') && !value.contains(&b','),
        // a request body: a form or JSON
        Role::Referer => {
            meaning::is_ip(value)
                || words::is_agent(value)
                || value.starts_with(b"{")
                || value.contains(&b'=') && !value.contains(&b'/')
        }
        // the address of a page, the name of a server, a request body
        Role::Agent => {
            value.starts_with(b"http") && value.contains(&b':')
                || value.starts_with(b"{")
                || meaning::is_ip(value)
                || !value.contains(&b' ')
                    && !value.contains(&b'/')
                    && value.iter().any(|c| matches!(c, b'.' | b'='))
        }
        _ => field.name == "forwarded_for" && !meaning::is_ip(value),
    }
}

/// The record did not keep the whole value: a list of addresses, several durations, an unknown level.
fn is_lossy(field: &Field, value: &[u8]) -> bool {
    !is_none(value)
        && match field.role {
            Role::Client => meaning::client(Cow::Borrowed(value)).len() != value.len(),
            Role::Size => meaning::number(value).is_none(),
            Role::Duration => meaning::duration(value, field.unit).is_none(),
            Role::Level => meaning::level(value).is_none(),
            Role::Status => meaning::number(value).is_none_or(|v| v < 100),
            _ => false,
        }
}

fn doubled(line: &[u8]) -> bool {
    memmem::find(line, b"  ").is_some()
}

/// How many bytes of the line the text of the format takes. `wide`: any number of spaces and tabs, but not zero,
/// matches the spaces in it; a tab is always exactly one, otherwise empty columns of TSV would be lost.
#[inline]
fn literal(line: &[u8], text: &[u8], wide: bool) -> Option<usize> {
    if !wide {
        return line.starts_with(text).then_some(text.len());
    }
    let (mut at, mut from) = (0, 0);
    while from < text.len() {
        if text[from] == b' ' {
            let run = line[at..]
                .iter()
                .take_while(|c| matches!(c, b' ' | b'\t'))
                .count();
            // `\t $id`: after a tab there may be no alignment
            if run == 0 && (from == 0 || text[from - 1] != b'\t') {
                return None;
            }
            at += run;
            from += text[from..].iter().take_while(|c| **c == b' ').count();
        } else {
            if line.get(at) != Some(&text[from]) {
                return None;
            }
            (at, from) = (at + 1, from + 1);
        }
    }
    Some(at)
}

/// Where in `rest` the text of the format begins and how much it takes.
#[inline]
fn find(rest: &[u8], text: &[u8], wide: bool) -> Option<(usize, usize)> {
    let first = text[0];
    if first == b' ' && wide {
        // only the beginning of each gap: otherwise a long row of spaces would be looked at again from every one of
        // them
        return memchr::memchr2_iter(b' ', b'\t', rest)
            .filter(|&at| at == 0 || !matches!(rest[at - 1], b' ' | b'\t'))
            .find_map(|at| Some((at, literal(&rest[at..], text, wide)?)));
    }
    // values are usually short, calling memchr for them costs more than the search itself
    let mut at = 0;
    while at < rest.len() {
        if rest[at] == first
            && let Some(len) = literal(&rest[at..], text, wide)
        {
            return Some((at, len));
        }
        at += 1;
        if at == 24 {
            return memchr::memchr_iter(first, &rest[at..])
                .find_map(|next| Some((at + next, literal(&rest[at + next..], text, wide)?)));
        }
    }
    None
}

/// `…,"apikey":"` -> `apikey`
fn key_before(text: &str) -> Option<&str> {
    let text = text
        .strip_suffix('"')
        .filter(|t| t.trim_end().ends_with(':'))
        .unwrap_or(text);
    let text = text
        .trim_end()
        .strip_suffix(':')?
        .trim_end()
        .strip_suffix('"')?;
    text.rsplit('"').next().filter(|key| !key.is_empty())
}

/// `$arg_apikey` -> `apikey`, `$http_x_cdn` -> `cdn`.
fn plain(name: &str) -> String {
    if let Some(short) = [
        "arg_",
        "cookie_",
        "sent_http_",
        "upstream_http_",
        "http_x_",
        "http_",
    ]
    .iter()
    .find_map(|p| name.strip_prefix(p))
    .filter(|n| !n.is_empty())
    {
        return short.to_string();
    }
    match name {
        "upstream_addr" => "upstream",
        "server_port" => "port",
        "remote_user" => "user",
        name if name == "request_body" || name.starts_with("req_body") => "body",
        name => name,
    }
    .to_string()
}

/// Joins neighbour texts and deals with fields that have nothing between them.
fn merge<'t>(tokens: Vec<Token<'t>>, format: &str) -> Result<Vec<Token<'t>>> {
    let mut merged: Vec<Token> = Vec::new();
    for token in tokens {
        match (merged.last_mut(), &token) {
            (Some(Token::Text(a)), Token::Text(b)) => {
                a.to_mut().push_str(b);
                continue;
            }
            (
                Some(Token::Field(Name {
                    name: first,
                    role: a,
                    ..
                })),
                Token::Field(Name {
                    name: second,
                    role: b,
                    ..
                }),
            ) => {
                let target = |role: &Role| matches!(role, Role::Url | Role::Request);
                // `$uri$is_args$args`: this is still the address
                if target(a) && matches!(b, Role::Query | Role::Own)
                    || *a == Role::Own && *b == Role::Own
                {
                    continue;
                }
                // `$host$request_uri`: the address begins with `/`; a status is always three digits
                let place =
                    format
                        .find(&format!("${first}${second}"))
                        .map_or(String::new(), |at| {
                            format!(
                                " (column {} of the format)",
                                format[..at].chars().count() + 1
                            )
                        });
                ensure!(
                    *b == Role::Url && !target(a) || *a == Role::Status,
                    "Nothing separates ${first} from ${second}{place}, so their values cannot be told apart"
                );
            }
            _ => {}
        }
        merged.push(token);
    }
    Ok(merged)
}

/// The end of a list like `10.0.0.1:80, 10.0.0.2:80 : 10.0.0.3:80`: a separator inside it does not count.
fn list_end(rest: &[u8], byte: u8) -> Option<usize> {
    memchr::memchr_iter(byte, rest).find(|&at| {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        !(byte == b' '
            && (before.ends_with(b",") || before.ends_with(b" :") || after.starts_with(b": "))
            || byte == b',' && after.starts_with(b" "))
    })
}

/// The closing quote: not escaped and, if possible, with the right text after it (`escape=none` writes quotes inside
/// values as they are). Returns where it is and how much the text takes, if it is the right one.
fn quote(rest: &[u8], after: &[u8], wide: bool) -> Option<(usize, Option<usize>)> {
    let mut first = None;
    for at in memchr::memchr_iter(b'"', rest) {
        let slashes = rest[..at].iter().rev().take_while(|c| **c == b'\\').count();
        if slashes % 2 == 1 {
            continue;
        }
        if let Some(len) = literal(&rest[at + 1..], after, wide) {
            return Some((at, Some(1 + len)));
        }
        first = first.or(Some((at, None)));
    }
    first
}

/// Texts and fields in order. Of several names with one meaning the best gets it.
fn tokens<'t>(format: &'t str, variables: &Dictionary) -> Vec<Token<'t>> {
    let mut found = Vec::new();
    let mut ranks = Vec::new();
    let mut rest = format;
    while let Some(at) = rest.find('$') {
        found.push(Token::Text(rest[..at].into()));
        rest = &rest[at + 1..];
        let inside = rest.strip_prefix('{').and_then(|r| r.split_once('}'));
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let (name, after) = inside.unwrap_or(rest.split_at(len));
        let (name, kind) = name.split_once(':').unwrap_or((name, ""));
        let alias = variables.find(name.as_bytes()).filter(|_| kind != "number");
        let (role, unit, rank) = alias.map_or((Role::Own, Unit::Seconds, 0), |a| {
            (a.role, a.unit.unwrap_or(Unit::Seconds), a.rank)
        });
        let only = match kind {
            "number" => Only::Number,
            "word" => Only::Word,
            _ => Only::Any,
        };
        found.push(Token::Field(Name {
            name,
            role,
            unit,
            only,
        }));
        ranks.push((role, rank));
        rest = after;
    }
    found.push(Token::Text(rest.into()));
    let whole = ranks.iter().any(|(role, _)| *role == Role::Request);
    let mut own = ranks
        .iter()
        .map(|(role, rank)| {
            ranks
                .iter()
                .any(|(other, less)| other == role && less < rank)
                || whole && *role == Role::Url && *rank > 0
        })
        .collect::<Vec<_>>()
        .into_iter();
    for token in &mut found {
        if let Token::Field(field) = token
            && own.next() == Some(true)
        {
            field.role = Role::Own;
        }
    }
    found.retain(|token| !matches!(token, Token::Text(text) if text.is_empty()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Places};
    use crate::format::{Rule, time::Zone};
    use std::sync::Arc;

    fn clock() -> Clock {
        Clock::new(Zone::new(jiff::tz::TimeZone::UTC), 0)
    }

    /// The user's format read the same way as from the user's file.
    fn template(format: &str) -> Result<Template, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("own.toml");
        std::fs::write(
            &path,
            format!("[[format]]\nname = \"own\"\nline = '''{format}'''"),
        )
        .unwrap();
        let config = Config::load(&Places {
            files: vec![path],
            servers: Vec::new(),
        });
        match config
            .formats
            .into_iter()
            .find(|f| f.name == "own")
            .map(|f| Arc::into_inner(f).unwrap().rule)
        {
            Some(Rule::Line(template)) => Ok(template),
            _ => Err(config.problems.join("; ")),
        }
    }

    fn read<'a>(format: &str, line: &'a str) -> Option<Record<'a>> {
        template(format)
            .unwrap()
            .parse(line.as_bytes(), &mut clock())
    }

    const LINE: &str = r#"192.0.2.7 - - [31/Dec/2026:05:06:40 +0000] "GET /a\"b?x=1 HTTP/1.1" 404 121 "-" "agent \x22x\x22" 1500"#;

    /// One and the same line by the configurations of different servers.
    #[test]
    fn server_configs() {
        for format in [
            r#"%h %l %u %t "%r" %>s %b "%{Referer}i" "%{User-Agent}i" %D"#,
            r#"$remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_referer" "$http_user_agent" $duration_us"#,
        ] {
            let record = read(format, LINE).unwrap_or_else(|| panic!("{format}"));
            assert_eq!(&*record.client, b"192.0.2.7", "{format}");
            assert_eq!(&*record.target, b"/a\"b?x=1");
            assert_eq!(&*record.agent, b"agent \"x\"");
            assert_eq!(
                (record.status, record.size, record.duration),
                (404, 121, 1500)
            );
        }
    }

    /// After the request a line may end anywhere, before it may not.
    #[test]
    fn short_tail() {
        let format = r#"$remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_referer""#;
        for end in [
            LINE.find(" 404").unwrap(),
            LINE.find(" 121").unwrap(),
            LINE.find(" \"-\"").unwrap(),
            LINE.len(),
        ] {
            assert!(read(format, &LINE[..end]).is_some(), "{}", &LINE[..end]);
        }
        assert!(read(format, &LINE[..40]).is_none());
        assert!(read(format, "hello world").is_none());
    }

    /// Fields with nothing between them, lists of upstreams and a request without quotes.
    #[test]
    fn neighbours_and_lists() {
        let line = "10.0.0.1, 10.9.9.9 - 192.0.2.7 31/Dec/2026:05:06:40 +0000 GET /a?b=1 HTTP/1.1 40412 10.1.1.1:80, 10.1.1.2:80 : 10.1.1.3:80 0.001, 0.002 : 0.003 https://shop.example/a?b=1";
        let record = read("$http_x_forwarded_for - $remote_addr $time_local $request $status$body_bytes_sent $upstream_addr $upstream_response_time $scheme://$host$request_uri", line).unwrap();
        assert_eq!(
            (&*record.client, &*record.target, &*record.host),
            (&b"10.0.0.1"[..], &b"/a?b=1"[..], &b"shop.example"[..])
        );
        assert_eq!(
            (record.status, record.size, record.duration, record.exact),
            (404, 12, 6000, true)
        );
        let error = |format: &str| template(format).err().unwrap();
        assert!(
            error("$remote_addr$request_time $request").contains("$remote_addr from $request_time")
        );
        assert!(error("%h%u %r").contains("from"));
        // a time with a space at the very end
        let record = read(
            "$status|$request|$time_iso8601",
            "200|GET / HTTP/1.1|2026-12-31 05:06:40",
        )
        .unwrap();
        assert_eq!(record.time, 1_798_693_600_000);
    }

    /// Every field of a format is available by name, also a repeated one, a joined one and the tail after the last
    /// one.
    #[test]
    fn names() {
        let format = r#"$remote_addr - "$arg_apikey|$arg_user_id" [$time_local] $request_time "$request" $server_port $status "$http_x_forwarded_for" "$req_body_start$req_body_pwd" rt=$request_time "$http_x_cdn_request""#;
        let line = r#"192.0.2.7 - "KEY\x31|-" [31/Dec/2026:05:06:40 +0000] 0.250 "GET /a HTTP/1.1" 443 200 "10.0.0.1" "a=1\x222" rt=0.300 "yes" and more"#;
        let mut clock = clock();
        let template = template(format).unwrap();
        assert_eq!(
            template
                .parse(line.as_bytes(), &mut clock)
                .unwrap()
                .duration,
            250_000
        );
        let read = |need: &Need, clock: &mut Clock| {
            let mut found = Vec::new();
            template.fields(line.as_bytes(), true, need, clock, &mut |name, value| {
                found.push(format!("{name}={}", String::from_utf8_lossy(value)))
            });
            found
        };
        assert_eq!(
            read(&|_| true, &mut clock),
            [
                "apikey=KEY1",
                "user_id=-",
                "protocol=HTTP/1.1",
                "port=443",
                "forwarded_for=10.0.0.1",
                "body=a=1\"2",
                "rt=0.300",
                "cdn_request=yes",
                "rest=and more"
            ]
        );
        assert_eq!(read(&|n| n == "rt", &mut clock), ["rt=0.300"]);
    }

    /// A log of one's own in short names: aligned columns, a time with a space, unknown names are fields.
    #[test]
    fn own_log() {
        let format = "$time $level [$module] $_ took=$duration_ms $message";
        let line = "2026-12-31 05:06:40   WARN  [billing] x7 took=12.5 payment 17 declined";
        let record = read(format, line).unwrap();
        assert_eq!(
            (
                record.time,
                record.level as u8,
                record.duration,
                &*record.message
            ),
            (
                1_798_693_600_000,
                crate::format::meaning::Level::Warn as u8,
                12_500,
                &b"payment 17 declined"[..]
            )
        );
        let template = template(format).unwrap();
        let mut clock = clock();
        let mut found = Vec::new();
        template.fields(
            line.as_bytes(),
            true,
            &|_| true,
            &mut clock,
            &mut |name, value| found.push((name.to_string(), value.to_vec())),
        );
        assert_eq!(found, [("module".to_string(), b"billing".to_vec())]);
        // an empty column of TSV stays empty
        let record = read("$status\t$url\t$referer\t$ua", "200\t/a\t\tcurl/8").unwrap();
        assert_eq!(
            (&*record.referer, &*record.agent),
            (&b""[..], &b"curl/8"[..])
        );
        let mut why = |line: &str| {
            template
                .explain(line.as_bytes(), &mut clock)
                .unwrap_or_default()
        };
        assert_eq!(
            why("2026-12-31 05:06:40 WARN (billing) x7 took=12.5 a"),
            "column 21: $level has no end, « [» is not found"
        );
        assert_eq!(
            why("yesterday WARN [billing] x7 took=1 a"),
            "column 1: «yesterday» is not $time"
        );
        assert_eq!(why(line), "");
    }

    #[test]
    fn php_fpm() {
        let record = read(r#"%R - %u %t "%m %r%Q%q" %s %f %{mili}d %{kilo}M %C%%"#, "10.77.200.7 -  31/Dec/2026:05:06:53 +0000 \"GET /a?b=1\" 200 /app/index.php 3.752 2048 0.00%").unwrap();
        assert_eq!(
            (
                &*record.method,
                &*record.target,
                record.status,
                record.duration
            ),
            (&b"GET"[..], &b"/a?b=1"[..], 200, 3752)
        );
    }
}
