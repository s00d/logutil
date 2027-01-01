//! A page: a tab or the details window. Remembers what is selected on it and knows what each block asks for.

use super::answers::{Answers, Rows};
use super::list::{Item, List, Sort};
use super::series::{Heat, Series, local_range};
use super::table::{By, Table};
use super::{Show, Tab, fill};
use crate::checks::attacks::BRUTE_FORCE;
use crate::data::condition::{Condition, parse, show};
use crate::data::row::{ATTACKS, Column, LOGIN};
use crate::data::stats::Stats;
use crate::data::view::{Query, View, Want};
use crate::text::{count, number, percent, span};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Numbers that change more often cannot be read.
pub const REFRESH: Duration = Duration::from_millis(250);

/// A question and the answer to it that is visible now: while the new one is being counted the screen does not blink
/// empty.
#[derive(Default)]
pub struct Asked {
    next: Option<Query>,
    shown: Option<Query>,
}

impl Asked {
    /// Keeps the answer from being forgotten while a window covers it.
    pub fn keep(&self, answers: &mut Answers) {
        [&self.next, &self.shown]
            .into_iter()
            .flatten()
            .for_each(|query| {
                answers.ask(query);
            });
    }

    pub fn set(&mut self, query: Query, answers: &mut Answers) {
        if answers.ask(&query) {
            self.shown = Some(query.clone());
        } else if let Some(shown) = self
            .shown
            .as_ref()
            .filter(|shown| answers.view(shown).is_some())
        {
            answers.ask(&shown.clone());
        }
        self.next = Some(query);
    }

    pub fn query(&self) -> Option<&Query> {
        self.shown.as_ref()
    }

    pub fn stats<'a>(&self, answers: &'a Answers) -> &'a Stats {
        self.shown
            .as_ref()
            .map_or(answers.nothing(), |query| answers.stats(query))
    }

    pub fn rows<'a>(&self, answers: &'a Answers) -> Rows<'a> {
        self.shown
            .as_ref()
            .map_or(Rows::All(0), |query| answers.rows(query))
    }

    pub fn view<'a>(&self, answers: &'a Answers) -> Option<&'a View> {
        answers.view(self.shown.as_ref()?)
    }

    /// The screen already shows what was asked for, all of it.
    pub fn is_ready(&self, answers: &Answers) -> bool {
        self.next == self.shown
            && self
                .shown
                .as_ref()
                .is_none_or(|query| answers.is_ready(query))
    }
}

/// A block of the page: its selection and the table built for it.
#[derive(Default)]
pub struct State {
    pub list: List,
    pub asked: Asked,
    /// `None` for records.
    pub by: Option<By>,
    pub table: Table,
    /// The field chosen with the b key.
    pub regroup: Option<String>,
    /// What the block did not understand in its description.
    pub error: Option<String>,
    condition: Option<Condition>,
    built: Option<(Key, u64)>,
}

/// What the table is built from, besides the data itself.
#[derive(PartialEq)]
struct Key {
    query: Option<Query>,
    ready: bool,
    by: Option<By>,
    sort: Sort,
    find: String,
    width: usize,
    zoom: i32,
    generation: u64,
}

pub struct Page {
    pub tab: Arc<Tab>,
    /// This is added to the common filter: what the details window is about.
    pub conditions: Vec<Condition>,
    pub states: Vec<State>,
    /// Number of the block the keys move in.
    pub focus: usize,
    /// The block where something was selected last: the others follow it.
    lead: usize,
    /// All records of the page: for the numbers in the header and titles.
    pub whole: Asked,
    pub zoom: i32,
    /// The hour of the heatmap; until one is chosen, the hour of the last record.
    pub hour: Option<usize>,
    /// How many bars fit into the chart.
    pub width: usize,
    refreshed: Option<Instant>,
    /// The data is already newer than what is shown.
    stale: bool,
}

