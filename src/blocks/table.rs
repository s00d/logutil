//! Lines of tables: what they are, in what order, which columns they have and what is written in each cell.

use super::Block;
use super::answers::Answers;
use super::list::{Item, List, Sort};
use super::page::{Asked, State};
use super::series::{Heat, Series, day_name, iso_week, local_range, monday, total};
use crate::checks::attacks::{Suspect, Threat};
use crate::checks::bots;
use crate::config::Config;
use crate::data::batch::BAD_REQUEST;
use crate::data::condition::{Condition, Measure, NONE, Op, column_text, condition, show};
use crate::data::keys::{Key, Keys};
use crate::data::row::{Column as Own, Kind, Row, SCANNER};
use crate::data::stats::{SLOW_US, Stats};
use crate::data::store::{Store, is_more};
use crate::format::meaning::{LEVELS, Level, NO_DURATION, Record, pack};
use crate::format::time::{Clock, Zone, date};
use crate::format::{Parsed, Reader, Scratch};
use crate::search::Finder;
use crate::text::{clean, date_time, duration, number, percent, short_time, size, url};
use serde::Deserialize;

/// A table holds no more lines: nobody can scroll through them anyway.
const MOST: usize = 10_000;

/// What the table is grouped by.
#[derive(Clone, PartialEq, Debug)]
pub enum By {
    Column(Own),
    /// 2xx, 3xx... or levels of messages.
    Class,
    /// Error codes, bad levels and unrecognised lines.
    Problem,
    Attack,
    Suspect,
    Time,
    Day,
    Week,
    /// Any other field: counted by the text of the records.
    Field(String),
    /// Names of the fields the log has besides the common ones.
    Fields,
}

impl By {
    pub fn new(name: &str, answers: &Answers) -> By {
        let name = answers.config.field(name);
        let [who, what] = answers.store.columns();
        match name.to_ascii_lowercase().as_str() {
            "who" => By::Column(who),
            "what" => By::Column(what),
            "class" => By::Class,
            "problem" => By::Problem,
            "attack" => By::Attack,
            "suspect" => By::Suspect,
            "time" => By::Time,
            "day" => By::Day,
            "week" => By::Week,
            "fields" => By::Fields,
            name => Own::ALL
                .into_iter()
                .find(|c| c.name() == name)
                // only a request has its own place for them, for a message they are read from its text
                .filter(|c| !answers.store.is_messages() || !matches!(c, Own::Client | Own::Url))
                .map_or_else(|| By::Field(name.into()), By::Column),
        }
    }

    pub fn is_time(&self) -> bool {
        matches!(self, By::Time | By::Day | By::Week)
    }

    /// The lines have all counters, not only the number.
    fn is_full(&self) -> bool {
        matches!(self, By::Column(_) | By::Field(_) | By::Fields)
    }

    /// How the first column and the whole table are called when there is no title.
    pub fn titles(&self) -> (String, String) {
        let both = |one: &str, many: &str| (one.to_string(), many.to_string());
        match self {
            By::Column(Own::Client) => both("Client", "Clients"),
            By::Column(Own::Url) => both("URL", "URLs"),
            By::Column(Own::Source) => both("Source", "Sources"),
            By::Column(Own::Template) => both("Message", "Messages"),
            By::Column(Own::Agent) => both("Agent", "Agents"),
            By::Column(Own::Host) => both("Host", "Hosts"),
            By::Column(Own::Bot) => both("Bot", "Bots"),
            By::Class => both("", "Outcomes"),
            By::Problem => both("Code", "Errors"),
            By::Attack => both("Attack", "Attacks"),
            By::Suspect => both("Client", "Suspicious clients"),
            By::Time => both("Time", "Timeline"),
            By::Day => both("Date", "Days"),
            By::Week => both("Week", "Weeks"),
            By::Field(name) => (name.clone(), format!("By {name}")),
            By::Fields => both("Field", "Fields"),
        }
    }

