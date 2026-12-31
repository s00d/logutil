//! Lines with a separator where the header of the file names the columns: CSV, TSV, W3C (IIS, CloudFront).

use crate::format::meaning::{Dictionary, Record, Role, Text, Unit};
use crate::format::{Each, Need, percent_decode, time::Clock, unescape};
use std::borrow::Cow;

pub struct Table {
    separator: u8,
    /// The header as it stands in the file. W3C has none: its service lines begin with `#`.
    header: Option<Vec<u8>>,
    columns: Vec<Column>,
}

struct Column {
    name: String,
    /// `None`: a record has no place for it.
    role: Option<(Role, Unit)>,
}

/// The beginning of a W3C header.
const FIELDS: &[u8] = b"#Fields:";

impl Table {
    /// A table, if the file begins with the names of columns.
    pub fn of(sample: &[Vec<u8>], dictionary: &Dictionary, clock: &mut Clock) -> Option<Table> {
        if let Some(fields) = sample
            .iter()
            .take(20)
            .find_map(|line| line.strip_prefix(FIELDS))
        {
            let separator = if sample
                .iter()
                .find(|l| !l.starts_with(b"#"))
                .is_some_and(|l| l.contains(&b'\t'))
            {
                b'\t'
            } else {
                b' '
            };
            let names: Vec<_> = fields
                .split(|c| matches!(c, b' ' | b'\t'))
                .filter(|n| !n.is_empty())
                .map(Cow::Borrowed)
                .collect();
            let table = Table::new(separator, None, &names, dictionary);
            return (table.known() > 1).then_some(table);
        }
        let first = sample.first()?;
        let first = first.strip_prefix(b"\xef\xbb\xbf").unwrap_or(first);
        (*b"\t,;|").into_iter().find_map(|separator| {
            let mut names = Vec::new();
            split(first, separator, true, |name| names.push(name));
            let words = names.iter().all(|n| {
                n.first()
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'@' | b'_'))
                    && n.len() < 64
            });
            if names.len() < 3 || !words {
                return None;
            }
            let table = Table::new(separator, Some(first.to_vec()), &names, dictionary);
            // the columns are neither about requests nor about logs: it is still a table if all lines have equally
            // many
            let known = table.known() > 1
                && sample
                    .get(1)
                    .is_none_or(|line| table.parse(line, clock).is_some());
            (known || sample.len() > 2 && table.is_regular(&sample[1..])).then_some(table)
        })
    }

    fn new(
        separator: u8,
        header: Option<Vec<u8>>,
        names: &[Text],
        dictionary: &Dictionary,
    ) -> Table {
        let mut columns: Vec<Column> = names
            .iter()
            .map(|n| Column {
                name: String::from_utf8_lossy(n).into_owned(),
                role: None,
            })
            .collect();
        let place = |name: &str| {
            names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(name.as_bytes()))
        };
        // the day and the time are in different columns
        let apart = place("date").zip(place("time"));
        // `time-taken`: IIS writes milliseconds, and CloudFront, where a tab divides the columns, seconds
        let seconds = header.is_none() && separator == b'\t';
        let mut best: Vec<(u8, usize, Role, Unit)> = names
            .iter()
            .enumerate()
            .filter_map(|(at, name)| {
                dictionary.find(name).map(|alias| {
                    (
                        alias.rank,
                        at,
                        alias.role,
                        alias.unit.filter(|_| !seconds).unwrap_or(Unit::Seconds),
                    )
                })
            })
            .filter(|(_, _, role, _)| apart.is_none() || *role != Role::Time)
            .collect();
        best.extend(apart.into_iter().flat_map(|(day, clock)| {
            [
                (0, day, Role::Day, Unit::Seconds),
                (0, clock, Role::Clock, Unit::Seconds),
            ]
        }));
        best.sort_by_key(|(rank, at, ..)| (*rank, *at));
        for (_, at, role, unit) in best {
            if !columns
                .iter()
                .any(|c| c.role.is_some_and(|(taken, _)| taken == role))
            {
                columns[at].role = Some((role, unit));
            }
        }
        Table {
            separator,
            header,
            columns,
        }
    }

    /// A header or a comment.
    pub fn is_service(&self, line: &[u8]) -> bool {
        match &self.header {
            Some(header) => header == line,
            None => line.starts_with(b"#"),
        }
    }

    /// Whether there is a column with this name.
    pub fn has(&self, name: &str) -> bool {
        self.columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn name(&self) -> &'static str {
        match (&self.header, self.separator) {
            (None, b'\t') => "cloudfront",
            (None, _) => "w3c",
            (_, b'\t') => "tsv",
            _ => "csv",
        }
    }

    /// How many columns have a place in a record.
    fn known(&self) -> usize {
        self.columns.iter().filter(|c| c.role.is_some()).count()
    }

    /// Names are different short words, and all lines have equally many columns.
    fn is_regular(&self, lines: &[Vec<u8>]) -> bool {
        let word = |name: &str| {
            name.len() <= 40
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' ' | '.'))
        };
        let same = |line: &Vec<u8>| {
            let mut columns = 0;
            split(line, self.separator, true, |_| columns += 1);
            columns == self.columns.len()
        };
        let distinct = self.columns.iter().enumerate().all(|(at, c)| {
            word(&c.name) && !self.columns[..at].iter().any(|other| other.name == c.name)
        });
        distinct && lines.iter().filter(|l| same(l)).count() * 10 >= lines.len() * 9
    }

    /// Columns that have no place of their own in a record.
    pub fn fields(&self, line: &[u8], need: &Need, each: &mut Each) {
        let mut at = 0;
        split(line, self.separator, self.header.is_some(), |value| {
            match self.columns.get(at) {
                Some(column) if column.role.is_none() && need(&column.name) => {
                    each(&column.name, value.trim_ascii())
                }
                Some(_) => {}
                // there are more columns than in the header
                None => {
                    let name = format!("column_{}", at + 1);
                    if need(&name) {
                        each(&name, value.trim_ascii());
                    }
                }
            }
            at += 1;
        });
    }

    pub fn parse<'a>(&self, line: &'a [u8], clock: &mut Clock) -> Option<Record<'a>> {
        let mut record = Record::default();
        let (mut at, mut good) = (0, true);
        let w3c = self.header.is_none();
        split(line, self.separator, !w3c, |value| {
            if let Some(Column {
                role: Some((role, unit)),
                ..
            }) = self.columns.get(at)
            {
                let value = match value {
                    Cow::Borrowed(v) => Cow::Borrowed(v.trim_ascii()),
                    owned => owned,
                };
                let value = if w3c && matches!(role, Role::Agent | Role::Referer) {
                    decode(value)
                } else {
                    value
                };
                good &= record.set(*role, *unit, value, clock);
            }
            at += 1;
        });
        // the tail may differ by a couple of columns, but not twofold
        if !good || at < 2 || at + 2 < self.columns.len() || at > self.columns.len() + 3 {
            return None;
        }
        // the clock of W3C is always UTC
        record.join_time(clock, w3c);
        record.settle();
        record.or_line(line);
        Some(record)
    }
}

