//! Отбор записей: фильтр, поиск по тексту и подробности считаются одним и тем же проходом в фоне.

use super::condition::{Condition, Test, first};
use super::file::read_at;
use super::keys::Groups;
use super::row::{Kind, Row};
use super::stats::Stats;
use super::store::{Snapshot, Source, Store};
use super::{InOrder, parallel, threads};
use crate::format::meaning::{NO_DURATION, NO_SIZE};
use crate::format::time::{Clock, Zone};
use crate::format::{Parsed, Scratch, is_none};
use crate::search::Finder;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};

/// Что нужно от подходящих записей.
#[derive(Clone, PartialEq, Default, Debug)]
pub enum Want {
    #[default]
    List,
    /// Список и все счётчики.
    Stats,
    /// Сложить по значениям поля.
    Groups(String),
    /// Сложить по именам полей: какие они вообще есть.
    Names,
}

impl Want {
    fn groups(&self) -> bool {
        matches!(self, Want::Groups(_) | Want::Names)
    }
}

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Query {
    pub conditions: Vec<Condition>,
    /// Подстрока исходного текста без учёта регистра.
    pub text: String,
    pub want: Want,
}

struct Part {
    /// От новых к старым.
    rows: Vec<u32>,
    stats: Option<Box<Stats>>,
    groups: Option<Box<Groups>>,
    last: bool,
}

struct Job {
    parts: Receiver<Part>,
    cancel: Arc<AtomicBool>,
    to: u32,
    /// Первый проход по всем записям; остальные досматривают новые.
    first: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Результат запроса. Пополняется, пока идёт поиск и пока растёт файл.
pub struct View {
    pub query: Query,
    pub stats: Stats,
    pub groups: Groups,
    /// Найденное до начала запроса, от новых к старым, и появившееся после, от старых к новым.
    older: Vec<u32>,
    newer: Vec<u32>,
    job: Option<Job>,
    covered: u32,
    pub version: u64,
    pub ready: bool,
}

impl View {
    pub fn new(query: Query, store: &Store) -> Self {
        let mut view = View {
            query,
            stats: Stats::for_query(store.names.count()),
            groups: Groups::default(),
            older: Vec::new(),
            newer: Vec::new(),
            job: None,
            covered: 0,
            version: 0,
            ready: false,
        };
        view.start(store);
        view
    }

    pub fn len(&self) -> usize {
        self.older.len() + self.newer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Уже есть что показать, хотя поиск ещё идёт.
    pub fn has_something(&self) -> bool {
        self.ready || !self.is_empty() && self.query.want != Want::Stats || self.groups.count() > 0
    }

    /// Номер записи; 0 это самая новая.
    pub fn at(&self, position: usize) -> Option<u32> {
        match self.newer.len().checked_sub(position + 1) {
            Some(at) => Some(self.newer[at]),
            None => self.older.get(position - self.newer.len()).copied(),
        }
    }

    /// Где в списке стоит запись с этим номером.
    pub fn position(&self, index: u32) -> Option<usize> {
        if let Ok(at) = self.newer.binary_search(&index) {
            return Some(self.newer.len() - 1 - at);
        }
        self.older
            .binary_search_by(|i| index.cmp(i))
            .ok()
            .map(|at| at + self.newer.len())
    }

    pub fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.first)
    }

    /// Записи убраны из хранилища: всё считается заново, до тех пор видны прежние числа.
    pub fn restart(&mut self, store: &Store) {
        *self = View {
            stats: std::mem::take(&mut self.stats),
            groups: std::mem::take(&mut self.groups),
            version: self.version + 1,
            ..View::new(self.query.clone(), store)
        };
    }

    fn start(&mut self, store: &Store) {
        let (sender, parts) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let to = store.data.len();
        let task = Task {
            data: store.data.clone(),
            tests: self
                .query
                .conditions
                .iter()
                .filter_map(|condition| condition.test(store))
                .collect(),
            query: self.query.clone(),
            from: self.covered,
            to,
            names: store.names.count(),
            sender,
            cancel: cancel.clone(),
            first: self.covered == 0,
        };
        if std::thread::Builder::new()
            .name("query".into())
            .spawn(move || task.run())
            .is_ok()
        {
            self.job = Some(Job {
                parts,
                cancel,
                to,
                first: self.covered == 0,
            });
        }
    }