    /// Width of the first column: 0 is all free space. And the least it needs.
    fn width(&self) -> (u16, u16) {
        match self {
            By::Class => (6, 0),
            By::Problem => (9, 0),
            By::Suspect => (15, 0),
            By::Time => (19, 0),
            By::Day => (14, 0),
            By::Week => (17, 0),
            By::Column(Own::Template) => (0, 40),
            By::Column(Own::Source) => (0, 24),
            By::Column(Own::Url | Own::Bot) | By::Attack => (0, 0),
            _ => (0, 15),
        }
    }
}

/// A colour with a meaning; what it looks like is decided by the one who shows it.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Tone {
    #[default]
    Text,
    Dim,
    Accent,
    Good,
    Moved,
    Warn,
    Bad,
    /// A share of the largest, from 0 to 1.
    Heat(f32),
}

impl Tone {
    pub fn status(status: u16) -> Tone {
        match status / 100 {
            2 => Tone::Good,
            3 => Tone::Moved,
            4 => Tone::Warn,
            5.. => Tone::Bad,
            _ => Tone::Dim,
        }
    }

    pub fn level(level: u8) -> Tone {
        match level {
            0..=2 => Tone::Dim,
            3 => Tone::Good,
            4 => Tone::Moved,
            5 => Tone::Warn,
            _ => Tone::Bad,
        }
    }

    /// The share of errors: unnoticeable, noticeable, large.
    pub fn errors(part: u64, whole: u64) -> Tone {
        match ratio(part, whole) {
            share if share >= 0.2 => Tone::Bad,
            share if share >= 0.02 => Tone::Warn,
            _ => Tone::Dim,
        }
    }
}

fn ratio(value: u64, most: u64) -> f64 {
    value as f64 / most.max(1) as f64
}

#[derive(Default, Clone)]
pub struct Cell {
    pub text: String,
    pub tone: Tone,
    /// Addresses are cut in the middle: the beginning and the end matter more.
    pub middle: bool,
    /// A bar instead of text, a share from 0 to 1.
    pub bar: Option<f64>,
    /// Highlighted parts of the text, in bytes.
    pub marks: Vec<(usize, usize)>,
}

impl Cell {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Cell {
            text: text.into(),
            tone,
            ..Cell::default()
        }
    }

    pub fn middle(mut self) -> Self {
        self.middle = true;
        self
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    Name,
    Count,
    /// A bar: a share of the largest.
    Share,
    /// A share of everything, in per cent.
    Part,
    /// The share of errors.
    Errors,
    /// How many errors.
    Failed,
    Rate,
    Traffic,
    Average,
    Slowest,
    /// The sum of durations: what takes the most time of all.
    Total,
    Last,
    Meaning,
    Kind,
    Threat,
    Why,
    Time,
    Who,
    Method,
    State,
    What,
    Size,
    Duration,
}

pub struct Column {
    pub field: Field,
    pub title: String,
    /// 0: takes all free space.
    pub width: u16,
    /// A column over the whole width needs at least this much; 0: whatever is left.
    pub least: u16,
    pub right: bool,
    /// Columns with a big number disappear first when there is little space.
    pub priority: u8,
    pub sort: Option<Sort>,
}

impl Column {
    pub fn new(field: Field, title: &str, width: u16, priority: u8) -> Column {
        Column {
            field,
            title: title.into(),
            width,
            least: 0,
            right: false,
            priority,
            sort: None,
        }
    }

    pub fn right(mut self) -> Column {
        self.right = true;
        self
    }

    fn by(mut self, sort: Sort) -> Column {
        self.sort = Some(sort);
        self
    }

