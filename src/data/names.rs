//! Строки без повторов: общий буфер байт и номер вместо каждой строки. Своя таблица у каждого столбца записи.

use super::chunks::Chunks;
use super::row::{Column, Row};
use foldhash::fast::FixedState;
use hashbrown::HashTable;
use std::hash::BuildHasher;

/// Один и тот же хеш во всех потоках: при слиянии пачек он не считается заново.
const HASHER: FixedState = FixedState::with_seed(0x006c_6f67_7574_696c);

/// Кусок текста. Более длинная строка занимает свой.
const TEXT: usize = 1 << 20;
/// Когда строк больше, таблица делится: рост одной таблицы на миллионы строк останавливал бы экран.
const LARGE: usize = 1 << 16;
const TABLES: usize = 256;

#[derive(Clone, Copy)]
struct Entry {
    hash: u32,
    part: u32,
    start: u32,
    len: u32,
}

impl Entry {
    fn text<'a>(&self, texts: &'a [Vec<u8>]) -> &'a [u8] {
        &texts[self.part as usize][self.start as usize..][..self.len as usize]
    }
}

/// Номер 0 всегда означает «значения нет».
#[derive(Clone)]
pub struct Interner {
    texts: Vec<Vec<u8>>,
    entries: Chunks<Entry>,
    tables: Vec<HashTable<u32>>,
    size: usize,
}

impl Default for Interner {
    fn default() -> Self {
        let mut new = Interner {
            texts: vec![Vec::new()],
            entries: Chunks::default(),
            tables: vec![HashTable::new()],
            size: 0,
        };
        new.intern(b"");
        new
    }
}

