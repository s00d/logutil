//! Conditions of selection: how they are checked, written and read. One language for the filter on the screen,
//! `--filter` and tabs.

use super::keys::Groups;
use super::row::{Column, Kind, Row};
use super::store::Store;
use super::view::{Query, View, Want};
use crate::config::{Config, close};
use crate::data::row::ATTACKS;
use crate::format::meaning::{LEVELS, METHODS, NO_DURATION, NO_SIZE, NO_TIME, Record, micros};
use crate::format::time::{Clock, Zone};
use crate::format::{Reader, is_none};
use crate::search::Finder;
use crate::text::{clean, date_time, url};
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Is,
    Not,
    More,
    AtLeast,
    Less,
    AtMost,
    Contains,
}

/// How a comparison is written; long ones first: `>=` is not `>`.
const OPS: [(&str, Op); 8] = [
    ("!=", Op::Not),
    (">=", Op::AtLeast),
    ("<=", Op::AtMost),
    (" contains ", Op::Contains),
    ("=", Op::Is),
    (">", Op::More),
    ("<", Op::Less),
    ("~", Op::Contains),
];

impl Op {
    fn holds<T: PartialOrd>(self, value: T, than: T) -> bool {
        match self {
            Op::Is => value == than,
            Op::Not => value != than,
            Op::More => value > than,
            Op::AtLeast => value >= than,
            Op::Less => value < than,
            Op::AtMost => value <= than,
            Op::Contains => false,
        }
    }
}

/// A number that is in the record itself.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Measure {
    Status,
    /// The first digit of the status: `5xx`.
    Class,
    Size,
    /// In microseconds.
    Duration,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Condition {
    /// The value of a column; `Is` or `Not`.
    Value(Column, Op, u32),
    Measure(Measure, Op, u64),
    Method(Op, u8),
    Level(Op, u8),
    /// Bits of `Row::flags`: any of them fits.
    Attack(u16),
    Errors,
    Bots,
    Time(i64, i64),
    Unparsed,
    /// Any field of the format, the address or the body: numbers of the name and the value in `Store::fields`.
    /// Checked by the text, see `Test`.
    Field(u32, Op, u32),
}

impl Condition {
    pub fn is(column: Column, id: u32) -> Condition {
        Condition::Value(column, Op::Is, id)
    }

    #[inline]
    pub fn matches(&self, row: &Row) -> bool {
        let record = row.kind != Kind::Unparsed;
        match *self {
            Condition::Value(column, op, id) => record && op.holds(row.column(column), id),
            Condition::Measure(measure, op, than) => {
                let value = match measure {
                    Measure::Status => Some(row.status as u64).filter(|v| *v > 0),
                    Measure::Class => Some(row.status as u64 / 100).filter(|v| *v > 0),
                    Measure::Size => Some(row.size).filter(|v| *v != NO_SIZE),
                    Measure::Duration => {
                        Some(row.duration).filter(|v| *v != NO_DURATION).map(micros)
                    }
                };
                record && value.map_or(op == Op::Not, |value| op.holds(value, than))
            }
            Condition::Method(op, method) => {
                row.kind == Kind::Request && op.holds(row.verb, method)
            }
            // no level: this is not "lower than any"
            Condition::Level(op, level) => {
                row.kind == Kind::Message
                    && (row.verb > 0 || matches!(op, Op::Is | Op::Not))
                    && op.holds(row.verb, level)
            }
            Condition::Attack(bits) => row.flags & bits != 0,
            Condition::Errors => row.is_error(),
            Condition::Bots => row.bot != 0,
            Condition::Time(from, to) => row.time != NO_TIME && (from..to).contains(&row.time),
            Condition::Unparsed => !record,
            Condition::Field(..) => true,
        }
    }

    /// A check by the text of the record, if the record itself does not have this field.
    pub fn test(&self, store: &Store) -> Option<Test> {
        let Condition::Field(field, op, value) = *self else {
            return None;
        };
        let value = store.fields.get(value).to_vec();
        let text = String::from_utf8_lossy(&value).into_owned();
        Some(Test {
            field: String::from_utf8_lossy(store.fields.get(field)).into_owned(),
            part: (op == Op::Contains).then(|| Finder::new(&text)).flatten(),
            number: text.trim().parse().ok(),
            op,
            value,
        })
    }
}

/// A condition on a field that `Row` does not have.
pub struct Test {
    field: String,
    op: Op,
    /// Empty: the record has no such field.
    value: Vec<u8>,
    part: Option<Finder>,
    number: Option<f64>,
}