    fn of(field: Field, by: &By, messages: bool) -> Column {
        let new = |title, width, priority| Column::new(field, title, width, priority);
        let kind =
            |request: &'static str, message: &'static str| if messages { message } else { request };
        match field {
            Field::Name => {
                let (width, least) = by.width();
                Column {
                    least,
                    ..new(&by.titles().0, width, 0)
                }
                .by(Sort::Name)
            }
            Field::Count => new(kind("Requests", "Records"), 10, 0)
                .right()
                .by(Sort::Count),
            Field::Share if by.is_full() => new("Share", 10, 4),
            Field::Share => new("", 0, 0),
            Field::Part => new("Share", 7, 1).right(),
            Field::Errors => new("Errors", 8, 2).right().by(Sort::Errors),
            Field::Failed => new("Errors", 8, 1).right().by(Sort::Errors),
            Field::Rate => new("Rate", 7, 2).right(),
            Field::Traffic => new("Traffic", 9, 3).right().by(Sort::Traffic),
            Field::Average => new("Average", 9, 5).right().by(Sort::Average),
            Field::Slowest => new("Slowest", 9, 1).right().by(Sort::Slowest),
            Field::Total => new("Total", 9, 2).right().by(Sort::Total),
            Field::Last => new("Last seen", 14, 6).by(Sort::Last),
            Field::Meaning => new("Meaning", 0, 0),
            Field::Kind => new("Kind", 10, 2),
            Field::Threat => new("Threat", 6, 0),
            Field::Why => new("Why", 0, 0),
            Field::Time => new("Time", 14, 2),
            Field::Who => new(kind("Client", "Source"), if messages { 20 } else { 15 }, 3),
            Field::Method => new("Method", 7, 4),
            Field::State => new(kind("Status", "Level"), 6, 1),
            Field::What => Column {
                least: if messages { 40 } else { 0 },
                ..new(kind("URL", "Message"), 0, 0)
            },
            Field::Size => new("Size", 9, 6).right(),
            Field::Duration => new("Duration", 9, 5).right(),
        }
    }
}

/// Columns of the block. What the log does not have takes no space. `stats` of the whole log: it decides which
/// columns are needed, not what is selected now.
pub fn columns(block: &Block, by: Option<&By>, stats: &Stats) -> Vec<Column> {
    use Field::*;
    let messages = stats.messages > stats.requests;
    let usual: &[Field] = match by {
        None => &[Time, Who, Method, State, What, Size, Duration],
        Some(by) if by.is_full() => &[Name, Count, Share, Errors, Traffic, Average, Last],
        Some(_) => &[Name, Share, Count],
    };
    let has = |field: &Field| match field {
        Method => stats.requests > 0,
        Size | Traffic => stats.sizes > 0,
        Duration | Average | Slowest | Total => stats.durations.count > 0,
        _ => true,
    };
    let rows = By::Field(String::new());
    let by = by.unwrap_or(&rows);
    let fields = if block.columns.is_empty() {
        usual
    } else {
        &block.columns
    };
    let mut found: Vec<Column> = fields
        .iter()
        .filter(|f| has(f))
        .map(|field| Column::of(*field, by, messages))
        .collect();
    for column in &mut found {
        if !by.is_full() {
            column.sort = None;
        }
        // what the table is sorted by is always visible
        if column.sort == Some(block.sort)
            || column.field == Duration && block.sort == Sort::Duration
        {
            column.priority = 0;
        }
    }
    found
}

#[derive(Clone, Copy)]
pub struct Line {
    pub item: Item,
    pub key: Key,
}

#[derive(Default)]
pub struct Table {
    pub lines: Vec<Line>,
    /// How many different values in all and how many records fitted into none.
    pub all: u64,
    pub other: u64,
    /// The share is counted from this number of records.
    pub whole: u64,
    /// The largest number: bars are compared with it.
    pub most: u64,
    pub series: Series,
    pub heat: Heat,
    pub suspects: Vec<Suspect>,
}

fn weight(sort: Sort) -> impl Fn(&Key) -> u64 {
    move |key| match sort {
        Sort::Count | Sort::Duration => key.count,
        Sort::Errors => key.errors,
        Sort::Traffic => key.bytes,
        Sort::Average => key.average().map_or(0, |v| v as u64 + 1),
        Sort::Slowest => {
            if key.durations > 0 {
                key.duration_max as u64 + 1
            } else {
                0
            }
        }
        // what has no duration goes below, by number
        Sort::Total if key.durations > 0 => key.duration_sum.saturating_add(1 << 40),
        Sort::Total => key.count,
        Sort::Last => key.last.max(0) as u64,
        Sort::Name => 1,
    }
}

