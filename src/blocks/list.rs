//! Выделение, прокрутка, порядок и поиск в списке. Как он выглядит, здесь не известно.

use crate::data::condition::Condition;
use serde::Deserialize;

/// То, что можно выделить, открыть, скопировать или сделать фильтром.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    /// Запись по номеру.
    Row(u32),
    Group(Condition),
    /// Строка окна или файл: просто по порядку.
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
    Last,
    Name,
    /// Записи от самой долгой.
    Duration,
}

#[derive(Default)]
pub struct List {
    /// Выделенное: при обновлении данных оно остаётся выделенным, даже если сдвинулось.
    pub selected: Option<Item>,
    pub at: usize,
    pub offset: usize,
    /// Пользователь сам выбрал строку. До этого выделена первая, какой бы она ни была.
    pub touched: bool,
    pub sort: Sort,
    /// Что искать: в таблице по названию, в записях по тексту.
    pub find: String,
    pub len: usize,
    /// Сколько строк видно; до первого рисования неизвестно.
    pub page: usize,
}

impl List {
    /// Ставит выделение после того, как список изменился. `position` ищет прежнюю строку на новом месте.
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
            // строка остаётся на том же месте экрана
            self.offset = (self.offset + at).saturating_sub(self.at);
            self.at = at;
        }
        self.at = self.at.min(len.saturating_sub(1));
        self.selected = item(self.at);
    }

    /// Список, строки которого не двигаются.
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

    /// Прокрутка идёт за выделением. Ответ: какая строка сверху.
    pub fn scroll(&mut self, page: usize) -> usize {
        self.page = page;
        self.offset = self.offset.min(self.len.saturating_sub(page));
        // за концом списка: ничего не выделено
        if self.at < self.len {
            self.offset = self
                .offset
                .min(self.at)
                .max((self.at + 1).saturating_sub(page));
        }
        self.offset
    }
}
