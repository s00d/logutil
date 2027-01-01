//! The data and everything the blocks ask about it. Ready counters answer at once, the rest is counted in the
//! background: the one who asks sees no difference.

use super::table::with_record;
use crate::config::Config;
use crate::data::load::Event;
use crate::data::row::{Column, Kind};
use crate::data::stats::Stats;
use crate::data::store::Store;
use crate::data::view::{Query, View, Want};
use crate::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME};
use crate::format::time::Zone;
use crate::format::{COMMON, Scratch, is_none};
use std::hash::BuildHasher;
use std::sync::Arc;

pub struct Answers {
    pub store: Store,
    pub config: Arc<Config>,
    pub zone: Zone,
    pub scratch: Scratch,
    /// Length of the tables, if it is given.
    pub top: Option<usize>,
    /// Answers in the background and whether each of them is still needed.
    views: Vec<(View, bool)>,
    /// While there is no answer.
    nothing: Stats,
}

/// How many records are looked at to learn the fields of the log, and how much of each.
const LOOK: u32 = 1000;
const LONG: usize = 1 << 16;

fn is_number(value: &[u8]) -> bool {
    std::str::from_utf8(value).is_ok_and(|text| text.parse::<f64>().is_ok())
}

/// List of records, from new to old.
#[derive(Clone, Copy)]
pub enum Rows<'a> {
    All(u32),
    View(&'a View),
}