impl Test {
    pub fn suits(
        &self,
        reader: &Reader,
        record: &Record,
        clock: &mut Clock,
        value: &mut Vec<u8>,
    ) -> bool {
        if let Some(part) = &self.part {
            let mut found = false;
            reader.fields(record, Some(&self.field), clock, &mut |_, value| {
                found |= part.is_match(value)
            });
            return found;
        }
        first(reader, record, &self.field, clock, value);
        // the address is decoded on the screen, and people write it the same way
        let same = || {
            *value == self.value
                || self.field.eq_ignore_ascii_case("url") && url(value).as_bytes() == self.value
        };
        match self.op {
            Op::Is => same(),
            Op::Not => !same(),
            op => std::str::from_utf8(value)
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .zip(self.number)
                .is_some_and(|(value, than)| op.holds(value, than)),
        }
    }
}

/// The value of a field; if the name occurs several times, the first one. Empty: there is no field.
pub fn first(reader: &Reader, record: &Record, field: &str, clock: &mut Clock, out: &mut Vec<u8>) {
    out.clear();
    reader.fields(record, Some(field), clock, &mut |_, value| {
        if out.is_empty() && !is_none(value) {
            out.extend_from_slice(value);
        }
    });
}

pub const HOW: &str =
    "FIELD = VALUE, also !=, >, >=, <, <=, contains; or one word: error, bot, attack, unrecognised";

/// Reads a condition: `status >= 500`, `apikey = KEY`, `arg.page = 2`, `error`.
pub fn parse(text: &str, store: &mut Store, config: &Config) -> Result<Condition> {
    let text = text.trim();
    let sign = OPS
        .iter()
        .enumerate()
        .filter_map(|(rank, (sign, op))| text.find(sign).map(|at| (at, rank, *sign, *op)))
        .min_by_key(|(at, rank, ..)| (*at, *rank));
    let Some((at, _, sign, op)) = sign else {
        return Ok(match text.to_ascii_lowercase().trim_end_matches('s') {
            "error" => Condition::Errors,
            "bot" => Condition::Bots,
            "attack" => Condition::Attack(ATTACKS),
            "unrecognised" => Condition::Unparsed,
            _ => bail!("«{text}» is not a filter. Write {HOW}"),
        });
    };
    let value = text[at + sign.len()..].trim();
    ensure!(
        !value.is_empty(),
        "«{text}» has no value. Write {HOW}, or {NONE} for an empty one"
    );
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let value = if value == NONE { "" } else { value };
    let field = config.field(text[..at].trim());
    ensure!(!field.is_empty(), "Write {HOW}");
    known(&field.to_ascii_lowercase(), store)?;
    condition(field, op, value, store, config)
}

