//! All loaded records and their counters. There is one owner: the main thread. The others get a snapshot.

use super::batch::Batch;
use super::file::{self, read_at};
use super::load::Event;
use super::names::{Interner, Names, renumber};
use super::row::{Column, Row};
use super::stats::Stats;
use super::{parallel, threads};
use crate::format::time::{Clock, Zone};
use crate::format::{COMMON, Reader};
use indexmap::IndexMap;
use std::collections::HashSet;
use std::fs::File;
use std::sync::Arc;

#[derive(Clone)]
pub struct Segment {
    pub start: u32,
    pub rows: Arc<Vec<Row>>,
}

#[derive(Clone)]
pub struct Source {
    pub base: u64,
    pub file: Arc<File>,
    /// The file is truncated: the previous offsets point at someone else's text.
    pub lost: bool,
    /// What this file is parsed with: while there are few lines the choice is still being refined.
    pub reader: Option<Arc<Reader>>,
}

impl Source {
    /// The clock that reads the time of the records of this file.
    pub fn clock(&self, zone: Zone) -> Clock {
        file::clock(&self.file, zone)
    }
}

/// An unchanging snapshot of the records for worker threads: only references to the chunks are copied.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub segments: Vec<Segment>,
    pub sources: Vec<Source>,
}

impl Snapshot {
    pub fn len(&self) -> u32 {
        self.segments
            .last()
            .map_or(0, |s| s.start + s.rows.len() as u32)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn row(&self, index: u32) -> Row {
        let segment = &self.segments[self.segments.partition_point(|s| s.start <= index) - 1];
        segment.rows[(index - segment.start) as usize]
    }

    /// The source and the offset in it.
    pub fn locate(&self, offset: u64) -> Option<(&Source, u64)> {
        let source = &self.sources[self
            .sources
            .partition_point(|s| s.base <= offset)
            .checked_sub(1)?];
        Some((source, offset - source.base))
    }

    /// The text of a record from the file, not longer than `limit`. `None`: this text is no longer in the file.
    pub fn text(&self, row: &Row, limit: usize) -> Option<Vec<u8>> {
        let (source, offset) = self.locate(row.offset).filter(|(s, _)| !s.lost)?;
        let mut buffer = vec![0; (row.len as usize).min(limit)];
        let read = read_at(&source.file, &mut buffer, offset).ok()?;
        (read == buffer.len()).then_some(buffer)
    }
}

/// Short batches of following are collected into chunks of this size.
const SEGMENT: usize = 1 << 16;

/// The field is not one of those any log has.
pub fn is_more(name: &str) -> bool {
    !COMMON.contains(&name) && name != "size" && name != "duration"
}

/// Fields found in the records themselves. Some of the records are looked at, evenly over the whole log.
#[derive(Default)]
pub struct Known {
    pub fields: IndexMap<String, Values>,
    /// How many records the log had at the last look and how many of them were looked at in all.
    pub seen: u32,
    pub looked: u32,
}

/// In how many of the looked at records the field is and how many different values it has there.
#[derive(Default)]
pub struct Values {
    pub count: u32,
    pub numbers: u32,
    pub different: HashSet<u64>,
}

#[derive(Default)]
pub struct Store {
    pub names: Names,
    /// Names and values of the fields used in filters: the records themselves do not have them.
    pub fields: Interner,
    pub stats: Stats,
    pub data: Snapshot,
    /// Fields of this log: screens are built from them.
    pub known: Known,
    /// Grows with every change: it tells the screen that the lists must be counted again.
    pub version: u64,
}

impl Store {
    /// Accepts what is loaded. What is not data is returned: the one who shows it decides.
    pub fn accept(&mut self, event: Event) -> Option<Event> {
        match event {
            Event::Source {
                base,
                file,
                truncated,
            } => {
                if truncated && let Some(last) = self.data.sources.last_mut() {
                    last.lost = true;
                }
                // the format is usually the same; if it is another one, a message about it comes next
                let reader = self.data.sources.last().and_then(|s| s.reader.clone());
                self.data.sources.push(Source {
                    base,
                    file,
                    lost: false,
                    reader,
                });
            }
            Event::Reader(reader) => {
                log::info!("format: {}", reader.name());
                if let Some(last) = self.data.sources.last_mut() {
                    last.reader = Some(reader);
                }
            }
            Event::Batch(batch) => self.add(*batch),
            Event::Retract(offset) => self.retract(offset),
            other => return Some(other),
        }
        None
    }