impl Table {
    /// `width`, `zoom`: how many bars the chart has and its scale.
    pub fn new(
        by: Option<&By>,
        list: &List,
        asked: &Asked,
        answers: &mut Answers,
        width: usize,
        zoom: i32,
    ) -> Table {
        let mut zone = answers.zone.clone();
        let stats = asked.stats(answers);
        let mut table = Table {
            whole: stats.records()
                + if by == Some(&By::Problem) {
                    stats.unparsed
                } else {
                    0
                },
            ..Table::default()
        };
        let find = list.find.to_lowercase();
        let top = answers.top.unwrap_or(MOST);
        // the common fields are left out of the list of fields later
        let limit = if find.is_empty() && by != Some(&By::Fields) {
            top
        } else {
            MOST
        };
        let pick = |keys: &Keys,
                    names: &crate::data::names::Interner,
                    shown: &(dyn Fn(u32) -> String + Sync)| {
            let suits = |id| find.is_empty() || shown(id).to_lowercase().contains(&find);
            let ids = if list.sort == Sort::Name {
                keys.by_name(names, limit, suits)
            } else {
                keys.sorted(limit, weight(list.sort), suits)
            };
            ids.into_iter()
                .map(|id| (id, keys.get(id)))
                .collect::<Vec<_>>()
        };
        let counted = |condition, count| Line {
            item: Item::Group(condition),
            key: Key {
                count,
                ..Key::default()
            },
        };
        table.lines = match by {
            None => stats
                .slowest()
                .into_iter()
                .map(|index| Line {
                    item: Item::Row(index),
                    key: Key::default(),
                })
                .collect(),
            Some(By::Column(column)) => {
                let (keys, names) = (&stats[*column], &answers.store.names[*column]);
                table.all = keys.unique();
                pick(keys, names, &|id| column_text(*column, names.get(id)))
                    .into_iter()
                    .map(|(id, key)| Line {
                        item: Item::Group(Condition::is(*column, id)),
                        key,
                    })
                    .collect()
            }
            Some(By::Field(field)) => {
                let Some(groups) = asked.view(answers).map(|view| &view.groups) else {
                    return table;
                };
                (table.all, table.other) = (groups.count(), groups.other);
                table.whole =
                    groups.keys.iter().map(|(_, key)| key.count).sum::<u64>() + groups.other;
                let found = pick(&groups.keys, &groups.names, &|id| {
                    if id == 0 {
                        NONE.into()
                    } else {
                        clean(groups.names.get(id))
                    }
                });
                let found: Vec<_> = found
                    .into_iter()
                    .map(|(id, key)| (groups.names.get(id).to_vec(), key))
                    .collect();
                let config = answers.config.clone();
                found
                    .into_iter()
                    .map(|(value, key)| Line {
                        item: Item::Group(equal(field, &value, &mut answers.store, &config)),
                        key,
                    })
                    .collect()
            }
            Some(By::Fields) => {
                let Some(groups) = asked.view(answers).map(|view| &view.groups) else {
                    return table;
                };
                let name = |id| String::from_utf8_lossy(groups.names.get(id)).into_owned();
                // every record has some field
                table.whole = groups
                    .keys
                    .iter()
                    .map(|(_, key)| key.count)
                    .max()
                    .unwrap_or(0);
                table.all = groups
                    .keys
                    .iter()
                    .filter(|(id, _)| is_more(&name(*id)))
                    .count() as u64;
                let mut found: Vec<_> = pick(&groups.keys, &groups.names, &name)
                    .into_iter()
                    .map(|(id, key)| (name(id), key))
                    .filter(|(name, _)| is_more(name))
                    .collect();
                if list.sort == Sort::Count {
                    // what the program knows nothing about comes first
                    found.sort_by_cached_key(|(name, _)| answers.describes(name));
                }
                found.truncate(top);
                found
                    .into_iter()
                    .map(|(name, key)| Line {
                        item: Item::Group(Condition::Field(
                            answers.store.fields.intern(name.as_bytes()),
                            Op::Not,
                            0,
                        )),
                        key,
                    })
                    .collect()
            }
            Some(By::Class) if stats.messages > stats.requests => (0..8)
                .rev()
                .map(|level| {
                    counted(
                        Condition::Level(Op::Is, level),
                        stats.levels[level as usize],
                    )
                })
                .collect(),
            Some(By::Class) => {
                let known = [2, 3, 4, 5, 1].map(|class| {
                    counted(
                        Condition::Measure(Measure::Class, Op::Is, class),
                        stats.status_class(class as usize),
                    )
                });
                let none = stats.requests - stats.with_status.min(stats.requests);
                let status = answers.store.fields.intern(b"status");
                known
                    .into_iter()
                    .chain([counted(Condition::Field(status, Op::Is, 0), none)])
                    .collect()
            }
            Some(By::Problem) => {
                let codes = (400..stats.statuses.len()).map(|code| {
                    counted(
                        Condition::Measure(Measure::Status, Op::Is, code as u64),
                        stats.statuses[code],
                    )
                });
                let levels = (Level::Warn as u8..=Level::Fatal as u8).map(|level| {
                    counted(
                        Condition::Level(Op::Is, level),
                        stats.levels[level as usize],
                    )
                });
                let mut all: Vec<Line> = codes
                    .chain(levels)
                    .chain([counted(Condition::Unparsed, stats.unparsed)])
                    .collect();
                all.sort_by_key(|line| std::cmp::Reverse(line.key.count));
                all
            }
            Some(By::Attack) => {
                let mut all: Vec<Line> = answers
                    .config
                    .checks
                    .attacks
                    .kinds()
                    .map(|(bit, _)| {
                        counted(
                            Condition::Attack(bit),
                            stats.attacks[bit.trailing_zeros() as usize],
                        )
                    })
                    .collect();
                // scanners are usually the most frequent, but what they tried matters more
                all.sort_by_key(|line| {
                    (
                        line.item == Item::Group(Condition::Attack(SCANNER)),
                        std::cmp::Reverse(line.key.count),
                    )
                });
                all
            }
            Some(By::Suspect) => {
                let clients = &stats[Own::Client];
                table.suspects = answers.config.checks.attacks.suspects(clients);
                table
                    .suspects
                    .iter()
                    .map(|s| Line {
                        item: Item::Group(Condition::is(Own::Client, s.client)),
                        key: clients.get(s.client),
                    })
                    .collect()
            }
            Some(By::Time) => {
                table.series = Series::new(stats, width, zoom, &mut zone);
                table
                    .series
                    .values
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(at, value)| moment(table.series.range(at), value))
                    .collect()
            }
            Some(By::Day | By::Week) => {
                table.heat = Heat::new(stats, &mut zone);
                let day = |day: i64, length: i64, value: &_, zone: &mut Zone| {
                    moment(
                        local_range(day * 86_400, (day + length) * 86_400, zone),
                        value,
                    )
                };
                if by == Some(&By::Day) {
                    table
                        .heat
                        .days
                        .iter()
                        .map(|(at, hours)| day(*at, 1, &total(hours), &mut zone))
                        .collect()
                } else {
                    table
                        .heat
                        .weeks
                        .iter()
                        .map(|(at, value)| day(*at, 7, value, &mut zone))
                        .collect()
                }
            }
        };
        if let Some(by) = by.filter(|by| !by.is_full()) {
            // days and bars may be empty, the rest is not shown without records
            let class = |line: &Line| {
                matches!(
                    line.item,
                    Item::Group(
                        Condition::Measure(Measure::Class, _, 2..) | Condition::Level(_, 3 | 5 | 6)
                    )
                ) && *by == By::Class
            };
            table
                .lines
                .retain(|line| by.is_time() || line.key.count > 0 || class(line));
            if !find.is_empty() {
                table.lines.retain(|line| {
                    title(by, &line.item, answers, &mut zone)
                        .to_lowercase()
                        .contains(&find)
                });
            }
            table.all = table.lines.len() as u64;
        }
        table.most = table
            .lines
            .iter()
            .map(|line| line.key.count)
            .max()
            .unwrap_or(1);
        table
    }
}