    /// Забирает готовое и, если записей стало больше, досматривает новые. Ответ: изменилось ли что-нибудь.
    pub fn update(&mut self, store: &Store) -> bool {
        let mut changed = false;
        while let Some(part) = self.job.as_ref().and_then(|job| job.parts.try_recv().ok()) {
            changed = true;
            self.accept(part, store);
        }
        self.version += changed as u64;
        if self.job.is_none() && store.data.len() > self.covered {
            self.start(store);
        }
        changed
    }

    /// Ждёт полного ответа: для печати в консоль.
    pub fn wait(&mut self, store: &Store) {
        while let Some(part) = self.job.as_ref().and_then(|job| job.parts.recv().ok()) {
            self.version += 1;
            self.accept(part, store);
        }
    }

    fn accept(&mut self, part: Part, store: &Store) {
        let Some(job) = &self.job else { return };
        let (first, to) = (job.first, job.to);
        if first {
            self.older.extend_from_slice(&part.rows);
        } else {
            if self.query.want == Want::Stats {
                let rows: Vec<_> = part
                    .rows
                    .iter()
                    .rev()
                    .map(|&index| (index, store.data.row(index)))
                    .collect();
                self.stats
                    .count(rows.iter().map(|(index, row)| (*index, row)));
            }
            self.newer.extend(part.rows.iter().rev());
        }
        if let Some(stats) = part.stats {
            self.stats = *stats;
        }
        match part.groups {
            Some(groups) if first => self.groups = *groups,
            Some(groups) => self.groups.merge(&groups),
            None => {}
        }
        if part.last {
            self.covered = to;
            self.ready = true;
            self.job = None;
        }
    }
}

struct Task {
    data: Snapshot,
    tests: Vec<Test>,
    query: Query,
    from: u32,
    to: u32,
    /// Сколько разных строк в хранилище.
    names: usize,
    sender: Sender<Part>,
    cancel: Arc<AtomicBool>,
    first: bool,
}

/// Сколько записей смотрит поток за раз.
const PIECE: u32 = 1 << 15;
/// Сколько памяти занимает чтение соседних записей одним куском.
const READ: u64 = 1 << 20;

/// Найденное в одном куске записей.
struct Piece {
    number: u64,
    rows: Vec<u32>,
    groups: Option<Groups>,
}

/// Рабочая память одного потока.
struct Worker<'a> {
    task: &'a Task,
    search: Option<&'a Finder>,
    stats: Option<Stats>,
    groups: Option<Groups>,
    buffer: Vec<u8>,
    scratch: Scratch,
    /// Часы файла, который начинается с этого смещения.
    clock: Option<(u64, Clock)>,
    value: Vec<u8>,
    names: Vec<u32>,
}

impl Task {
    fn run(self) {
        let pieces: Vec<(u32, u32)> = (self.from..self.to)
            .step_by(PIECE as usize)
            .map(|at| (at, (at + PIECE).min(self.to)))
            .rev()
            .collect();
        let search = Finder::new(&self.query.text);
        // складывать группы дольше, чем находить: очередь не должна копиться
        let (sender, found) = sync_channel::<Piece>(threads() * 2);
        let (stats, (rows, groups)) = std::thread::scope(|scope| {
            let collector = scope.spawn(|| self.collect(found, pieces.len()));
            let stats = parallel(pieces.len(), |numbers| {
                let mut worker = Worker {
                    task: &self,
                    search: search.as_ref(),
                    stats: self.counts().then(|| Stats::for_query(self.names)),
                    groups: None,
                    buffer: Vec::new(),
                    scratch: Scratch::default(),
                    clock: None,
                    value: Vec::new(),
                    names: Vec::new(),
                };
                for number in numbers {
                    let (from, to) = pieces[number];
                    let rows = worker.piece(from, to);
                    if self.cancel.load(Ordering::Relaxed)
                        || sender
                            .send(Piece {
                                number: number as u64,
                                rows,
                                groups: worker.groups.take(),
                            })
                            .is_err()
                    {
                        break;
                    }
                }
                worker.stats
            });
            drop(sender);
            (stats, collector.join().unwrap_or_default())
        });
        if self.cancel.load(Ordering::Relaxed) {
            return;
        }
        let total = self.counts().then(|| {
            let mut total = Box::new(Stats::for_query(self.names));
            stats
                .iter()
                .flatten()
                .for_each(|stats| total.merge(stats, None, 0));
            total
        });
        let groups = self.query.want.groups().then(|| Box::new(groups));
        let _ = self.sender.send(Part {
            rows,
            stats: total,
            groups,
            last: true,
        });
    }

