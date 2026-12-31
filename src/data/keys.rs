//! Counters by value: how many records, errors, bytes and how much time each client, address or any field has.

use super::chunks::Chunks;
use super::names::Interner;
use super::row::{ATTACKS, Row};
use super::{parallel, threads};
use crate::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME, micros, pack};
use hashbrown::HashMap;

/// Counters of one client, URL, source and so on.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub count: u64,
    pub errors: u64,
    pub bytes: u64,
    pub first: i64,
    pub last: i64,
    pub duration_sum: u64,
    pub durations: u64,
    pub duration_max: u32,
    pub attacks: u32,
    pub logins: u32,
    pub flags: u16,
}

impl Default for Key {
    fn default() -> Self {
        Key {
            count: 0,
            errors: 0,
            bytes: 0,
            first: i64::MAX,
            last: NO_TIME,
            duration_sum: 0,
            durations: 0,
            duration_max: 0,
            attacks: 0,
            logins: 0,
            flags: 0,
        }
    }
}

impl Key {
    #[inline]
    fn add(&mut self, row: &Row, error: bool) {
        self.count += 1;
        self.errors += error as u64;
        if row.size != NO_SIZE {
            self.bytes += row.size;
        }
        if row.time != NO_TIME {
            self.first = self.first.min(row.time);
            self.last = self.last.max(row.time);
        }
        if row.duration != NO_DURATION {
            self.duration_sum += micros(row.duration);
            self.durations += 1;
            self.duration_max = self.duration_max.max(row.duration);
        }
        self.attacks += (row.flags & ATTACKS != 0) as u32;
        self.logins += row.is_attempt() as u32;
        self.flags |= row.flags;
    }

    fn merge(&mut self, other: &Key) {
        self.count += other.count;
        self.errors += other.errors;
        self.bytes += other.bytes;
        self.first = self.first.min(other.first);
        self.last = self.last.max(other.last);
        self.duration_sum += other.duration_sum;
        self.durations += other.durations;
        self.duration_max = self.duration_max.max(other.duration_max);
        self.attacks += other.attacks;
        self.logins += other.logins;
        self.flags |= other.flags;
    }

    pub fn average(&self) -> Option<u32> {
        (self.durations > 0).then(|| pack(self.duration_sum / self.durations))
    }
}

/// Counters by the numbers of strings from `Interner`. Number 0 ("no value") is counted only in `Groups`.
#[derive(Clone, Default)]
pub struct Keys {
    list: Chunks<Key>,
    /// For a selection: the place of a counter by its number and the number by the place. When there are millions of
    /// different strings and few are selected, an array for all numbers in every thread would take gigabytes.
    places: Option<HashMap<u32, u32, foldhash::fast::FixedState>>,
    ids: Vec<u32>,
    unique: u64,
}

/// More counters are looked through in several threads.
const MANY: usize = 1 << 18;

impl Keys {
    pub fn sparse() -> Keys {
        Keys {
            places: Some(HashMap::default()),
            ..Keys::default()
        }
    }

    #[inline]
    fn at(&mut self, id: u32) -> &mut Key {
        let place = match &mut self.places {
            None => id,
            Some(places) => *places.entry(id).or_insert_with(|| {
                self.ids.push(id);
                self.ids.len() as u32 - 1
            }),
        } as usize;
        if self.list.get(place).is_none() {
            self.list.grow(place + 1, Key::default());
        }
        let key = self.list.get_mut(place).expect("the place exists");
        // a counter is asked for only to add something to it
        self.unique += (key.count == 0) as u64;
        key
    }

    #[inline]
    pub fn add(&mut self, id: u32, row: &Row, error: bool) {
        if id != 0 {
            self.at(id).add(row, error);
        }
    }

    /// `map`: new numbers; without them the numbers are common.
    pub fn merge(&mut self, other: &Keys, map: Option<&[u32]>) {
        for (id, key) in other.iter() {
            self.at(map.map_or(id, |map| map[id as usize])).merge(key);
        }
    }

    pub fn get(&self, id: u32) -> Key {
        let place = match &self.places {
            None => Some(id),
            Some(places) => places.get(&id).copied(),
        };
        place
            .and_then(|place| self.list.get(place as usize))
            .copied()
            .unwrap_or_default()
    }