fn moment(range: Condition, value: &crate::data::stats::Second) -> Line {
    Line {
        item: Item::Group(range),
        key: Key {
            count: value.count,
            errors: value.errors,
            bytes: value.bytes,
            ..Key::default()
        },
    }
}

/// The condition "the field equals this value". The value may be other than text.
pub fn equal(field: &str, value: &[u8], store: &mut Store, config: &Config) -> Condition {
    let known = std::str::from_utf8(value)
        .ok()
        .and_then(|value| condition(field, Op::Is, value, store, config).ok());
    known.unwrap_or_else(|| {
        Condition::Field(
            store.fields.intern(field.as_bytes()),
            Op::Is,
            store.fields.intern(value),
        )
    })
}

/// What the line is called in the first column.
fn title(by: &By, item: &Item, answers: &Answers, zone: &mut Zone) -> String {
    let Item::Group(condition) = item else {
        return String::new();
    };
    match (by, condition) {
        (By::Time, Condition::Time(from, _)) => date_time(*from, zone),
        (By::Day | By::Week, Condition::Time(from, _)) => {
            let day = zone.local(from.div_euclid(1000)).div_euclid(86_400);
            if *by == By::Day {
                return day_name(day);
            }
            let ((year, week), (_, month, date)) = (iso_week(monday(day)), date(monday(day)));
            format!("{year}-W{week:02}, {month:02}-{date:02}")
        }
        (_, Condition::Unparsed) => "unparsed".into(),
        (By::Fields, condition) => show(condition, &answers.store, &answers.config, zone).0,
        _ => show(condition, &answers.store, &answers.config, zone).2,
    }
}