impl Rows<'_> {
    pub fn len(&self) -> usize {
        match self {
            Rows::All(len) => *len as usize,
            Rows::View(view) => view.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn at(&self, position: usize) -> Option<u32> {
        match self {
            Rows::All(len) => (*len as usize)
                .checked_sub(position + 1)
                .map(|at| at as u32),
            Rows::View(view) => view.at(position),
        }
    }

    pub fn position(&self, index: u32) -> Option<usize> {
        match self {
            Rows::All(len) => len.checked_sub(index + 1).map(|at| at as usize),
            Rows::View(view) => view.position(index),
        }
    }
}

/// The counters of the whole log answer.
fn is_whole(query: &Query) -> bool {
    query.conditions.is_empty()
        && query.text.is_empty()
        && matches!(query.want, Want::List | Want::Stats)
}

impl Answers {
    pub fn new(config: Arc<Config>, zone: Zone, top: Option<usize>) -> Self {
        Answers {
            store: Store::default(),
            config,
            zone,
            scratch: Scratch::default(),
            top,
            views: Vec::new(),
            nothing: Stats::default(),
        }
    }

    pub fn accept(&mut self, event: Event) -> Option<Event> {
        let retract = matches!(event, Event::Retract(_));
        let rest = self.store.accept(event);
        if retract {
            // records were removed: the selection is counted again
            self.views
                .iter_mut()
                .for_each(|(view, _)| view.restart(&self.store));
        }
        rest
    }

    /// Learns which fields the log has. The next look is when it has grown twice, or `now`.
    pub fn learn(&mut self, now: bool) {
        let (len, seen) = (self.store.data.len(), self.store.known.seen);
        if len == seen || !now && len / 2 < seen {
            return;
        }
        let from = if len < seen { 0 } else { seen };
        let mut known = std::mem::take(&mut self.store.known);
        let hash = foldhash::fast::FixedState::default();
        for index in (from..len).step_by((len - from).div_ceil(LOOK) as usize) {
            let row = self.store.data.row(index);
            known.looked += 1;
            let mut once = Vec::new();
            let mut add = |name: &str, value: &[u8]| {
                let name = name.to_ascii_lowercase();
                if is_none(value) || once.contains(&name) {
                    return;
                }
                let values = known.fields.entry(name.clone()).or_default();
                values.count += 1;
                values.numbers += is_number(value) as u32;
                values.different.insert(hash.hash_one(value));
                once.push(name);
            };
            [
                ("requests", row.kind == Kind::Request),
                ("time", row.time != NO_TIME),
                ("size", row.size != NO_SIZE),
                ("duration", row.duration != NO_DURATION),
            ]
            .iter()
            .filter(|(_, has)| *has)
            .for_each(|(name, _)| add(name, b"+"));
            with_record(
                &self.store,
                &row,
                &self.zone,
                &mut self.scratch,
                LONG,
                |_, parts| {
                    if let Some(parts) = parts {
                        parts
                            .reader
                            .fields(parts.record, None, parts.clock, &mut add);
                    }
                },
            );
        }
        known.seen = len;
        self.store.known = known;
    }

    /// Whether the column has anything; before the first records nobody knows.
    pub fn has_column(&self, column: Column) -> bool {
        let field = match column {
            Column::Bot => "agent",
            Column::Template => "message",
            column => column.name(),
        };
        self.store.known.looked == 0 || self.store.has(field)
    }

    /// Whether the program knows what the field is.
    pub fn describes(&self, name: &str) -> bool {
        COMMON.contains(&name)
            || ["requests", "time", "size", "duration"].contains(&name)
            || self.config.dictionary.find(name.as_bytes()).is_some()
            || self
                .store
                .reader()
                .is_some_and(|reader| reader.describes(name))
    }

    /// A field the program knows nothing about that is worth a table: most records have it, its values repeat and they
    /// are not numbers, unless it is the number of something: `shop_id`.
    pub fn own(&self) -> Option<&str> {
        let known = &self.store.known;
        let mut best: Option<(&str, u32)> = None;
        for (name, values) in &known.fields {
            let different = values.different.len() as u32;
            if different > 1
                && different * 2 <= values.count
                && values.count * 2 > known.looked
                && best.is_none_or(|(_, count)| values.count > count)
                && (values.numbers * 2 < values.count || name.ends_with("_id"))
                && !self.describes(name)
                && !self.is_technical(name)
            {
                best = Some((name, values.count));
            }
        }
        best.map(|(name, _)| name)
    }

    /// `request.client_ip` is the client once more, threads and protocols are of the program and not of its users.
    fn is_technical(&self, name: &str) -> bool {
        let last = name.rsplit('.').next().unwrap_or(name);
        ["thread", "field ", "proto", "id", "pid", "tid"]
            .iter()
            .any(|word| last == *word || word.len() > 4 && last.contains(word))
            || self.config.dictionary.find(last.as_bytes()).is_some()
            || self
                .store
                .reader()
                .is_some_and(|reader| reader.inside.iter().any(|known| known.has(name)))
    }

    /// Starts counting if it has not started yet. Returns whether there is anything to show.
    pub fn ask(&mut self, query: &Query) -> bool {
        if is_whole(query) {
            return true;
        }
        let at = self.find(query).unwrap_or_else(|| {
            self.views
                .push((View::new(query.clone(), &self.store), true));
            self.views.len() - 1
        });
        self.views[at].1 = true;
        self.views[at].0.has_something()
    }

    pub fn has_something(&self, query: &Query) -> bool {
        is_whole(query) || self.view(query).is_some_and(View::has_something)
    }

    fn find(&self, query: &Query) -> Option<usize> {
        // an answer with counters contains the list too
        let suits = |own: &Query| {
            own.want == query.want || query.want == Want::List && own.want == Want::Stats
        };
        self.views.iter().position(|(view, _)| {
            view.query.conditions == query.conditions
                && view.query.text == query.text
                && suits(&view.query)
        })
    }

    pub fn view(&self, query: &Query) -> Option<&View> {
        self.find(query).map(|at| &self.views[at].0)
    }

    pub fn stats(&self, query: &Query) -> &Stats {
        if is_whole(query) {
            &self.store.stats
        } else {
            self.view(query).map_or(&self.nothing, |view| &view.stats)
        }
    }

    pub fn rows(&self, query: &Query) -> Rows<'_> {
        if is_whole(query) {
            Rows::All(self.store.data.len())
        } else {
            self.view(query).map_or(Rows::All(0), Rows::View)
        }
    }

    pub fn nothing(&self) -> &Stats {
        &self.nothing
    }

    /// Grows with every change of the answer.
    pub fn version(&self, query: &Query) -> u64 {
        if is_whole(query) {
            self.store.version
        } else {
            self.view(query).map_or(0, |view| view.version)
        }
    }

    pub fn is_ready(&self, query: &Query) -> bool {
        is_whole(query) || self.view(query).is_some_and(|view| view.ready)
    }

    pub fn is_busy(&self) -> bool {
        self.views.iter().any(|(view, _)| view.busy())
    }

    /// Takes what is ready. Returns whether anything changed.
    pub fn update(&mut self) -> bool {
        let mut changed = false;
        self.views
            .iter_mut()
            .for_each(|(view, _)| changed |= view.update(&self.store));
        changed
    }

    /// Waits for all answers: for printing.
    pub fn wait(&mut self) {
        self.views
            .iter_mut()
            .for_each(|(view, _)| view.wait(&self.store));
    }

    /// Forgets the answers nobody asks for any more.
    pub fn sweep(&mut self) {
        self.views.retain_mut(|(_, used)| std::mem::take(used));
    }
}