    /// Счётчики новых записей добавляет владелец ответа.
    fn counts(&self) -> bool {
        self.first && self.query.want == Want::Stats
    }

    /// Потоки заканчивают куски вразнобой, а отдавать их нужно от новых к старым.
    fn collect(&self, found: Receiver<Piece>, count: usize) -> (Vec<u32>, Groups) {
        let (mut rows, mut groups) = (Vec::new(), Groups::default());
        let mut pieces = InOrder::default();
        let (mut done, mut shown) = (0, 1);
        for piece in found {
            pieces.put(piece.number, piece);
            while let Some(piece) = pieces.take() {
                done += 1;
                rows.extend(piece.rows);
                if let Some(part) = &piece.groups {
                    groups.merge(part);
                }
                // первый поиск показывает найденное сразу; новые строки отдаются все вместе
                if self.first && !rows.is_empty() {
                    let _ = self.sender.send(Part {
                        rows: std::mem::take(&mut rows),
                        stats: None,
                        groups: None,
                        last: false,
                    });
                }
                // копия групп стоит дорого, поэтому каждая следующая вдвое позже
                if self.first && self.query.want.groups() && done == shown && done < count {
                    shown *= 2;
                    let _ = self.sender.send(Part {
                        rows: Vec::new(),
                        stats: None,
                        groups: Some(Box::new(groups.clone())),
                        last: false,
                    });
                }
            }
        }
        (rows, groups)
    }
}

impl Worker<'_> {
    fn piece(&mut self, from: u32, to: u32) -> Vec<u32> {
        let task = self.task;
        let mut found = Vec::new();
        let mut segment = task.data.segments.partition_point(|s| s.start <= from) - 1;
        let mut at = from;
        while at < to {
            let part = &task.data.segments[segment];
            let end = to.min(part.start + part.rows.len() as u32);
            let rows = &part.rows[(at - part.start) as usize..(end - part.start) as usize];
            found.extend(
                rows.iter()
                    .zip(at..)
                    .filter(|(row, _)| task.query.conditions.iter().all(|c| c.matches(row)))
                    .map(|(_, index)| index),
            );
            at = end;
            segment += 1;
        }
        if self.search.is_some() || !task.tests.is_empty() || task.query.want.groups() {
            found = self.read(found);
        }
        if let Some(stats) = &mut self.stats {
            let rows: Vec<_> = found
                .iter()
                .map(|&index| (index, task.data.row(index)))
                .collect();
            stats.count(rows.iter().map(|(index, row)| (*index, row)));
        }
        found.reverse();
        found
    }

    /// Проверяет то, для чего нужен текст. Соседние записи читаются с диска вместе.
    fn read(&mut self, rows: Vec<u32>) -> Vec<u32> {
        let task = self.task;
        let mut found = Vec::new();
        let mut group: Vec<(u32, Row)> = Vec::new();
        let mut rest = &rows[..];
        while let (Some(&first), false) = (rest.first(), task.cancel.load(Ordering::Relaxed)) {
            let start = task.data.row(first).offset;
            let Some((source, offset)) = task.data.locate(start) else {
                break;
            };
            let mut len = 0;
            group.clear();
            for &index in rest {
                let row = task.data.row(index);
                let end = row.offset + row.len as u64 - start;
                let same = task
                    .data
                    .locate(row.offset)
                    .is_some_and(|(s, _)| s.base == source.base);
                if !group.is_empty() && (end > READ || !same || row.offset - start - len > 1 << 14)
                {
                    break;
                }
                len = end;
                group.push((index, row));
            }
            rest = &rest[group.len()..];
            if source.lost {
                continue;
            }
            let mut buffer = std::mem::take(&mut self.buffer);
            buffer.resize(len as usize, 0);
            let read = read_at(&source.file, &mut buffer, offset).unwrap_or(0);
            let text = |row: &Row| {
                buffer[..read].get(
                    (row.offset - start) as usize..(row.offset - start) as usize + row.len as usize,
                )
            };
            if let Some(search) = self.search {
                keep_found(&mut group, &buffer[..read], start, search);
            }
            if !task.tests.is_empty() || task.query.want.groups() {
                group.retain(|(_, row)| text(row).is_some_and(|text| self.look(source, row, text)));
            }
            // группе нужны числа, а не список записей
            if !task.query.want.groups() {
                found.extend(group.iter().map(|(index, _)| *index));
            }
            self.buffer = buffer;
        }
        found
    }

    /// Разбирает запись тем же форматом, что и при загрузке, проверяет поля и считает группы.
    fn look(&mut self, source: &Source, row: &Row, text: &[u8]) -> bool {
        let task = self.task;
        let Some(reader) = source
            .reader
            .as_ref()
            .filter(|_| row.kind != Kind::Unparsed)
        else {
            return false;
        };
        if self
            .clock
            .as_ref()
            .is_none_or(|(base, _)| *base != source.base)
        {
            // пояс значения не имеет: само время здесь не нужно
            self.clock = Some((
                source.base,
                source.clock(Zone::new(jiff::tz::TimeZone::UTC)),
            ));
        }
        let Some((_, clock)) = &mut self.clock else {
            return false;
        };
        let line = reader.logical(text);
        let Parsed::Record(record) = reader.read(&line, &mut self.scratch, clock) else {
            return false;
        };
        let value = &mut self.value;
        if !task
            .tests
            .iter()
            .all(|test| test.suits(reader, &record, clock, value))
        {
            return false;
        }
        match &task.query.want {
            Want::List | Want::Stats => {}
            Want::Groups(field) => {
                first(reader, &record, field, clock, value);
                self.groups.get_or_insert_default().add(value, row);
            }
            Want::Names => {
                let groups = self.groups.get_or_insert_default();
                self.names.clear();
                let mut add = |name: &str| groups.add_once(name.as_bytes(), row, &mut self.names);
                reader.fields(&record, None, clock, &mut |name, value| {
                    if !is_none(value) {
                        add(name);
                    }
                });
                // у программы они зовутся по-своему, а здесь это одно и то же поле в любом журнале
                [
                    ("size", row.size != NO_SIZE),
                    ("duration", row.duration != NO_DURATION),
                ]
                .iter()
                .filter(|(_, has)| *has)
                .for_each(|(name, _)| add(name));
            }
        }
        true
    }
}