/// A parsed record and what it was parsed with: all its fields are taken from here, see `Reader::fields`.
pub struct Parts<'a> {
    pub record: &'a Record<'a>,
    pub reader: &'a Reader,
    pub clock: &'a mut Clock,
}

/// Text of a record read from the file and its parsing: with the same format and clock as when counting.
pub fn with_record<T>(
    store: &Store,
    row: &Row,
    zone: &Zone,
    scratch: &mut Scratch,
    limit: usize,
    use_it: impl FnOnce(&[u8], Option<Parts>) -> T,
) -> Option<T> {
    let raw = store.data.text(row, limit)?;
    let source = store.data.locate(row.offset).map(|(source, _)| source);
    let Some((source, reader)) = source
        .and_then(|s| Some((s, s.reader.as_ref()?)))
        .filter(|_| row.kind != Kind::Unparsed)
    else {
        return Some(use_it(&raw, None));
    };
    let line = reader.logical(&raw);
    let mut clock = source.clock(zone.clone());
    let parsed = match reader.read(&line, scratch, &mut clock) {
        Parsed::Record(record) => Some(record),
        _ => None,
    };
    Some(use_it(
        &raw,
        parsed.as_ref().map(|record| Parts {
            record,
            reader,
            clock: &mut clock,
        }),
    ))
}

/// Cells of one block; called only for visible lines.
pub struct Cells<'a> {
    answers: &'a Answers,
    state: &'a State,
    zone: Zone,
    scratch: Scratch,
    search: Option<Finder>,
    /// Highlight the signs of attacks.
    evidence: bool,
    /// A longer record is not read.
    limit: usize,
}

impl<'a> Cells<'a> {
    pub fn new(answers: &'a Answers, state: &'a State, limit: usize) -> Self {
        let evidence = state.asked.query().is_some_and(|q| {
            q.conditions
                .iter()
                .any(|c| matches!(c, Condition::Attack(_)))
        });
        let search = Finder::new(&clean(state.list.find.as_bytes()));
        Cells {
            answers,
            state,
            zone: answers.zone.clone(),
            scratch: Scratch::default(),
            search,
            evidence,
            limit,
        }
    }

    pub fn line(&mut self, columns: &[Column], at: usize) -> Option<Vec<Cell>> {
        let line = match &self.state.by {
            None if self.state.list.sort != Sort::Duration => Line {
                item: Item::Row(self.state.asked.rows(self.answers).at(at)?),
                key: Key::default(),
            },
            _ => *self.state.table.lines.get(at)?,
        };
        Some(match line.item {
            Item::Row(index) => self.record(columns, index),
            _ => columns
                .iter()
                .map(|column| self.group(column.field, &line))
                .collect(),
        })
    }