    /// All that occurred.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Key)> {
        self.list
            .parts()
            .flat_map(|(start, part)| self.part(start, part))
    }

    fn part<'a>(&'a self, start: usize, part: &'a [Key]) -> impl Iterator<Item = (u32, &'a Key)> {
        part.iter()
            .enumerate()
            .filter(|(_, key)| key.count > 0)
            .map(move |(at, key)| {
                (
                    if self.places.is_some() {
                        self.ids[start + at]
                    } else {
                        (start + at) as u32
                    },
                    key,
                )
            })
    }

    /// Goes through all counters. `trim` removes the surplus both from each part and from the common answer.
    pub fn pick<T: Send>(
        &self,
        each: impl Fn(u32, &Key) -> Option<T> + Sync,
        trim: impl Fn(&mut Vec<T>) + Sync,
    ) -> Vec<T> {
        let parts: Vec<_> = self.list.parts().collect();
        let size = if self.list.len() < MANY {
            parts.len().max(1)
        } else {
            parts.len().div_ceil(threads())
        };
        let tasks: Vec<_> = parts.chunks(size).collect();
        let found = parallel(tasks.len(), |numbers| {
            let mut found = Vec::new();
            for &(start, part) in numbers.flat_map(|number| tasks[number]) {
                found.extend(self.part(start, part).filter_map(|(id, key)| each(id, key)));
                trim(&mut found);
            }
            found
        });
        let mut found: Vec<T> = found.into_iter().flatten().collect();
        trim(&mut found);
        found
    }

    /// The numbers with the largest value among those that fit. Of equals the one met earlier goes first: numbers are
    /// given in the order of records, so the order jumps neither between frames nor between runs.
    pub fn sorted(
        &self,
        limit: usize,
        value: impl Fn(&Key) -> u64 + Sync,
        suits: impl Fn(u32) -> bool + Sync,
    ) -> Vec<u32> {
        let order = |a: &(u64, u32), b: &(u64, u32)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        let mut found = self.pick(
            |id, key| Some((value(key), id)).filter(|(value, _)| *value > 0 && suits(id)),
            |found| cut(found, limit, order),
        );
        found.sort_unstable_by(order);
        found.into_iter().map(|(_, id)| id).collect()
    }

    pub fn by_name(
        &self,
        names: &Interner,
        limit: usize,
        suits: impl Fn(u32) -> bool + Sync,
    ) -> Vec<u32> {
        let order = |a: &u32, b: &u32| names.get(*a).cmp(names.get(*b));
        let mut found = self.pick(
            |id, _| Some(id).filter(|id| suits(*id)),
            |found| cut(found, limit, order),
        );
        found.sort_unstable_by(order);
        found
    }

    /// How many different values occurred.
    pub fn unique(&self) -> u64 {
        self.unique
    }
}

/// Keeps the first `limit`, their order does not matter.
fn cut<T>(found: &mut Vec<T>, limit: usize, order: impl Fn(&T, &T) -> std::cmp::Ordering) {
    if limit > 0 && found.len() > limit {
        found.select_nth_unstable_by(limit - 1, order);
        found.truncate(limit);
    }
}

/// Counters by the values of one field: built on request, going through the text of the records.
#[derive(Clone, Default)]
pub struct Groups {
    pub names: Interner,
    pub keys: Keys,
    /// Records with values that did not fit any more, see `MOST_BYTES`.
    pub other: u64,
}

/// No more text of values is kept: a field like the request body has almost all of them different.
const MOST_BYTES: usize = 512 << 20;

impl Groups {
    pub fn add(&mut self, value: &[u8], row: &Row) {
        let id = self.names.intern(value);
        self.keys.at(id).add(row, row.is_error());
    }

    /// A name that occurs in a record twice is counted once. `seen`: numbers of the names of this record.
    pub fn add_once(&mut self, name: &[u8], row: &Row, seen: &mut Vec<u32>) {
        let id = self.names.intern(name);
        if !seen.contains(&id) {
            seen.push(id);
            self.keys.at(id).add(row, row.is_error());
        }
    }

    pub fn merge(&mut self, other: &Groups) {
        self.other += other.other;
        if self.names.size() < MOST_BYTES {
            let map = self.names.absorb(&other.names);
            self.keys.merge(&other.keys, Some(&map));
            return;
        }
        for (id, key) in other.keys.iter() {
            match self.names.find(other.names.get(id)) {
                Some(id) => self.keys.at(id).merge(key),
                None => self.other += key.count,
            }
        }
    }

    /// How many different values, including "no value".
    pub fn count(&self) -> u64 {
        self.keys.unique()
    }

    pub fn get(&self, value: &[u8]) -> Key {
        self.names
            .find(value)
            .map_or_else(Key::default, |id| self.keys.get(id))
    }
}