/// Оставляет записи, в которых есть искомое. Весь прочитанный кусок просматривается за один проход, а не каждая
/// запись отдельно: на коротких строках это вдвое быстрее (так же ищет ripgrep).
fn keep_found(rows: &mut Vec<(u32, Row)>, text: &[u8], start: u64, search: &Finder) {
    let mut kept = 0;
    let mut next = 0;
    let mut at = 0;
    while next < rows.len()
        && let Some(hit) = search.find_at(text, at)
    {
        let place = |row: &Row| {
            (
                (row.offset - start) as usize,
                (row.offset - start) as usize + row.len as usize,
            )
        };
        while next < rows.len() && place(&rows[next].1).1 <= hit.0 {
            next += 1;
        }
        let Some((from, to)) = rows.get(next).map(|(_, row)| place(row)) else {
            break;
        };
        if from <= hit.0 && hit.1 <= to {
            rows[kept] = rows[next];
            kept += 1;
            next += 1;
            // в записи уже найдено: дальше со следующей
            at = to;
        } else {
            // между отобранными записями или на границе
            at = (hit.0 + 1).max(from.min(text.len()));
        }
        if at > text.len() {
            break;
        }
    }
    rows.truncate(kept);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Проход по куску находит те же записи, что и поиск в каждой отдельно.
    #[test]
    fn block_search_equals_row_search() {
        let mut seed = 7u64;
        let mut random = |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for round in 0..2000 {
            let mut text = Vec::new();
            let mut rows = Vec::new();
            for index in 0..random(30) as u32 {
                let from = text.len();
                for _ in 0..random(12) {
                    text.extend_from_slice(
                        [
                            &b"a"[..],
                            b"b",
                            b"ab",
                            b"\xd1",
                            b"\xd1\x87",
                            b"%D1%87",
                            b" ",
                            b"\nab",
                        ][random(8) as usize],
                    );
                }
                // часть строк не отобрана: найденное в них не считается
                if random(3) > 0 {
                    let mut row = Row::new(from as u64 + 100, 0, Kind::Message);
                    row.len = (text.len() - from) as u32;
                    rows.push((index, row));
                }
                text.push(b'\n');
            }
            let search = Finder::new(["ab", "Ч", "a", "bab"][round % 4]).unwrap();
            let want: Vec<u32> = rows
                .iter()
                .filter(|(_, r)| {
                    search.is_match(&text[r.offset as usize - 100..][..r.len as usize])
                })
                .map(|r| r.0)
                .collect();
            keep_found(&mut rows, &text, 100, &search);
            assert_eq!(
                rows.iter().map(|r| r.0).collect::<Vec<_>>(),
                want,
                "{:?}",
                String::from_utf8_lossy(&text)
            );
        }
    }
}