impl Page {
    /// `width`: how many bars the chart has.
    pub fn new(tab: Arc<Tab>, conditions: Vec<Condition>, width: usize) -> Page {
        let states: Vec<State> = tab
            .blocks
            .values()
            .map(|block| State {
                list: List {
                    sort: block.sort,
                    ..List::default()
                },
                ..State::default()
            })
            .collect();
        let focus = tab
            .blocks
            .values()
            .position(|block| block.is_active())
            .unwrap_or(0);
        Page {
            tab,
            conditions,
            states,
            focus,
            lead: focus,
            whole: Asked::default(),
            zoom: 0,
            hour: None,
            width,
            refreshed: None,
            stale: false,
        }
    }

    /// The blocks that have something to show in this log, in their order on the screen.
    pub fn blocks(&self, answers: &Answers) -> Vec<usize> {
        let names = self.tab.layout.names();
        names
            .into_iter()
            .filter_map(|name| self.tab.blocks.get_index_of(name))
            .filter(|at| self.exists(*at, answers))
            .collect()
    }

    /// Whether this log has anything for the page.
    pub fn suits(&self, answers: &Answers) -> bool {
        let needs = &self.tab.needs;
        (needs.is_empty() || needs.iter().any(|field| answers.store.has(field)))
            && !self.blocks(answers).is_empty()
    }

    /// What the table is grouped by now: the first of its fields the log has.
    fn field(&self, at: usize, answers: &Answers) -> Option<String> {
        if let Some(chosen) = &self.states[at].regroup {
            return Some(chosen.clone());
        }
        let has = |field: &String| match field.as_str() {
            "fields" if !answers.store.has_more() => None,
            "own" => answers.own().map(String::from),
            // the field selected in the list of fields
            "value" => match self.selected(self.parent(at)?, answers)? {
                Item::Group(Condition::Field(name, ..)) => {
                    Some(String::from_utf8_lossy(answers.store.fields.get(name)).into_owned())
                }
                _ => None,
            },
            _ => match By::new(field, answers) {
                By::Field(name) if !answers.store.has(&name) => None,
                By::Column(column) if !answers.has_column(column) => None,
                _ => Some(field.clone()),
            },
        };
        self.tab.blocks[at].fields().iter().find_map(has)
    }

    fn exists(&self, at: usize, answers: &Answers) -> bool {
        let block = &self.tab.blocks[at];
        let fields = block.fields();
        // a block that follows others is not needed without them
        let mut of = block
            .of()
            .iter()
            .filter_map(|name| self.tab.blocks.get_index_of(name))
            .peekable();
        if of.peek().is_some() && !of.any(|parent| self.has_field(parent, answers)) {
            return false;
        }
        // until something is selected there is no field yet
        if fields == ["value"] {
            return true;
        }
        // a table of one line says nothing, and unrecognised lines have neither an address nor a client
        let idle = |condition: &Condition| match (condition, fields.first()) {
            (_, None) => false,
            (Condition::Unparsed, _) => true,
            (Condition::Value(column, ..), Some(field)) => {
                By::new(field, answers) == By::Column(*column)
            }
            _ => false,
        };
        self.has_field(at, answers) && !self.conditions.iter().any(idle)
    }

    /// The log has what the block groups by and what it filters by.
    fn has_field(&self, at: usize, answers: &Answers) -> bool {
        let block = &self.tab.blocks[at];
        let filter = block.r#where.split_once(['=', '!', '<', '>', '~']);
        let filter = filter.is_none_or(|(field, _)| match By::new(field.trim(), answers) {
            By::Field(name) => answers.store.has(&name),
            _ => true,
        });
        filter && (block.fields().is_empty() || self.field(at, answers).is_some())
    }

    pub fn keep(&self, answers: &mut Answers) {
        self.states
            .iter()
            .map(|state| &state.asked)
            .chain([&self.whole])
            .for_each(|asked| asked.keep(answers));
    }

    /// The same for a tab that is not visible: the user will come back to it. With another filter its answers are not
    /// needed any more.
    pub fn keep_hidden(&self, filter: &[Condition], answers: &mut Answers) {
        if self
            .whole
            .next
            .as_ref()
            .is_some_and(|query| query.conditions == filter)
        {
            self.keep(answers);
        }
    }