/// In W3C spaces are replaced with `+`, in CloudFront with `%20`.
fn decode(value: Text<'_>) -> Text<'_> {
    if !value.contains(&b'+') && !value.contains(&b'%') {
        return value;
    }
    let mut out = Vec::with_capacity(value.len());
    percent_decode(&value, &mut out);
    // `+` is a space only if there are no real spaces
    if !value.contains(&b'%') {
        out.iter_mut()
            .filter(|c| **c == b'+')
            .for_each(|c| *c = b' ');
    }
    Cow::Owned(out)
}

/// Divides a line by the separator; inside quotes the separator means nothing, `""` inside them is a quote.
pub fn split<'a>(line: &'a [u8], separator: u8, quoted: bool, mut each: impl FnMut(Text<'a>)) {
    let mut at = 0;
    loop {
        if quoted && line.get(at) == Some(&b'"') {
            let from = at + 1;
            let mut escaped = false;
            at = from;
            loop {
                match memchr::memchr(b'"', &line[at..]) {
                    None => {
                        at = line.len();
                        break;
                    }
                    Some(quote) => {
                        at += quote;
                        if line.get(at + 1) != Some(&b'"') {
                            break;
                        }
                        escaped = true;
                        at += 2;
                    }
                }
            }
            let value = &line[from..at];
            let value = if escaped {
                let mut out = Vec::with_capacity(value.len());
                let mut skip = false;
                for &c in value {
                    skip = c == b'"' && !skip;
                    if !skip {
                        out.push(c);
                    }
                }
                Cow::Owned(out)
            } else {
                unescape(value)
            };
            each(value);
            at = (at + 1).min(line.len());
        } else {
            let end = memchr::memchr(separator, &line[at..]).map_or(line.len(), |len| at + len);
            each(unescape(&line[at..end]));
            at = end;
        }
        if line.get(at) != Some(&separator) {
            // garbage after the closing quote
            match memchr::memchr(separator, &line[at..]) {
                Some(len) => at += len,
                None => return,
            }
        }
        at += 1;
    }
}
