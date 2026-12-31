//! The data and everything the blocks ask about it. Ready counters answer at once, the rest is counted in the
//! background: the one who asks sees no difference.

use crate::config::Config;
use crate::data::load::Event;
use crate::data::stats::Stats;
use crate::data::store::Store;
use crate::data::view::{Query, View, Want};
use crate::format::Scratch;
use crate::format::time::Zone;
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