    fn group(&mut self, field: Field, line: &Line) -> Cell {
        let Line {
            item: Item::Group(condition),
            key,
        } = line
        else {
            return Cell::default();
        };
        let Some(by) = &self.state.by else {
            return Cell::default();
        };
        let whole = self.state.table.whole;
        let known = |value: Option<u32>| value.map_or("—".into(), duration);
        let config = &self.answers.config;
        let tone = match condition {
            Condition::Measure(Measure::Class, _, class) => Tone::status(*class as u16 * 100),
            Condition::Measure(Measure::Status, _, status) => Tone::status(*status as u16),
            Condition::Level(_, level) => Tone::level(*level),
            Condition::Attack(SCANNER) | Condition::Unparsed => Tone::Dim,
            Condition::Attack(_) => Tone::Bad,
            _ => Tone::Text,
        };
        let suspect = || {
            self.state
                .table
                .suspects
                .iter()
                .find(|s| Condition::is(Own::Client, s.client) == *condition)
        };
        match field {
            // the end of a message changes more often than its beginning matters: the end is cut
            Field::Name => Cell {
                middle: *by != By::Column(Own::Template),
                ..Cell::new(title(by, &line.item, self.answers, &mut self.zone), tone)
            },
            Field::Count => Cell::new(number(key.count), Tone::Text),
            Field::Share => {
                let share = ratio(key.count, self.state.table.most);
                let tone = match by {
                    By::Day | By::Week => Tone::Heat(share as f32),
                    By::Class => tone,
                    _ => Tone::Accent,
                };
                Cell {
                    bar: Some(if *by == By::Class {
                        ratio(key.count, whole)
                    } else {
                        share
                    }),
                    ..Cell::new(percent(key.count, whole), tone)
                }
            }
            Field::Part => Cell::new(
                percent(key.count, whole),
                if *by == By::Class { tone } else { Tone::Dim },
            ),
            Field::Errors => Cell::new(
                if key.errors == 0 {
                    "0".into()
                } else {
                    percent(key.errors, key.count)
                },
                Tone::errors(key.errors, key.count),
            ),
            Field::Failed => Cell::new(
                number(key.errors),
                if by.is_full() {
                    Tone::Bad
                } else {
                    Tone::errors(key.errors, key.count)
                },
            ),
            Field::Rate => Cell::new(
                percent(key.errors, key.count),
                Tone::errors(key.errors, key.count),
            ),
            Field::Traffic => Cell::new(size(key.bytes), Tone::Text),
            Field::Average => Cell::new(known(key.average()), Tone::Text),
            Field::Slowest => Cell::new(
                known((key.durations > 0).then_some(key.duration_max)),
                Tone::Text,
            ),
            Field::Total => Cell::new(
                known((key.durations > 0).then(|| pack(key.duration_sum))),
                Tone::Text,
            ),
            Field::Last => Cell::new(short_time(key.last, &mut self.zone), Tone::Dim),
            Field::Meaning => Cell::new(
                match condition {
                    Condition::Measure(_, _, code) => config.reason(*code as u16),
                    Condition::Level(_, level) => match level {
                        5 => "Warnings",
                        6 => "Errors",
                        _ => "Fatal errors",
                    },
                    _ => "Lines that fit no format",
                },
                Tone::Text,
            ),
            Field::Kind => {
                let Condition::Value(column, _, id) = condition else {
                    return Cell::default();
                };
                let kind = config
                    .checks
                    .bots
                    .kind(self.answers.store.names[*column].get(*id));
                Cell::new(
                    kind,
                    if kind.eq_ignore_ascii_case(bots::SCANNER) {
                        Tone::Bad
                    } else {
                        Tone::Dim
                    },
                )
            }
            Field::Threat => match suspect().map(|s| s.threat) {
                Some(Threat::High) => Cell::new("HIGH", Tone::Bad),
                Some(Threat::Medium) => Cell::new("MEDIUM", Tone::Warn),
                Some(Threat::Low) => Cell::new("LOW", Tone::Moved),
                None => Cell::default(),
            },
            Field::Why => Cell::new(
                suspect().map_or(String::new(), |s| s.reasons.join(", ")),
                Tone::Text,
            ),
            Field::Time
            | Field::Who
            | Field::Method
            | Field::State
            | Field::What
            | Field::Size
            | Field::Duration => Cell::default(),
        }
    }

