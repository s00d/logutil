//! Selection, scrolling, order and search in a list. How it looks is not known here.

use crate::data::condition::Condition;
use serde::Deserialize;

/// What can be selected, opened, copied or made a filter.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    /// A record by its number.
    Row(u32),
    Group(Condition),
    /// A line of a window or a file: simply by order.
    Line(usize),
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Count,
    Errors,
    Traffic,
    Average,
    Slowest,
    Total,
    Last,
    Name,
    /// Records from the longest one.
    Duration,
}

#[derive(Default)]
pub struct List {
    /// What is selected: when the data is updated it stays selected even if it has moved.
    pub selected: Option<Item>,
    pub at: usize,
    pub offset: usize,
    /// The user chose the line. Before that the first one is selected, whatever it is.
    pub touched: bool,
    pub sort: Sort,
    /// What to look for: by name in a table, by text in records.
    pub find: String,
    pub len: usize,
    /// How many lines are visible; not known before the first drawing.
    pub page: usize,
}

impl List {
    /// Puts the selection back after the list has changed. `position` finds the old line at its new place.
    pub fn settle(
        &mut self,
        len: usize,
        item: impl Fn(usize) -> Option<Item>,
        position: impl Fn(Item) -> Option<usize>,
    ) {
        self.len = len;
        if !self.touched {
            self.at = 0;
        } else if let Some(at) = self.selected.and_then(position) {
            // the line stays at the same place of the screen
            self.offset = (self.offset + at).saturating_sub(self.at);
            self.at = at;
        }
        self.at = self.at.min(len.saturating_sub(1));
        self.selected = item(self.at);
    }

    /// A list whose lines do not move.
    pub fn settle_lines(&mut self, len: usize) {
        self.settle(
            len,
            |at| (at < len).then_some(Item::Line(at)),
            |item| {
                if let Item::Line(at) = item {
                    Some(at)
                } else {
                    None
                }
            },
        );
    }

    pub fn go(&mut self, at: usize) {
        self.at = at.min(self.len.saturating_sub(1));
        self.touched = true;
        self.selected = None;
    }

    pub fn step(&mut self, by: isize) {
        self.go(self.at.saturating_add_signed(by));
    }

    pub fn turn(&mut self, by: isize) {
        self.step(
            by * if self.page == 0 {
                20
            } else {
                self.page as isize
            },
        );
    }

    pub fn home(&mut self) {
        self.go(0);
        self.touched = false;
    }

    pub fn end(&mut self) {
        self.go(self.len.saturating_sub(1));
    }

    pub fn reset(&mut self) {
        self.home();
        self.offset = 0;
    }

    /// Scrolling follows the selection. Returns the line at the top.
    pub fn scroll(&mut self, page: usize) -> usize {
        self.page = page;
        self.offset = self.offset.min(self.len.saturating_sub(page));
        // past the end of the list: nothing is selected
        if self.at < self.len {
            self.offset = self
                .offset
                .min(self.at)
                .max((self.at + 1).saturating_sub(page));
        }
        self.offset
    }
}