/// Таблице нужны все 64 бита.
fn wide(hash: u32) -> u64 {
    (hash as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn hash(value: &[u8]) -> u32 {
    (HASHER.hash_one(value) >> 32) as u32
}

impl Interner {
    #[inline]
    pub fn intern(&mut self, value: &[u8]) -> u32 {
        self.intern_hashed(hash(value), value)
    }

    #[inline]
    fn intern_hashed(&mut self, hash: u32, value: &[u8]) -> u32 {
        if let Some(id) = self.find_hashed(hash, value) {
            return id;
        }
        self.insert(hash, value)
    }

    fn insert(&mut self, hash: u32, value: &[u8]) -> u32 {
        let id = self.entries.len() as u32;
        if self
            .texts
            .last()
            .is_none_or(|last| !last.is_empty() && last.len() + value.len() > TEXT)
        {
            self.texts.push(Vec::with_capacity(TEXT.max(value.len())));
        }
        let part = self.texts.len() - 1;
        let text = &mut self.texts[part];
        self.entries.push(Entry {
            hash,
            part: part as u32,
            start: text.len() as u32,
            len: value.len() as u32,
        });
        text.extend_from_slice(value);
        self.size += value.len();
        if self.tables.len() == 1 && self.entries.len() > LARGE {
            self.tables = vec![HashTable::new(); TABLES];
            for id in 0..id {
                self.place(id);
            }
        }
        self.place(id);
        id
    }

    #[inline]
    fn table(&self, wide: u64) -> usize {
        // таблиц всегда степень двойки
        (wide >> 48) as usize & (self.tables.len() - 1)
    }

    fn place(&mut self, id: u32) {
        let entries = &self.entries;
        let hash = |id: u32| wide(entries.get(id as usize).map_or(0, |e| e.hash));
        let own = hash(id);
        let table = self.table(own);
        self.tables[table].insert_unique(own, id, |&id| hash(id));
    }

    #[inline]
    fn find_hashed(&self, hash: u32, value: &[u8]) -> Option<u32> {
        let wide = wide(hash);
        let same = |id: &u32| {
            self.entries
                .get(*id as usize)
                .is_some_and(|e| e.hash == hash && e.text(&self.texts) == value)
        };
        self.tables[self.table(wide)].find(wide, same).copied()
    }

    /// Переносит все строки `other` сюда; ответ: новый номер для каждого старого.
    pub fn absorb(&mut self, other: &Interner) -> Vec<u32> {
        let entries = other.entries.parts().flat_map(|(_, part)| part);
        entries
            .map(|entry| self.intern_hashed(entry.hash, entry.text(&other.texts)))
            .collect()
    }

    pub fn find(&self, value: &[u8]) -> Option<u32> {
        self.find_hashed(hash(value), value)
    }

    pub fn get(&self, id: u32) -> &[u8] {
        self.entries
            .get(id as usize)
            .map_or(b"", |entry| entry.text(&self.texts))
    }

    /// Сколько байт занимает текст.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Вместе с пустой строкой, номер 0.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Все повторяющиеся тексты записей.
#[derive(Default)]
pub struct Names([Interner; Column::COUNT]);

/// Новые номера строк пачки, по столбцам.
pub type IdMap = [Vec<u32>; Column::COUNT];

/// Больше разных ботов не различается: имя себе они выбирают сами.
const BOTS: usize = 4096;
const OTHER_BOTS: &[u8] = b"Other bots";

impl std::ops::Index<Column> for Names {
    type Output = Interner;

    fn index(&self, column: Column) -> &Interner {
        &self.0[column as usize]
    }
}

impl std::ops::IndexMut<Column> for Names {
    fn index_mut(&mut self, column: Column) -> &mut Interner {
        &mut self.0[column as usize]
    }
}

impl Names {
    /// Сколько всего разных строк.
    pub fn count(&self) -> usize {
        self.0.iter().map(Interner::len).sum()
    }

    pub fn bot(&mut self, name: &[u8]) -> u32 {
        let bots = &mut self[Column::Bot];
        let same = |id: &u32| bots.get(*id).eq_ignore_ascii_case(name);
        match bots
            .find(name)
            .or_else(|| (0..bots.len() as u32).find(same))
        {
            Some(id) => id,
            None => bots.intern(if bots.len() < BOTS { name } else { OTHER_BOTS }),
        }
    }

    pub fn absorb(&mut self, other: &Names) -> IdMap {
        std::array::from_fn(|column| {
            if column == Column::Bot as usize {
                let bots = &other[Column::Bot];
                return (0..bots.len() as u32)
                    .map(|id| self.bot(bots.get(id)))
                    .collect();
            }
            self.0[column].absorb(&other.0[column])
        })
    }
}

/// Номера строк пачки меняются на общие.
pub fn renumber(row: &mut Row, map: &IdMap) {
    let [who, what] = row.kind.columns();
    row.who = map[who as usize][row.who as usize];
    row.what = map[what as usize][row.what as usize];
    row.agent = map[Column::Agent as usize][row.agent as usize];
    row.host = map[Column::Host as usize][row.host as usize];
    row.bot = map[Column::Bot as usize][row.bot as usize] as u16;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_value_has_its_own_number() {
        let value = |i: usize| {
            if i % 40_000 == 7 {
                vec![b'x'; TEXT + i]
            } else {
                format!("value {i}").into_bytes()
            }
        };
        let (mut one, mut two) = (Interner::default(), Interner::default());
        let count = LARGE * 2;
        for i in 0..count {
            assert_eq!(one.intern(&value(i)), i as u32 + 1);
            two.intern(&value(count - 1 - i));
        }
        assert!((0..count).all(|i| one.intern(&value(i)) == i as u32 + 1 && one.get(i as u32 + 1) == value(i)));
        let map = two.absorb(&one);
        assert_eq!((two.len(), two.size()), (one.len(), one.size()));
        assert!((0..count).all(|i| two.get(map[i + 1]) == value(i) && two.find(&value(i)) == Some(map[i + 1])));
        assert_eq!(
            (one.find(b"no such value"), one.get(0), one.get(u32::MAX)),
            (None, &b""[..], &b""[..])
        );
    }
}