    fn record(&mut self, columns: &[Column], index: u32) -> Vec<Cell> {
        let store = &self.answers.store;
        let row = store.data.row(index);
        columns
            .iter()
            .map(|column| match column.field {
                Field::What => self.what(&row),
                field => row_cell(store, &row, field, &mut self.zone),
            })
            .collect()
    }

    /// An address with parameters or a message: read from the file.
    fn what(&mut self, row: &Row) -> Cell {
        let names = &self.answers.store.names;
        // a long line is cut before parsing, so only ordinary ones have the full address
        let read = what(
            &self.answers.store,
            row,
            &self.zone,
            &mut self.scratch,
            self.limit,
        );
        let lost = read.is_none();
        let mut text = read
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| match row.kind {
                Kind::Request => url(names[Own::Url].get(row.what)),
                Kind::Message => clean(names[Own::Template].get(row.what)),
                Kind::Unparsed => "(this line is no longer in the file)".into(),
            });
        if text.is_empty() && row.kind == Kind::Request {
            text = String::from_utf8_lossy(BAD_REQUEST).into_owned();
        }
        // only whole letters are highlighted
        let whole = |found: &mut dyn Iterator<Item = (usize, usize)>, text: &str| {
            found
                .filter(|(a, b)| a < b && text.is_char_boundary(*a) && text.is_char_boundary(*b))
                .collect()
        };
        let marks: Vec<(usize, usize)> = if let Some(search) = &self.search {
            whole(&mut search.all(text.as_bytes()), &text)
        } else if self.evidence {
            // encoded text is shown decoded, otherwise there is nothing to highlight
            let mut decoded = Vec::new();
            crate::format::percent_decode(text.as_bytes(), &mut decoded);
            text = clean(&decoded);
            whole(
                &mut self
                    .answers
                    .config
                    .checks
                    .evidence(text.as_bytes())
                    .into_iter(),
                &text,
            )
        } else {
            Vec::new()
        };
        let tone = if lost || row.kind == Kind::Unparsed {
            Tone::Dim
        } else {
            Tone::Text
        };
        Cell {
            middle: row.kind == Kind::Request && marks.is_empty(),
            marks,
            ..Cell::new(text, tone)
        }
    }
}

/// What the record is about: the address with its parameters or the message. `None`: this text is no longer in the
/// file.
pub fn what(
    store: &Store,
    row: &Row,
    zone: &Zone,
    scratch: &mut Scratch,
    limit: usize,
) -> Option<String> {
    with_record(store, row, zone, scratch, limit, |raw, parts| {
        match parts.map(|p| p.record) {
            Some(record) if row.kind == Kind::Request && record.query.is_empty() => {
                url(&record.target)
            }
            Some(record) if row.kind == Kind::Request => {
                format!("{}?{}", url(&record.target), url(&record.query))
            }
            Some(record) => clean(&record.message),
            None if row.kind == Kind::Unparsed => clean(raw),
            None => String::new(),
        }
    })
}

/// What is known about the record without reading the file.
pub fn row_cell(store: &Store, row: &Row, field: Field, zone: &mut Zone) -> Cell {
    let level = if row.kind == Kind::Message {
        row.verb & 7
    } else {
        0
    };
    match field {
        Field::Time => Cell::new(short_time(row.time, zone), Tone::Dim),
        Field::Who if row.kind == Kind::Unparsed => Cell::default(),
        Field::Who => Cell::new(
            clean(store.names[row.kind.columns()[0]].get(row.who)),
            Tone::Text,
        )
        .middle(),
        Field::Method => Cell::new(row.method(), Tone::Dim),
        Field::State if row.status != 0 => {
            Cell::new(row.status.to_string(), Tone::status(row.status))
        }
        Field::State if row.kind == Kind::Unparsed => Cell::new("?", Tone::Dim),
        Field::State => Cell::new(LEVELS[level as usize].1, Tone::level(level)),
        Field::Size => Cell::new(size(row.size), Tone::Dim),
        Field::Duration => Cell::new(
            duration(row.duration),
            if row.duration != NO_DURATION && row.duration > SLOW_US {
                Tone::Warn
            } else {
                Tone::Text
            },
        ),
        _ => Cell::default(),
    }
}
