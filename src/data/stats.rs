//! Все счётчики программы. Единственное место, где записи превращаются в числа: им пользуются и загрузка (по пачке
//! в каждом потоке), и отбор (по уже загруженным строкам).

use super::keys::Keys;
use super::names::IdMap;
use super::row::{Column, Kind, Row};
use crate::format::meaning::{Level, NO_DURATION, NO_SIZE, NO_TIME, micros, pack};
use hashbrown::HashMap;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Сколько самых медленных запросов помнить.
pub const SLOWEST: usize = 200;
/// «Медленный» запрос, как и раньше: дольше секунды.
pub const SLOW_US: u32 = 1_000_000;

/// Гистограмма длительностей с логарифмической шкалой: 128 делений на каждую степень двойки, ошибка меньше 1%.
#[derive(Clone)]
pub struct Histogram {
    buckets: Vec<u64>,
    pub count: u64,
    pub sum: u64,
    pub min: u32,
    pub max: u32,
    pub slow: u64,
}

/// Самое большое, что бывает после `pack`, меньше 2^41 микросекунд.
const BUCKETS: usize = 128 + 34 * 128;

impl Default for Histogram {
    fn default() -> Self {
        Histogram {
            buckets: vec![0; BUCKETS],
            count: 0,
            sum: 0,
            min: u32::MAX,
            max: 0,
            slow: 0,
        }
    }
}

impl Histogram {
    #[inline]
    fn add(&mut self, packed: u32) {
        let value = micros(packed);
        let index = if value < 128 {
            value as usize
        } else {
            let power = 63 - value.leading_zeros() as usize;
            128 + (power - 7) * 128 + ((value >> (power - 7)) & 127) as usize
        };
        self.buckets[index] += 1;
        self.count += 1;
        self.sum += value;
        self.min = self.min.min(packed);
        self.max = self.max.max(packed);
        self.slow += (packed > SLOW_US) as u64;
    }

    fn merge(&mut self, other: &Histogram) {
        if other.count == 0 {
            return;
        }
        self.buckets
            .iter_mut()
            .zip(&other.buckets)
            .for_each(|(a, b)| *a += b);
        self.count += other.count;
        self.sum += other.sum;
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        self.slow += other.slow;
    }

    /// Значение, не больше которого `share` всех длительностей.
    pub fn percentile(&self, share: f64) -> Option<u32> {
        let rank = ((self.count as f64 * share).ceil() as u64).max(1);
        let mut seen = 0;
        for (index, &count) in self.buckets.iter().enumerate() {
            seen += count;
            if seen >= rank {
                let value = if index < 128 {
                    index as u64
                } else {
                    let (power, step) = ((index - 128) / 128, ((index - 128) % 128) as u64);
                    // середина деления
                    ((128 + step) << power) + ((1u64 << power) >> 1)
                };
                return Some(pack(value).clamp(self.min, self.max));
            }
        }
        None
    }

    pub fn average(&self) -> Option<u32> {
        (self.count > 0).then(|| pack(self.sum / self.count))
    }
}

/// Одна секунда времени.
#[derive(Clone, Copy, Default, Debug)]
pub struct Second {
    pub count: u64,
    pub errors: u64,
    pub bytes: u64,
}

impl Second {
    pub fn merge(&mut self, other: &Second) {
        self.count += other.count;
        self.errors += other.errors;
        self.bytes += other.bytes;
    }
}

#[derive(Clone)]
pub struct Stats {
    pub requests: u64,
    pub messages: u64,
    pub unparsed: u64,
    pub keys: [Keys; Column::COUNT],
    pub statuses: Vec<u64>,
    pub methods: [u64; 256],
    pub levels: [u64; 8],
    /// По битам `Row::flags`.
    pub attacks: [u64; 16],
    pub bytes: u64,
    /// У скольких записей известен размер и у скольких статус: чтобы не выдавать «нет данных» за ноль.
    pub sizes: u64,
    pub with_status: u64,
    pub durations: Histogram,
    slowest: BinaryHeap<Reverse<(u32, u32)>>,
    pub seconds: HashMap<i64, Second, foldhash::fast::FixedState>,
    pub first: i64,
    pub last: i64,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            requests: 0,
            messages: 0,
            unparsed: 0,
            keys: Default::default(),
            statuses: vec![0; 1000],
            methods: [0; 256],
            levels: [0; 8],
            attacks: [0; 16],
            bytes: 0,
            sizes: 0,
            with_status: 0,
            durations: Histogram::default(),
            slowest: BinaryHeap::new(),
            seconds: HashMap::default(),
            first: i64::MAX,
            last: NO_TIME,
        }
    }
}

impl std::ops::Index<Column> for Stats {
    type Output = Keys;

    fn index(&self, column: Column) -> &Keys {
        &self.keys[column as usize]
    }
}

/// Разных строк больше: в отборе счётчики хранятся только для тех, что встретились.
const WIDE: usize = 1 << 16;

impl Stats {
    /// Счётчики для отбора из записей, где столько разных строк.
    pub fn for_query(names: usize) -> Stats {
        let keys = std::array::from_fn(|_| {
            if names > WIDE {
                Keys::sparse()
            } else {
                Keys::default()
            }
        });
        Stats {
            keys,
            ..Stats::default()
        }
    }

