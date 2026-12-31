//! Все загруженные записи и их счётчики. Владелец один: главный поток. Остальным отдаётся снимок.

use super::batch::Batch;
use super::file::{self, read_at};
use super::load::Event;
use super::names::{Interner, Names, renumber};
use super::row::{Column, Row};
use super::stats::Stats;
use super::{parallel, threads};
use crate::format::Reader;
use crate::format::time::{Clock, Zone};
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
    /// Файл усечён: прежние смещения указывают на чужой текст.
    pub lost: bool,
    /// Чем этот файл разобран: пока строк мало, выбор ещё уточняется.
    pub reader: Option<Arc<Reader>>,
}

impl Source {
    /// Часы, которыми читается время записей этого файла.
    pub fn clock(&self, zone: Zone) -> Clock {
        file::clock(&self.file, zone)
    }
}

/// Неизменный снимок записей для рабочих потоков: копируются только ссылки на куски.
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

    /// Источник и смещение в нём.
    pub fn locate(&self, offset: u64) -> Option<(&Source, u64)> {
        let source = &self.sources[self
            .sources
            .partition_point(|s| s.base <= offset)
            .checked_sub(1)?];
        Some((source, offset - source.base))
    }

    /// Текст записи из файла, не длиннее `limit`. `None`: этого текста в файле больше нет.
    pub fn text(&self, row: &Row, limit: usize) -> Option<Vec<u8>> {
        let (source, offset) = self.locate(row.offset).filter(|(s, _)| !s.lost)?;
        let mut buffer = vec![0; (row.len as usize).min(limit)];
        let read = read_at(&source.file, &mut buffer, offset).ok()?;
        (read == buffer.len()).then_some(buffer)
    }
}

/// Короткие пачки слежения собираются в куски такого размера.
const SEGMENT: usize = 1 << 16;

#[derive(Default)]
pub struct Store {
    pub names: Names,
    /// Имена и значения полей, по которым фильтруют: в самих записях их нет.
    pub fields: Interner,
    pub stats: Stats,
    pub data: Snapshot,
    /// Растёт при каждом изменении: по нему экран понимает, что пора пересчитать списки.
    pub version: u64,
}

impl Store {
    /// Принимает загруженное. Что не относится к данным, возвращается: решает тот, кто показывает.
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
                // формат обычно тот же; если другой, сообщение о нём придёт следом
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

    /// Чем читается то, что приходит сейчас.
    pub fn reader(&self) -> Option<&Arc<Reader>> {
        self.data.sources.last()?.reader.as_ref()
    }

    /// Журнал приложения, а не запросов: тогда `who` это источник, а `what` сообщение.
    pub fn is_messages(&self) -> bool {
        self.stats.messages > self.stats.requests
    }

    /// Поля, у которых смысл зависит от журнала: `who` и `what`.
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

    /// Строки без начала: продолжают последнюю запись или остаются непонятыми.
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

    /// Убирает всё, что прочитано начиная с `offset`: последняя строка оказалась недописанной.
    /// Счётчики считаются заново во всех потоках: сам случай редкий, но на миллионах записей экран не должен замирать.
    fn retract(&mut self, offset: u64) {
        while let Some(segment) = self.data.segments.last_mut() {
            let rows = Arc::make_mut(&mut segment.rows);
            while rows.last().is_some_and(|row| row.offset >= offset) {
                rows.pop();
            }
            if let Some(last) = rows.last_mut() {
                // запись из нескольких строк: отрезается только хвост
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