    pub fn is_stale(&self) -> bool {
        self.stale && self.refreshed.is_none_or(|at| at.elapsed() >= REFRESH)
    }

    /// Everything the blocks ask for is counted.
    pub fn is_ready(&self, blocks: &[usize], answers: &Answers) -> bool {
        self.whole.is_ready(answers)
            && blocks
                .iter()
                .all(|at| self.states[*at].asked.is_ready(answers))
    }

    /// Prepares the data of the blocks. `generation` changes when the update cannot wait: loading has ended, the
    /// filter has changed.
    pub fn prepare(
        &mut self,
        answers: &mut Answers,
        filter: &[Condition],
        blocks: &[usize],
        generation: u64,
    ) {
        let base: Vec<Condition> = filter.iter().chain(&self.conditions).copied().collect();
        self.whole.set(
            Query {
                conditions: base.clone(),
                want: Want::Stats,
                ..Query::default()
            },
            answers,
        );
        let due = self.refreshed.is_none_or(|at| at.elapsed() >= REFRESH);
        if due {
            self.stale = false;
        }
        let mut built = false;
        // first those that are followed
        let tab = self.tab.clone();
        let parents = blocks
            .iter()
            .flat_map(|at| tab.blocks[*at].of())
            .filter_map(|name| tab.blocks.get_index_of(name));
        let mut order: Vec<usize> = parents.chain(blocks.iter().copied()).collect();
        order.sort_by_key(|at| self.depth(*at));
        order.dedup();
        for at in order {
            built |= self.fill(at, &base, answers, due, generation);
        }
        if built {
            self.refreshed = Some(Instant::now());
        }
    }

    fn depth(&self, mut at: usize) -> (usize, usize) {
        let own = at;
        let mut depth = 0;
        // following in a circle makes no sense, but it can be written so
        while let Some(parent) = self.parent(at).filter(|_| depth < 9) {
            (at, depth) = (parent, depth + 1);
        }
        (depth, own)
    }

    /// Which block this one follows now.
    pub fn parent(&self, at: usize) -> Option<usize> {
        let of = || {
            self.tab.blocks[at]
                .of()
                .iter()
                .filter_map(|name| self.tab.blocks.get_index_of(name))
        };
        of().find(|parent| *parent == self.lead)
            .or_else(|| of().next())
    }