/// "The field equals the value" and other comparisons. If the records themselves have the field, the file is not read
/// for the check.
pub fn condition(
    field: &str,
    op: Op,
    value: &str,
    store: &mut Store,
    config: &Config,
) -> Result<Condition> {
    let name = field.to_ascii_lowercase();
    let equal = matches!(op, Op::Is | Op::Not);
    let [who, what] = store.columns();
    let name = match name.as_str() {
        "who" => who.name(),
        "what" => what.name(),
        _ => &name,
    };
    // in a log with records of both kinds the client of a message is not in a column
    let store_only = |kind: Kind| {
        let (own, other) = if kind == Kind::Request {
            (store.stats.requests, store.stats.messages)
        } else {
            (store.stats.messages, store.stats.requests)
        };
        own > 0 && other == 0
    };
    let column = match name {
        "bot" => Some(Column::Bot),
        "agent" => Some(Column::Agent),
        "host" => Some(Column::Host),
        "client" if store_only(Kind::Request) => Some(Column::Client),
        "url" if store_only(Kind::Request) => Some(Column::Url),
        "source" if store_only(Kind::Message) => Some(Column::Source),
        _ => None,
    };
    match (name, column) {
        ("time", _) => {
            bail!("Time is chosen on the chart or on the heat map: f filters by the selected bar")
        }
        ("bot", _) => {
            ensure!(equal, "bot can only be compared with = and !=");
            return Ok(Condition::Value(
                Column::Bot,
                op,
                store.names.bot(value.as_bytes()),
            ));
        }
        ("attack", _) => {
            let kinds: Vec<_> = config.checks.attacks.kinds().collect();
            let found = kinds
                .iter()
                .find(|(_, kind)| kind.eq_ignore_ascii_case(value))
                .filter(|_| op == Op::Is);
            let Some((bit, _)) = found else {
                bail!(
                    "Write attack = one of: {}",
                    kinds
                        .iter()
                        .map(|(_, kind)| *kind)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            return Ok(Condition::Attack(*bit));
        }
        ("status" | "size" | "duration", _) if op != Op::Contains && !value.is_empty() => {
            let found = match (name, value.as_bytes()) {
                ("status", [class @ b'1'..=b'9', b'x' | b'X', b'x' | b'X']) => {
                    Some((Measure::Class, (class - b'0') as u64))
                }
                ("status", _) => value.parse().ok().map(|v| (Measure::Status, v)),
                ("size", _) => amount(value, &SIZES, 1.0).map(|v| (Measure::Size, v)),
                // a fraction is seconds, a whole number is milliseconds: logs are read the same way
                _ => amount(value, &TIMES, if value.contains('.') { 1e6 } else { 1e3 })
                    .map(|v| (Measure::Duration, v)),
            };
            let Some((measure, than)) = found else {
                bail!(
                    "{name} is compared with {}",
                    match name {
                        "status" => "a number or 5xx",
                        "size" => "a number of bytes, or 10KB, 1.5MB",
                        _ => "500ms, 1.5s or 2m",
                    }
                )
            };
            return Ok(Condition::Measure(measure, op, than));
        }
        ("method", _)
            if equal
                && let Some(method) = METHODS
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(value))
                    .filter(|m| *m > 0) =>
        {
            return Ok(Condition::Method(op, method as u8));
        }
        ("level", _)
            if op != Op::Contains
                && store_only(Kind::Message)
                && let Some(level) = LEVELS
                    .iter()
                    .position(|(_, l)| l.eq_ignore_ascii_case(value)) =>
        {
            return Ok(Condition::Level(op, level as u8));
        }
        (_, Some(column)) if equal && !value.is_empty() => {
            let names = &mut store.names[column];
            let shown = |names: &super::names::Interner| {
                (1..names.len() as u32).find(|id| url(names.get(*id)) == value)
            };
            let id = names.find(value.as_bytes()).or_else(|| {
                if column == Column::Url {
                    shown(names)
                } else {
                    None
                }
            });
            return Ok(Condition::Value(
                column,
                op,
                id.unwrap_or_else(|| names.intern(value.as_bytes())),
            ));
        }
        _ => {}
    }
    Ok(Condition::Field(
        store.fields.intern(name.as_bytes()),
        op,
        store.fields.intern(value.as_bytes()),
    ))
}

const SIZES: [(&str, f64); 9] = [
    ("gb", 1073741824.0),
    ("mb", 1048576.0),
    ("kb", 1024.0),
    ("tb", 1099511627776.0),
    ("g", 1073741824.0),
    ("m", 1048576.0),
    ("k", 1024.0),
    ("t", 1099511627776.0),
    ("b", 1.0),
];
/// In microseconds.
const TIMES: [(&str, f64); 6] = [
    ("ms", 1e3),
    ("us", 1.0),
    ("µs", 1.0),
    ("s", 1e6),
    ("m", 6e7),
    ("h", 3.6e9),
];

/// `10KB`, `1.5 s`; a number without a unit is multiplied by `bare`.
fn amount(value: &str, units: &[(&str, f64)], bare: f64) -> Option<u64> {
    let value = value.to_lowercase();
    let (number, by) = units
        .iter()
        .find_map(|(unit, by)| value.strip_suffix(unit).map(|number| (number, *by)))
        .unwrap_or((&value, bare));
    number
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| (v * by).round() as u64)
}