    /// What reads the lines that come now.
    pub fn reader(&self) -> Option<&Arc<Reader>> {
        self.data.sources.last()?.reader.as_ref()
    }

    /// Whether the records have such a field.
    pub fn has(&self, field: &str) -> bool {
        self.reader().is_some_and(|reader| reader.has(field))
            || self.known.fields.contains_key(&field.to_ascii_lowercase())
    }

    /// Whether the records have anything besides the fields common to all logs.
    pub fn has_more(&self) -> bool {
        self.known
            .fields
            .keys()
            .any(|name| !["requests", "time"].contains(&name.as_str()) && is_more(name))
    }

    /// An application log, not a request log: then `who` is the source and `what` is the message.
    pub fn is_messages(&self) -> bool {
        self.stats.messages > self.stats.requests
    }

    /// Fields whose meaning depends on the log: `who` and `what`.
    pub fn columns(&self) -> [Column; 2] {
        if self.is_messages() {
            [Column::Source, Column::Template]
        } else {
            [Column::Client, Column::Url]
        }
    }

    fn add(&mut self, mut batch: Batch) {
        self.version += 1;
        self.adopt(&batch.orphans);
        if batch.rows.is_empty() {
            return;
        }
        let map = self.names.absorb(&batch.names);
        batch.rows.iter_mut().for_each(|row| renumber(row, &map));
        self.stats.merge(&batch.stats, Some(&map), self.data.len());
        self.append(batch.rows);
    }

    /// Lines without a beginning: they continue the last record or stay unrecognised.
    fn adopt(&mut self, orphans: &[Row]) {
        let mut rest = Vec::new();
        for orphan in orphans {
            let end = orphan.offset + orphan.len as u64;
            let base = self.data.sources.last().map_or(0, |s| s.base);
            let extended = rest.is_empty()
                && self.data.segments.last_mut().is_some_and(|segment| {
                    let last = segment.rows.last().copied();
                    last.is_some_and(|mut row| row.offset >= base && row.extend(end))
                        && Arc::make_mut(&mut segment.rows)
                            .last_mut()
                            .is_some_and(|row| row.extend(end))
                });
            if !extended {
                self.stats
                    .count([(self.data.len() + rest.len() as u32, orphan)]);
                rest.push(*orphan);
            }
        }
        self.append(rest);
    }

    fn append(&mut self, rows: Vec<Row>) {
        if rows.is_empty() {
            return;
        }
        let start = self.data.len();
        match self.data.segments.last_mut() {
            Some(last) if last.rows.len() + rows.len() <= SEGMENT => {
                Arc::make_mut(&mut last.rows).extend_from_slice(&rows)
            }
            _ => self.data.segments.push(Segment {
                start,
                rows: Arc::new(rows),
            }),
        }
    }

    /// Removes everything read from `offset` on: the last line turned out to be unfinished. The counters are counted
    /// again in all threads: the case is rare, but with millions of records the screen must not freeze.
    fn retract(&mut self, offset: u64) {
        while let Some(segment) = self.data.segments.last_mut() {
            let rows = Arc::make_mut(&mut segment.rows);
            while rows.last().is_some_and(|row| row.offset >= offset) {
                rows.pop();
            }
            if let Some(last) = rows.last_mut() {
                // a record of several lines: only the tail is cut off
                last.len = last
                    .len
                    .min((offset - last.offset).saturating_sub(1) as u32);
                break;
            }
            self.data.segments.pop();
        }
        self.version += 1;
        let names = self.names.count();
        let segments = &self.data.segments;
        let tasks: Vec<_> = segments
            .chunks(segments.len().div_ceil(threads()).max(1))
            .collect();
        let counted = parallel(tasks.len(), |numbers| {
            let mut stats = Stats::for_query(names);
            for segment in numbers.flat_map(|number| tasks[number]) {
                stats.count((segment.start..).zip(&*segment.rows));
            }
            stats
        });
        self.stats = Stats::default();
        counted
            .iter()
            .for_each(|stats| self.stats.merge(stats, None, 0));
    }
}