    /// Returns whether it was rebuilt because of new data.
    fn fill(
        &mut self,
        at: usize,
        base: &[Condition],
        answers: &mut Answers,
        due: bool,
        generation: u64,
    ) -> bool {
        let tab = self.tab.clone();
        let block = &tab.blocks[at];
        let show = block.show();
        let slow = block.sort == Sort::Duration;
        let by = self
            .field(at, answers)
            .map(|field| By::new(&field, answers));
        let conditions = self
            .narrow(at, base, answers)
            .filter(|_| by.is_some() || block.fields().is_empty());
        let state = &mut self.states[at];
        state.by = by;
        let Some(conditions) = conditions else {
            (state.asked, state.table, state.built) = (Asked::default(), Table::default(), None);
            state.list.settle_lines(0);
            return false;
        };
        let (text, want) = match (&state.by, show) {
            (Some(By::Field(name)), _) => (String::new(), Want::Groups(name.clone())),
            (Some(By::Fields), _) => (String::new(), Want::Names),
            (None, Show::Records) if !slow => (
                state.list.find.clone(),
                if state.list.find.is_empty() && block.of().is_empty() {
                    Want::Stats
                } else {
                    Want::List
                },
            ),
            _ => (String::new(), Want::Stats),
        };
        let query = Query {
            conditions,
            text,
            want,
        };
        if state.asked.next.as_ref().is_some_and(|old| *old != query) {
            state.list.reset();
        }
        state.asked.set(query, answers);
        if state.built.is_some()
            && state
                .asked
                .query()
                .is_some_and(|query| !answers.has_something(query))
        {
            // the answer was forgotten and is counted again: what was there stays visible meanwhile
            return false;
        }
        if show == Show::Records && !slow {
            let rows = state.asked.rows(answers);
            state.list.settle(
                rows.len(),
                |at| rows.at(at).map(Item::Row),
                |item| {
                    if let Item::Row(index) = item {
                        rows.position(index)
                    } else {
                        None
                    }
                },
            );
            return false;
        }
        let version = state
            .asked
            .query()
            .map_or(0, |query| answers.version(query));
        let key = Key {
            query: state.asked.query().cloned(),
            ready: state.asked.is_ready(answers),
            by: state.by.clone(),
            sort: state.list.sort,
            find: state.list.find.clone(),
            width: self.width,
            zoom: self.zoom,
            generation,
        };
        let (same, current) = state.built.as_ref().map_or((false, false), |(old, seen)| {
            (*old == key, *seen == version)
        });
        let rebuild = !same || !current && due;
        self.stale |= same && !current && !due;
        if rebuild {
            state.table = match show {
                Show::Chart => Table {
                    series: Series::new(
                        state.asked.stats(answers),
                        self.width,
                        self.zoom,
                        &mut answers.zone.clone(),
                    ),
                    ..Table::default()
                },
                Show::Heatmap => Table::new(
                    Some(&By::Day),
                    &List::default(),
                    &state.asked,
                    answers,
                    0,
                    0,
                ),
                Show::Numbers | Show::Summary => Table {
                    series: Series::new(
                        state.asked.stats(answers),
                        1,
                        0,
                        &mut answers.zone.clone(),
                    ),
                    ..Table::default()
                },
                Show::Table | Show::Records => Table::new(
                    state.by.as_ref(),
                    &state.list,
                    &state.asked,
                    answers,
                    self.width,
                    self.zoom,
                ),
            };
            state.built = Some((key, version));
        }
        let lines = &state.table.lines;
        state.list.settle(
            lines.len(),
            |at| lines.get(at).map(|line| line.item),
            |item| lines.iter().position(|line| line.item == item),
        );
        rebuild
    }

