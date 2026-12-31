//! Счётчики по значениям: сколько записей, ошибок, байт и времени у каждого клиента, адреса или любого поля.

use super::chunks::Chunks;
use super::names::Interner;
use super::row::{ATTACKS, Row};
use super::{parallel, threads};
use crate::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME, micros, pack};
use hashbrown::HashMap;

/// Счётчики одного клиента, URL, источника и т. д.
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

/// Счётчики по номерам строк из `Interner`. Номер 0 («нет значения») считается только в `Groups`.
#[derive(Clone, Default)]
pub struct Keys {
    list: Chunks<Key>,
    /// У отбора: место счётчика по номеру и номер по месту. Когда разных строк миллионы, а отобрано немного,
    /// массив на все номера в каждом потоке занял бы гигабайты.
    places: Option<HashMap<u32, u32, foldhash::fast::FixedState>>,
    ids: Vec<u32>,
    unique: u64,
}

/// Больше счётчиков просматривается в несколько потоков.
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
        let key = self.list.get_mut(place).expect("место есть");
        // спрашивают счётчик, только чтобы что-то в него добавить
        self.unique += (key.count == 0) as u64;
        key
    }

    #[inline]
    pub fn add(&mut self, id: u32, row: &Row, error: bool) {
        if id != 0 {
            self.at(id).add(row, error);
        }
    }

    /// `map`: новые номера; без них номера общие.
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

    /// Все, что встретились.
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

    /// Проходит по всем счётчикам. `trim` убирает лишнее и из каждой части, и из общего ответа.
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

    /// Номера с наибольшим значением из тех, что подходят. При равенстве раньше тот, кто раньше встретился: номера
    /// раздаются по порядку записей, поэтому порядок не прыгает ни между кадрами, ни между запусками.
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

    /// Сколько разных значений встретилось.
    pub fn unique(&self) -> u64 {
        self.unique
    }
}

/// Оставляет `limit` первых, их порядок не важен.
fn cut<T>(found: &mut Vec<T>, limit: usize, order: impl Fn(&T, &T) -> std::cmp::Ordering) {
    if limit > 0 && found.len() > limit {
        found.select_nth_unstable_by(limit - 1, order);
        found.truncate(limit);
    }
}

/// Счётчики по значениям одного поля: строятся по запросу, проходом по тексту записей.
#[derive(Clone, Default)]
pub struct Groups {
    pub names: Interner,
    pub keys: Keys,
    /// Записи со значениями, которые уже не поместились, см. `MOST_BYTES`.
    pub other: u64,
}

/// Больше текста значений не хранится: у поля вроде тела запроса они почти все разные.
const MOST_BYTES: usize = 512 << 20;

impl Groups {
    pub fn add(&mut self, value: &[u8], row: &Row) {
        let id = self.names.intern(value);
        self.keys.at(id).add(row, row.is_error());
    }

    /// Имя, которое встретилось в записи дважды, считается один раз. `seen`: номера имён этой записи.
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

    /// Сколько разных значений, вместе с «нет значения».
    pub fn count(&self) -> u64 {
        self.keys.unique()
    }

    pub fn get(&self, value: &[u8]) -> Key {
        self.names
            .find(value)
            .map_or_else(Key::default, |id| self.keys.get(id))
    }
}