/// An error if no record has such a field: otherwise a typo looks like "nothing found". ponytail: a rare field is
/// looked for through the whole log and holds the screen; a sample is looked at first.
pub fn known(field: &str, store: &Store) -> Result<()> {
    let inside = ["arg.", "body."]
        .iter()
        .any(|prefix| field.starts_with(prefix));
    let own = ["who", "what", "bot", "attack", "time", "size", "duration"].contains(&field)
        || crate::format::COMMON.contains(&field);
    let declared = own || store.reader().is_some_and(|reader| reader.has(field));
    if store.data.is_empty() || inside || declared {
        return Ok(());
    }
    let mut view = View::new(
        Query {
            want: Want::Names,
            ..Query::default()
        },
        store,
    );
    view.wait(store);
    let Groups { names, .. } = &view.groups;
    let names: Vec<_> = (1..names.len() as u32)
        .map(|id| String::from_utf8_lossy(names.get(id)).into_owned())
        .collect();
    if names.iter().any(|name| name.eq_ignore_ascii_case(field)) {
        return Ok(());
    }
    let close = close(
        field,
        names
            .iter()
            .map(String::as_str)
            .chain(["error", "bot", "attack"]),
    );
    bail!(
        "This log has no field «{field}»{}",
        if close.is_empty() {
            format!(
                ". It has {}",
                names
                    .iter()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            format!(", maybe {}", close.join(", "))
        }
    )
}

/// How the condition is shown: field, sign and value.
pub fn show(
    condition: &Condition,
    store: &Store,
    config: &Config,
    zone: &mut Zone,
) -> (String, &'static str, String) {
    let sign = |op: Op| {
        OPS.iter()
            .find(|(_, o)| *o == op)
            .map_or("=", |(sign, _)| sign.trim())
    };
    let (field, op, value) = match *condition {
        Condition::Value(column, op, id) => (
            column.name(),
            op,
            column_text(column, store.names[column].get(id)),
        ),
        Condition::Measure(measure, op, than) => match measure {
            Measure::Status => ("status", op, than.to_string()),
            Measure::Class => ("status", op, format!("{than}xx")),
            Measure::Size => ("size", op, crate::text::size(than)),
            Measure::Duration => (
                "duration",
                op,
                crate::text::duration(crate::format::meaning::pack(than)),
            ),
        },
        Condition::Method(op, method) => ("method", op, METHODS[method as usize].into()),
        Condition::Level(op, level) => ("level", op, LEVELS[level as usize].1.into()),
        Condition::Attack(ATTACKS) => ("attack", Op::Is, "any".into()),
        Condition::Attack(bits) => (
            "attack",
            Op::Is,
            config
                .checks
                .attacks
                .kinds()
                .filter(|(bit, _)| bits & bit != 0)
                .map(|(_, name)| name)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Condition::Errors => ("errors", Op::Is, YES.into()),
        Condition::Bots => ("bots", Op::Is, YES.into()),
        Condition::Unparsed => ("unrecognised", Op::Is, YES.into()),
        Condition::Time(from, to) => {
            let (a, b) = (date_time(from, zone), date_time(to, zone));
            // a common date is written once
            (
                "time",
                Op::Is,
                if a.get(..10) == b.get(..10) {
                    format!("{a} – {}", b.get(11..).unwrap_or_default())
                } else {
                    format!("{a} – {b}")
                },
            )
        }
        Condition::Field(field, op, value) => {
            let text = if value == 0 {
                NONE.into()
            } else {
                clean(store.fields.get(value))
            };
            return (clean(store.fields.get(field)), sign(op), text);
        }
    };
    (field.into(), sign(op), value)
}

/// The value of a condition that has only a name: `errors`.
pub const YES: &str = "yes";

/// This is how a missing value is shown.
pub const NONE: &str = "(none)";

/// The value of a column as the screen shows it.
pub fn column_text(column: Column, value: &[u8]) -> String {
    if column == Column::Url {
        url(value)
    } else {
        clean(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_read_and_shown() {
        let (mut store, config) = (Store::default(), Config::built_in());
        let mut zone = Zone::new(jiff::tz::TimeZone::UTC);
        for (text, want) in [
            ("status = 404", "status = 404"),
            ("status=5xx", "status = 5xx"),
            ("status != 200", "status != 200"),
            ("size >= 1.5MB", "size >= 1.5 MB"),
            ("duration > 500ms", "duration > 500 ms"),
            ("duration > 0.5", "duration > 500 ms"),
            ("duration > 250", "duration > 250 ms"),
            ("duration <= 2m", "duration <= 2m 00s"),
            ("method = post", "method = POST"),
            ("ip = 10.0.0.1", "client = 10.0.0.1"),
            ("UA contains Mobile Safari", "agent contains Mobile Safari"),
            ("bot = Googlebot", "bot = Googlebot"),
            ("attack = xss", "attack = XSS"),
            ("arg.q = a=b", "arg.q = a=b"),
            ("arg.q = \" x \"", "arg.q =  x "),
            ("arg.page >= 2", "arg.page >= 2"),
            ("body ~ {", "body contains {"),
            ("url = \"\"", "url = (none)"),
            ("arg.q = (none)", "arg.q = (none)"),
            ("errors", "errors = yes"),
        ] {
            let found = parse(text, &mut store, &config).map(|condition| {
                let (field, sign, value) = show(&condition, &store, &config, &mut zone);
                format!("{field} {sign} {value}")
            });
            assert_eq!(found.unwrap_or_else(|e| e.to_string()), want, "{text}");
        }
        for (text, want) in [
            ("hello", "is not a filter"),
            ("size > big", "10KB"),
            ("duration = soon", "500ms"),
            ("attack = none", "SQL injection"),
            ("bot > 1", "= and !="),
            ("time > 5", "chart"),
            ("= 5", "Write FIELD"),
            ("url = ", "has no value"),
            ("status !=", "has no value"),
        ] {
            let error = parse(text, &mut store, &config).unwrap_err().to_string();
            assert!(error.contains(want), "{text}: {error}");
        }
    }
}