    /// What selects the records of the block; `None`: nothing to show.
    fn narrow(
        &mut self,
        at: usize,
        base: &[Condition],
        answers: &mut Answers,
    ) -> Option<Vec<Condition>> {
        let tab = self.tab.clone();
        let block = &tab.blocks[at];
        let mut found = base.to_vec();
        if !block.r#where.is_empty() {
            let state = &mut self.states[at];
            if state.condition.is_none() && state.error.is_none() {
                let config = answers.config.clone();
                match parse(&block.r#where, &mut answers.store, &config) {
                    Ok(condition) => state.condition = Some(condition),
                    Err(e) => state.error = Some(format!("{e:#}")),
                }
            }
            found.push(state.condition?);
        }
        if let Some(parent) = self.parent(at).filter(|parent| !self.marks(at, *parent)) {
            found.extend(self.chosen(parent, answers)?);
        }
        Some(found)
    }

    /// The chart does not narrow to the selected span, it shows where the span is.
    fn marks(&self, at: usize, parent: usize) -> bool {
        self.tab.blocks[at].show() == Show::Chart
            && self.states[parent].by.as_ref().is_some_and(By::is_time)
    }

    /// The bar of the chart selected in the table beside it.
    pub fn marked(&self, at: usize) -> Option<usize> {
        let parent = &self.states[self.parent(at)?];
        match parent.list.selected {
            Some(Item::Group(Condition::Time(from, _))) if parent.list.touched => {
                Some(self.states[at].table.series.index(from))
            }
            _ => None,
        }
    }

    fn chosen(&self, at: usize, answers: &Answers) -> Option<Vec<Condition>> {
        let state = &self.states[at];
        let Item::Group(condition) = self.selected(at, answers)? else {
            return None;
        };
        if state.by != Some(By::Suspect) {
            return Some(vec![condition]);
        }
        // a suspect is shown with what makes it suspicious
        let key = state.table.lines.get(state.list.at)?.key;
        Some(vec![
            condition,
            if key.attacks > 0 || key.logins > BRUTE_FORCE {
                Condition::Attack(ATTACKS | LOGIN)
            } else {
                Condition::Errors
            },
        ])
    }

    /// What is selected in the block.
    pub fn selected(&self, at: usize, answers: &Answers) -> Option<Item> {
        let state = self.states.get(at)?;
        if self.tab.blocks[at].show() == Show::Heatmap {
            let (day, _) = state.table.heat.days.get(state.list.at)?;
            let from = day * 86_400 + self.hour(at) as i64 * 3600;
            return Some(Item::Group(local_range(
                from,
                from + 3600,
                &mut answers.zone.clone(),
            )));
        }
        state.list.selected
    }

    pub fn hour(&self, at: usize) -> usize {
        let last = || {
            self.states[at]
                .table
                .heat
                .days
                .first()
                .and_then(|(_, hours)| hours.iter().rposition(|h| h.count > 0))
        };
        self.hour.or_else(last).unwrap_or(0)
    }

    pub fn set_focus(&mut self, at: usize) {
        self.focus = at;
        // a selection in the records themselves does not change what they follow
        let name = self.tab.blocks.get_index(at).map(|(name, _)| name);
        if self
            .tab
            .blocks
            .values()
            .any(|block| block.of().iter().any(|of| Some(of) == name))
        {
            self.lead = at;
        }
    }

    /// Title of the block.
    pub fn title(&self, at: usize, answers: &Answers) -> String {
        let (block, state) = (&self.tab.blocks[at], &self.states[at]);
        let messages = answers.store.is_messages();
        let text = match (&state.by, block.show()) {
            _ if state.regroup.is_some() => "By {field}".to_string(),
            _ if !block.title.is_empty() => block.title.clone(),
            (Some(by), _) => by.titles().1,
            (_, Show::Records) => "{records}".into(),
            (_, Show::Chart) => "{records} per {step}".into(),
            (_, Show::Heatmap) => "Hours".into(),
            (_, Show::Numbers) => "Response time".into(),
            (_, _) => "{of}".into(),
        };
        if !text.contains('{') {
            return text;
        }
        // what the block is about: the selection in its neighbour or what the whole page is about
        let conditions = match self.parent(at) {
            Some(parent) => self
                .chosen(parent, answers)
                .into_iter()
                .flatten()
                .take(1)
                .collect(),
            None => self.conditions.clone(),
        };
        let mut zone = answers.zone.clone();
        let named: Vec<_> = conditions
            .iter()
            .map(|condition| show(condition, &answers.store, &answers.config, &mut zone))
            .collect();
        let of = match (&named[..], self.parent(at)) {
            ([(_, _, value)], Some(_)) => value.clone(),
            _ => named
                .iter()
                .map(|(field, sign, value)| {
                    if *sign == "=" {
                        format!("{field} {value}")
                    } else {
                        format!("{field} {sign} {value}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" · "),
        };
        let field = state.by.as_ref().map_or(String::new(), |by| by.titles().0);
        let step = super::series::step_name(state.table.series.step.max(1));
        // while nothing is selected there is nothing to say about the selection
        let text = if of.is_empty() {
            [" of {of}", ": {of}", "{of}"]
                .iter()
                .fold(text, |text, part| text.replace(part, ""))
        } else {
            text
        };
        fill(&text, messages, &[("field", &field), ("step", &step)]).replace("{of}", &of)
    }

    /// To the right of the title: how many in all and what is still being counted.
    pub fn note(&self, at: usize, answers: &Answers) -> String {
        let (block, state) = (&self.tab.blocks[at], &self.states[at]);
        let stats = self.whole.stats(answers);
        let ready = state.asked.is_ready(answers);
        let mut note = match (&state.by, block.show()) {
            (None, Show::Chart) => far(&state.table.series, series_note(&state.table.series)),
            (_, Show::Numbers) if stats.durations.count > 0 => {
                format!("{} with a duration", number(stats.durations.count))
            }
            (_, Show::Numbers) if stats.records() > 0 => "this format has no response time".into(),
            (_, Show::Heatmap) => {
                format!("max {} an hour", number(most_an_hour(&state.table.heat)))
            }
            (None, Show::Records) if !state.list.find.is_empty() => {
                format!("{} found", number(state.list.len as u64))
            }
            (None, Show::Records) if block.sort != Sort::Duration && state.list.len > 0 => format!(
                "{} of {}, newest first",
                number(state.list.at as u64 + 1),
                number(state.list.len as u64)
            ),
            (None, _) => {
                if state.list.len > 0 {
                    number(state.list.len as u64)
                } else {
                    String::new()
                }
            }
            (Some(By::Problem), _) if stats.errors() > 0 => format!(
                "{}, {}",
                count(stats.errors(), "error"),
                percent(stats.errors(), stats.records())
            ),
            _ if state.list.len as u64 == state.table.all => number(state.table.all),
            _ => format!(
                "{} of {}",
                number(state.list.len as u64),
                number(state.table.all)
            ),
        };
        if !ready && matches!(block.show(), Show::Table | Show::Records) {
            note.push_str(if note.is_empty() {
                "counting…"
            } else {
                ", counting…"
            });
        } else if state.table.other > 0 {
            note.push_str(&format!(
                ", {} more records do not fit",
                number(state.table.other)
            ));
        }
        note
    }

    /// Why the block is empty: an empty table must explain it.
    pub fn empty(&self, at: usize, answers: &Answers) -> String {
        let (block, state) = (&self.tab.blocks[at], &self.states[at]);
        let stats = self.whole.stats(answers);
        let timed = matches!(block.show(), Show::Chart | Show::Heatmap)
            || state.by.as_ref().is_some_and(By::is_time);
        let text = match &state.by {
            _ if state.error.is_some() => return state.error.clone().unwrap_or_default(),
            _ if !state.asked.is_ready(answers) => "Counting…",
            _ if !state.list.find.is_empty() => "Nothing matches",
            _ if timed && stats.span_seconds().is_none() => "This log has no time in its lines",
            _ if matches!(block.sort, Sort::Average | Sort::Slowest | Sort::Duration)
                && stats.durations.count == 0 =>
            {
                "This format has no response time"
            }
            Some(By::Problem) if stats.with_status == 0 && stats.messages == 0 => {
                "This format has no status codes"
            }
            Some(By::Attack | By::Suspect) if stats.requests == 0 => {
                "This log has no requests to check"
            }
            Some(By::Column(Column::Bot)) if stats[Column::Agent].unique() == 0 => {
                "This format has no user agent"
            }
            Some(By::Column(Column::Client)) if stats[Column::Client].unique() == 0 => {
                "This format has no client addresses"
            }
            Some(By::Column(Column::Source)) if stats[Column::Source].unique() == 0 => {
                "This format has no source names"
            }
            _ if !block.empty.is_empty() => &block.empty,
            Some(By::Field(_)) => "No record has this field",
            _ => "Nothing here",
        };
        text.to_string()
    }
}

fn series_note(series: &Series) -> String {
    if series.values.is_empty() {
        return String::new();
    }
    let average = series.average();
    let average = if average < 100.0 {
        format!("{average:.1}")
    } else {
        number(average.round() as u64)
    };
    format!(
        "over {}, average {average}, max {}, min {}",
        span(series.span),
        number(series.max()),
        number(series.min())
    )
}

/// About records with a far date that are not in the chart.
fn far(series: &Series, note: String) -> String {
    if series.outside > 0 {
        format!(
            "{note}, {} with a far date not shown",
            number(series.outside)
        )
    } else {
        note
    }
}

pub fn most_an_hour(heat: &Heat) -> u64 {
    heat.days
        .iter()
        .flat_map(|(_, hours)| hours.iter().map(|hour| hour.count))
        .max()
        .unwrap_or(0)
}