    /// Считает серию записей. Номер это номер записи в `Store` (или в пачке, тогда его поправит `merge`).
    pub fn count<'r>(&mut self, rows: impl IntoIterator<Item = (u32, &'r Row)>) {
        // соседние записи почти всегда из одной секунды, поэтому она копится отдельно
        let mut current = (NO_TIME, Second::default());
        for (index, row) in rows {
            let error = row.is_error();
            if let Some(second) = self.add(index, row, error) {
                if current.0 != second {
                    self.add_second(current);
                    current = (second, Second::default());
                }
                current.1.merge(&Second {
                    count: 1,
                    errors: error as u64,
                    bytes: if row.size == NO_SIZE { 0 } else { row.size },
                });
            }
        }
        self.add_second(current);
    }

    fn add_second(&mut self, (second, sum): (i64, Second)) {
        if sum.count > 0 {
            self.seconds.entry(second).or_default().merge(&sum);
        }
    }

    /// Ответ: секунда записи, если время известно.
    #[inline]
    fn add(&mut self, index: u32, row: &Row, error: bool) -> Option<i64> {
        match row.kind {
            Kind::Request => {
                self.requests += 1;
                self.methods[row.verb as usize] += 1;
            }
            Kind::Message => {
                self.messages += 1;
                self.levels[(row.verb & 7) as usize] += 1;
            }
            Kind::Unparsed => {
                self.unparsed += 1;
                return None;
            }
        }
        for (column, id) in row.columns() {
            self.keys[column as usize].add(id, row, error);
        }
        if row.status != 0 {
            self.with_status += 1;
            self.statuses[(row.status as usize).min(999)] += 1;
        }
        let mut flags = row.flags;
        while flags != 0 {
            self.attacks[flags.trailing_zeros() as usize] += 1;
            flags &= flags - 1;
        }
        if row.size != NO_SIZE {
            self.sizes += 1;
            self.bytes += row.size;
        }
        if row.duration != NO_DURATION {
            self.durations.add(row.duration);
            self.add_slow(row.duration, index);
        }
        (row.time != NO_TIME).then(|| {
            self.first = self.first.min(row.time);
            self.last = self.last.max(row.time);
            row.time.div_euclid(1000)
        })
    }

    #[inline]
    fn add_slow(&mut self, duration: u32, index: u32) {
        if self.slowest.len() < SLOWEST {
            self.slowest.push(Reverse((duration, index)));
        } else if let Some(mut least) = self.slowest.peek_mut()
            && least.0.0 < duration
        {
            *least = Reverse((duration, index));
        }
    }

    /// `map`: новые номера строк; без него номера уже общие, так складываются части одного запроса.
    pub fn merge(&mut self, other: &Stats, map: Option<&IdMap>, base: u32) {
        self.requests += other.requests;
        self.messages += other.messages;
        self.unparsed += other.unparsed;
        for (column, (keys, new)) in self.keys.iter_mut().zip(&other.keys).enumerate() {
            keys.merge(new, map.map(|map| &map[column][..]));
        }
        let add = |to: &mut [u64], from: &[u64]| to.iter_mut().zip(from).for_each(|(a, b)| *a += b);
        add(&mut self.statuses, &other.statuses);
        add(&mut self.methods, &other.methods);
        add(&mut self.levels, &other.levels);
        add(&mut self.attacks, &other.attacks);
        self.bytes += other.bytes;
        self.sizes += other.sizes;
        self.with_status += other.with_status;
        self.durations.merge(&other.durations);
        for Reverse((duration, index)) in &other.slowest {
            self.add_slow(*duration, base + index);
        }
        for (&second, sum) in &other.seconds {
            self.seconds.entry(second).or_default().merge(sum);
        }
        self.first = self.first.min(other.first);
        self.last = self.last.max(other.last);
    }

    pub fn records(&self) -> u64 {
        self.requests + self.messages
    }

    /// Номера самых медленных записей, от самой медленной.
    pub fn slowest(&self) -> Vec<u32> {
        let mut rows: Vec<_> = self.slowest.iter().map(|r| r.0).collect();
        rows.sort_unstable_by(|a, b| b.cmp(a));
        rows.into_iter().map(|(_, index)| index).collect()
    }

    /// Сколько секунд прошло от первой записи до последней, не меньше одной.
    pub fn span_seconds(&self) -> Option<f64> {
        (self.last != NO_TIME).then(|| ((self.last - self.first) as f64 / 1000.0).max(1.0))
    }

    /// Ответы с ошибкой и сообщения об ошибках.
    pub fn errors(&self) -> u64 {
        self.statuses[400..].iter().sum::<u64>()
            + self.levels[Level::Error as usize..].iter().sum::<u64>()
    }

    pub fn status_class(&self, class: usize) -> u64 {
        self.statuses[class * 100..class * 100 + 100].iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Запрос может длиться и часы: порядок и значения сохраняются.
    #[test]
    fn long_durations() {
        let hour = 3_600_000_000u64;
        let values = [
            0,
            999,
            (1u64 << 31) - 1,
            (1u64 << 31),
            2 * hour,
            5 * hour + 1_000,
            24 * hour,
            500 * hour,
        ];
        let packed = values.map(pack);
        assert!(packed.is_sorted() && packed.iter().all(|p| *p != NO_DURATION));
        assert!(values.iter().zip(packed).all(|(v, p)| v - micros(p) < 1000));
        assert!(pack(u64::MAX) < NO_DURATION);
        let mut histogram = Histogram::default();
        packed.iter().for_each(|p| histogram.add(*p));
        histogram.add(pack(u64::MAX));
        let p60 = micros(histogram.percentile(0.6).unwrap()) as f64 / (5 * hour) as f64;
        assert!((0.99..1.01).contains(&p60), "{p60}");
    }
}
