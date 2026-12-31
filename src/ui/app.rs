//! Состояние экрана и всё управление. Рисование в `draw`.

use super::input::{self, Action, Clicks, KEYS};
use super::theme::Theme;
use super::widget::Place;
use super::windows::{Answer, Choice, Chooser, Record, formats};
use crate::blocks::answers::Answers;
use crate::blocks::list::{Item, List, Sort};
use crate::blocks::page::{Asked, Page, REFRESH};
use crate::blocks::series::day_name;
use crate::blocks::table::columns;
use crate::blocks::{Show, table::By};
use crate::data::condition::{Condition, HOW, YES, parse, show};
use crate::data::load::{self, Count, Event, Loading};
use crate::data::open::Input;
use crate::data::row::{Column, Kind};
use crate::data::stats::Stats;
use crate::data::view::{Query, Want};
use crate::format::COMMON;
use crate::format::time::Zone;
use crate::mode::{AUTO, Settings};
use crate::text::{clean, count, number, size};
use anyhow::Result;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use std::cmp::Reverse;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Буфер обмена: в тестах подменяется. Ответ: что произошло, для сообщения на экране.
pub type Clipboard = Box<dyn FnMut(&str) -> Result<&'static str, String>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Loading,
    Live,
    Ended,
}

pub struct Progress {
    pub stage: Stage,
    pub total: u64,
    pub read: u64,
    pub started: Instant,
    /// Сколько записей пришло за последние секунды: (когда, сколько всего было).
    pace: VecDeque<(Instant, u64)>,
    /// В прошлый раз скорость была не нулевой.
    moving: bool,
}

/// Куда попадают буквы.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Typing {
    Find,
    /// Условие словами: `apikey = X`.
    Filter,
}

/// Что выбирают в окне поверх экрана.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choosing {
    Format,
    /// По какому полю сложить таблицу.
    Field,
    Help,
}

pub enum Window {
    Record(Record),
    /// Всё о выбранном: клиенте, адресе, коде, отрезке времени.
    Page(Page),
}

#[derive(Clone, Copy)]
pub enum Hit {
    Tab(usize),
    Block(usize),
    Record,
}

/// Сколько времени подряд складываются пачки, прежде чем снова посмотреть на клавиши.
const MERGE: Duration = Duration::from_millis(8);
const TOAST: Duration = Duration::from_secs(2);

/// Какая страница видна: номер вкладки и сколько над ней окон.
type Shown = (usize, usize);

pub struct App {
    pub answers: Answers,
    loading: Loading,
    settings: Settings,
    pub progress: Progress,
    pub title: String,
    pub format: String,
    pub theme: Theme,
    pub tabs: Vec<Page>,
    pub tab: usize,
    pub windows: Vec<Window>,
    /// Какие блоки сейчас на экране: остальным считать незачем.
    pub visible: (Shown, Vec<usize>),
    /// Место под блоки: ширина и высота.
    pub room: (u16, u16),
    pub filter: Vec<Condition>,
    /// Счётчики всего отобранного фильтром: для шапки.
    pub whole: Asked,
    /// Меняется, когда экран должен обновиться не дожидаясь срока.
    pub generation: u64,
    /// Готовые пачки ещё ждут: на них не хватило времени.
    pub behind: bool,
    pub typing: Option<Typing>,
    /// Набранное условие фильтра.
    pub entry: String,
    pub chooser: Option<(Choosing, Chooser)>,
    /// Какие поля есть в журнале: считается, пока открыт их список.
    names: Asked,
    /// Прочитано не всё.
    pub warning: Option<String>,
    pub paused: bool,
    pub toast: Option<(String, bool, Instant)>,
    /// Сколько места для текста в окне записи.
    pub text_width: usize,
    pub hits: Vec<(Place, Hit)>,
    clipboard: Clipboard,
    clicks: Clicks,
    pub failed: Option<String>,
    quit: bool,
}

/// Страница, которая видна или лежит под окном записи.
pub fn top_page<'a>(windows: &'a mut [Window], tab: &'a mut Page) -> &'a mut Page {
    windows
        .iter_mut()
        .rev()
        .find_map(|w| {
            if let Window::Page(page) = w {
                Some(page)
            } else {
                None
            }
        })
        .unwrap_or(tab)
}

impl App {
    pub fn open(settings: Settings, zone: Zone, theme: Theme, clipboard: Clipboard) -> Result<App> {
        let loading = load::start(settings.options(Count::New, true)?, zone.clone())?;
        let config = settings.config.clone();
        Ok(App {
            answers: Answers::new(config.clone(), zone, settings.top),
            loading,
            progress: Progress {
                stage: Stage::Loading,
                total: 0,
                read: 0,
                started: Instant::now(),
                pace: VecDeque::new(),
                moving: false,
            },
            title: settings.title(),
            settings,
            format: String::new(),
            theme,
            tabs: config
                .tabs
                .iter()
                .map(|tab| Page::new(tab.clone(), Vec::new(), 80))
                .collect(),
            tab: 0,
            windows: Vec::new(),
            visible: ((0, 0), Vec::new()),
            room: (0, 0),
            filter: Vec::new(),
            whole: Asked::default(),
            generation: 0,
            behind: false,
            typing: None,
            entry: String::new(),
            chooser: None,
            names: Asked::default(),
            warning: None,
            paused: false,
            toast: None,
            text_width: 80,
            hits: Vec::new(),
            clipboard,
            clicks: Clicks::default(),
            failed: None,
            quit: false,
        })
    }

    pub fn is_done(&self) -> bool {
        self.quit || self.failed.is_some()
    }

    pub fn is_messages(&self) -> bool {
        self.answers.store.is_messages()
    }

    pub fn stats(&self) -> &Stats {
        self.whole.stats(&self.answers)
    }

    // ---- данные ----

    /// Принимает загруженное. Ответ: изменилось ли то, что видно.
    pub fn pull(&mut self) -> bool {
        let mut changed = false;
        let started = Instant::now();
        self.behind = false;
        while !self.paused && self.failed.is_none() {
            if started.elapsed() >= MERGE {
                self.behind = true;
                break;
            }
            let Some(event) = self.loading.next(Duration::ZERO) else {
                break;
            };
            changed = true;
            self.accept(event);
        }
        let now = Instant::now();
        let pace = &mut self.progress.pace;
        if pace.back().is_none_or(|(at, _)| now - *at > REFRESH) {
            pace.push_back((now, self.answers.store.data.len() as u64));
            while pace.len() > 12 {
                pace.pop_front();
            }
            // скорость на экране должна упасть и тогда, когда новых строк нет
            let moving = pace.front().map(|p| p.1) != pace.back().map(|p| p.1);
            changed |= moving || self.progress.moving;
            self.progress.moving = moving;
        }
        changed |= self.answers.update();
        if self
            .toast
            .as_ref()
            .is_some_and(|(.., at)| at.elapsed() > TOAST)
        {
            self.toast = None;
            changed = true;
        }
        changed || self.page().is_stale()
    }

    fn accept(&mut self, event: Event) {
        match &event {
            Event::Reader(reader) => self.format = reader.name(),
            Event::Batch(batch) => {
                // первое на экране появляется сразу, дальше не чаще REFRESH
                self.generation += self.answers.store.data.is_empty() as u64;
                self.progress.read += batch.bytes;
            }
            _ => {}
        }
        let retract = matches!(event, Event::Retract(_));
        match self.answers.accept(event) {
            Some(Event::Total(total)) => self.progress.total = total,
            Some(Event::Warning(text)) => self.warning = Some(text),
            Some(Event::Failed(text)) => self.failed = Some(text),
            Some(Event::Loaded) => {
                self.progress.stage = Stage::Live;
                // скорость загрузки это не скорость появления строк
                self.progress.pace.clear();
                self.generation += 1;
            }
            Some(Event::Ended) => {
                self.progress.stage = Stage::Ended;
                self.generation += 1;
            }
            _ => {}
        }
        if retract {
            let len = self.answers.store.data.len();
            self.windows
                .retain(|window| !matches!(window, Window::Record(record) if record.index >= len));
        }
        // какие поля есть, известно только вместе с форматом
        if self.answers.store.reader().is_some() {
            for text in std::mem::take(&mut self.settings.filters) {
                match parse(&text, &mut self.answers.store, &self.answers.config) {
                    Ok(condition) => self.filter.push(condition),
                    Err(e) => self.failed = Some(format!("{e:#}")),
                }
            }
        }
    }

    /// Новых записей в секунду за последние три секунды.
    pub fn rate(&self) -> f64 {
        match (self.progress.pace.front(), self.progress.pace.back()) {
            (Some((from, before)), Some((to, after))) if to > from => {
                after.saturating_sub(*before) as f64 / (*to - *from).as_secs_f64()
            }
            _ => 0.0,
        }
    }

    /// Готовит всё к рисованию: таблицы, выделение, вопросы.
    pub fn prepare(&mut self) {
        self.whole.set(
            Query {
                conditions: self.filter.clone(),
                want: Want::Stats,
                ..Query::default()
            },
            &mut self.answers,
        );
        // страницу сменили, а нарисована она ещё не была: готовится всё
        let blocks = if self.visible.0 == self.shown() {
            self.visible.1.clone()
        } else {
            self.page().blocks(&self.answers)
        };
        let App {
            answers,
            tabs,
            windows,
            filter,
            generation,
            ..
        } = self;
        let mut pages = vec![&mut tabs[self.tab]];
        pages.extend(windows.iter_mut().filter_map(|w| {
            if let Window::Page(page) = w {
                Some(page)
            } else {
                None
            }
        }));
        if let Some(page) = pages.pop() {
            page.prepare(answers, filter, &blocks, *generation);
        }
        pages.iter().for_each(|page| page.keep(answers));
        tabs.iter()
            .for_each(|page| page.keep_hidden(filter, answers));
        if let Some(Window::Record(record)) = windows.last_mut() {
            record.fill(self.text_width, answers);
        }
        if let Some((Choosing::Field, _)) = &self.chooser {
            self.names.set(
                Query {
                    conditions: self.filter.clone(),
                    want: Want::Names,
                    ..Query::default()
                },
                &mut self.answers,
            );
            let rows = self.fields();
            if let Some((_, chooser)) = &mut self.chooser {
                chooser.set(rows);
            }
        }
        self.answers.sweep();
    }

    fn shown(&self) -> Shown {
        (self.tab, self.windows.len())
    }

    pub fn set_visible(&mut self, blocks: Vec<usize>) {
        self.visible = (self.shown(), blocks);
    }

    // ---- выбор ----

    /// Страница, которая видна или лежит под окном записи.
    pub fn page(&self) -> &Page {
        self.windows
            .iter()
            .rev()
            .find_map(|w| {
                if let Window::Page(page) = w {
                    Some(page)
                } else {
                    None
                }
            })
            .unwrap_or(&self.tabs[self.tab])
    }

    pub fn page_mut(&mut self) -> &mut Page {
        top_page(&mut self.windows, &mut self.tabs[self.tab])
    }

    fn list(&mut self) -> &mut List {
        if let Some(Window::Record(_)) = self.windows.last() {
            let Some(Window::Record(record)) = self.windows.last_mut() else {
                unreachable!()
            };
            return &mut record.list;
        }
        let page = self.page_mut();
        &mut page.states[page.focus].list
    }

    fn focused(&self) -> Show {
        let page = self.page();
        page.tab.blocks[page.focus].show()
    }

    fn record(&self) -> Option<&Record> {
        if let Some(Window::Record(record)) = self.windows.last() {
            Some(record)
        } else {
            None
        }
    }

    pub fn selected(&self) -> Option<Item> {
        match self.record() {
            Some(record) => record.list.selected,
            None => self.page().selected(self.page().focus, &self.answers),
        }
    }

    /// Текст выделенного целиком: для строки внизу и для копирования.
    pub fn selected_text(&self, limit: usize) -> Option<String> {
        if let Some(record) = self.record() {
            return record
                .line()
                .map(|line| line.copy[..line.copy.floor_char_boundary(limit)].to_string());
        }
        let store = &self.answers.store;
        match self.selected()? {
            Item::Row(index) => store
                .data
                .text(&store.data.row(index), limit)
                .map(|raw| String::from_utf8_lossy(&raw).into_owned()),
            Item::Group(_) if self.focused() == Show::Heatmap => {
                let page = self.page();
                let state = &page.states[page.focus];
                let (day, hours) = state.table.heat.days.get(state.list.at)?;
                let hour = page.hour(page.focus);
                let value = hours[hour];
                Some(format!(
                    "{} {:02}:00–{:02}:00   {}, {}, {}",
                    day_name(*day),
                    hour,
                    hour + 1,
                    count(value.count, "record"),
                    count(value.errors, "error"),
                    size(value.bytes)
                ))
            }
            // адрес копируется как в журнале, а не раскодированным
            Item::Group(Condition::Value(column, _, id)) => {
                Some(clean(store.names[column].get(id)))
            }
            Item::Group(condition) => {
                let (field, _, value) = show(
                    &condition,
                    store,
                    &self.answers.config,
                    &mut self.answers.zone.clone(),
                );
                // у признака («unrecognised») значения нет, есть только он сам
                Some(if value == YES { field } else { value })
            }
            Item::Line(_) => None,
        }
    }

    fn copy(&mut self) {
        let Some(text) = self.selected_text(usize::MAX).filter(|t| !t.is_empty()) else {
            return self.say("Nothing to copy", true);
        };
        match (self.clipboard)(&text) {
            Ok(done) => {
                let lines = text.lines().count();
                let what = if lines > 1 {
                    format!("{done} {lines} lines")
                } else {
                    format!("{done}: {}", clean(&text.as_bytes()[..text.len().min(500)]))
                };
                self.say(&what, false);
            }
            Err(e) => self.say(&format!("Cannot copy: {e}"), true),
        }
    }

    pub fn say(&mut self, text: &str, bad: bool) {
        self.toast = Some((text.to_string(), bad, Instant::now()));
    }

    fn open_page(&mut self, conditions: Vec<Condition>) {
        self.typing = None;
        self.windows.push(Window::Page(Page::new(
            self.answers.config.details.clone(),
            conditions,
            80,
        )));
    }

    fn enter(&mut self) {
        match self.selected() {
            Some(Item::Row(index)) => self.windows.push(Window::Record(Record::new(index))),
            // окно из окна уточняет его
            Some(Item::Group(condition)) => self.open_page(
                self.page()
                    .conditions
                    .iter()
                    .copied()
                    .chain([condition])
                    .collect(),
            ),
            Some(Item::Line(_)) => {
                match self.record().and_then(|record| record.line()?.condition) {
                    Some(condition) => self.open_page(vec![condition]),
                    None => self.copy(),
                }
            }
            None => {}
        }
    }

    /// Следующая или предыдущая запись, не закрывая окна.
    fn neighbour(&mut self, by: isize) {
        let Some(Window::Record(old)) = self.windows.pop() else {
            return;
        };
        self.list().step(by);
        self.prepare();
        let Some(Item::Row(index)) = self.selected() else {
            return self.windows.push(Window::Record(old));
        };
        let mut next = Record::new(index);
        // строка окна остаётся той же
        (next.list.at, next.list.touched, next.list.offset) = (old.list.at, true, old.list.offset);
        next.list.selected = Some(Item::Line(old.list.at));
        self.windows.push(Window::Record(next));
    }

    fn add_filter(&mut self) {
        let conditions = match (self.windows.last(), self.selected()) {
            (Some(Window::Page(page)), _) => page.conditions.clone(),
            (Some(Window::Record(record)), _) => {
                match record.line().and_then(|line| line.condition) {
                    Some(condition) => vec![condition],
                    None => return self.say("This field cannot be a filter", true),
                }
            }
            (None, Some(Item::Group(condition))) => vec![condition],
            (None, Some(Item::Row(index))) => {
                let row = self.answers.store.data.row(index);
                vec![match row.kind {
                    Kind::Request => Condition::is(Column::Client, row.who),
                    Kind::Message => Condition::is(Column::Template, row.what),
                    Kind::Unparsed => Condition::Unparsed,
                }]
            }
            _ => return,
        };
        let new: Vec<_> = conditions
            .into_iter()
            .filter(|c| !self.filter.contains(c))
            .collect();
        if new.is_empty() {
            return self.say("Already in the filter", true);
        }
        self.filter.extend(new);
        self.windows.clear();
        self.filtered();
    }

    fn filtered(&mut self) {
        self.generation += 1;
        self.tabs
            .iter_mut()
            .flat_map(|page| &mut page.states)
            .for_each(|state| state.list.reset());
    }

    /// Условие, набранное словами.
    fn typed_filter(&mut self) -> Result<()> {
        anyhow::ensure!(!self.entry.trim().is_empty(), HOW);
        let condition = parse(&self.entry, &mut self.answers.store, &self.answers.config)?;
        anyhow::ensure!(!self.filter.contains(&condition), "Already in the filter");
        self.filter.push(condition);
        self.filtered();
        Ok(())
    }

    // ---- окна выбора ----

    /// Поля журнала для выбора: свои, потом `arg.` и `body.`, частые раньше.
    fn fields(&self) -> Vec<Choice> {
        let row = |name: String, note| Choice {
            name,
            note,
            about: String::new(),
        };
        let Some(groups) = self.names.view(&self.answers).map(|view| &view.groups) else {
            return COMMON
                .iter()
                .map(|name| row(name.to_string(), String::new()))
                .collect();
        };
        let mut found: Vec<(u8, u64, &[u8])> = groups
            .keys
            .iter()
            .filter(|(_, key)| key.count > 0)
            .map(|(id, key)| {
                let name = groups.names.get(id);
                (
                    if name.starts_with(b"arg.") {
                        1
                    } else if name.starts_with(b"body.") {
                        2
                    } else {
                        0
                    },
                    key.count,
                    name,
                )
            })
            .collect();
        found.sort_by_key(|(kind, count, name)| (*kind, Reverse(*count), *name));
        found
            .into_iter()
            .map(|(_, count, name)| row(String::from_utf8_lossy(name).into_owned(), number(count)))
            .collect()
    }

    /// Блок, который можно сложить по другому полю: на этой вкладке или на первой, где он есть.
    fn regrouped(&self) -> Option<(usize, usize)> {
        let tabs = std::iter::once(self.tab).chain(0..self.tabs.len());
        tabs.filter_map(|tab| {
            Some((
                tab,
                self.tabs[tab]
                    .tab
                    .blocks
                    .values()
                    .position(|block| block.regroup)?,
            ))
        })
        .next()
    }

    fn choose_field(&mut self) {
        let Some((tab, at)) = self.regrouped() else {
            return;
        };
        self.windows.clear();
        let own = if self.is_messages() {
            "source"
        } else {
            "client"
        };
        let chosen = self.tabs[tab].states[at]
            .regroup
            .clone()
            .unwrap_or(own.into());
        self.chooser = Some((
            Choosing::Field,
            Chooser::new("Group by", [0, 0], self.fields(), &chosen),
        ));
    }

    fn choose_format(&mut self) {
        let source = self.answers.store.data.sources.last();
        let read = source.and_then(|source| {
            let len = source.file.metadata().ok()?.len();
            Some((
                crate::data::file::sample(&source.file, len).ok()?.0,
                crate::data::file::clock(&source.file, self.answers.zone.clone()),
            ))
        });
        let Some((head, mut clock)) = read else {
            return self.say("Nothing is read yet", true);
        };
        let rows = formats(&head, &self.answers.config, Some(&self.format), &mut clock);
        let chosen = self.settings.preset.as_deref().unwrap_or(AUTO);
        self.chooser = Some((
            Choosing::Format,
            Chooser::new("Read the log as", [0, 34], rows, chosen),
        ));
    }

    fn help(&mut self) {
        let rows = KEYS.iter().map(|key| Choice {
            name: key.names.into(),
            note: String::new(),
            about: key.about.into(),
        });
        let mouse = Choice {
            name: "Mouse".into(),
            note: String::new(),
            about: "click, double click opens, wheel, right click is back".into(),
        };
        self.chooser = Some((
            Choosing::Help,
            Chooser::new("Keys", [21, 0], rows.chain([mouse]).collect(), ""),
        ));
    }

    fn answer(&mut self, answer: Answer) {
        let name = match answer {
            Answer::Stay => return,
            Answer::Close => None,
            Answer::Take(name) => Some(name),
        };
        let choosing = self.chooser.take().map(|(choosing, _)| choosing);
        match (choosing, name) {
            (Some(Choosing::Field), Some(name)) => {
                let Some((tab, at)) = self.regrouped() else {
                    return;
                };
                self.select_tab(tab);
                let page = &mut self.tabs[tab];
                let usual = page.tab.blocks[at]
                    .fields()
                    .iter()
                    .any(|field| By::new(field, &self.answers) == By::new(&name, &self.answers));
                page.set_focus(at);
                let state = &mut page.states[at];
                state.regroup = (!usual).then_some(name);
                state.list.reset();
                state.list.find.clear();
                state.list.sort = Sort::Count;
            }
            (Some(Choosing::Format), Some(name)) => self.read_as(Some(name).filter(|n| n != AUTO)),
            _ => {}
        }
    }

    /// Читает журнал заново другим форматом.
    fn read_as(&mut self, preset: Option<String>) {
        if self.settings.input == Some(Input::Stdin) {
            return self.say(
                "Standard input can be read only once: start again with --preset",
                true,
            );
        }
        let settings = Settings {
            preset,
            ..self.settings.clone()
        };
        match App::open(
            settings,
            self.answers.zone.clone(),
            self.theme,
            Box::new(|_| Err(String::new())),
        ) {
            Ok(fresh) => {
                let old = std::mem::replace(self, fresh);
                (self.clipboard, self.tab, self.generation) =
                    (old.clipboard, old.tab, old.generation + 1);
            }
            Err(e) => self.say(&format!("{e:#}"), true),
        }
    }

    /// Один шаг назад: окно, набранный текст, последнее условие фильтра.
    fn back(&mut self) {
        if self.windows.pop().is_some() {
        } else if !self.list().find.is_empty() {
            self.list().find.clear();
            self.list().reset();
        } else if self.filter.pop().is_some() {
            self.filtered();
        }
    }

    // ---- управление ----

    pub fn select_tab(&mut self, tab: usize) {
        if tab < self.tabs.len() {
            self.tab = tab;
            self.windows.clear();
            self.typing = None;
        }
    }

    fn side(&mut self, by: isize) {
        if self.record().is_some() {
            return self.neighbour(by);
        }
        let heat = self.focused() == Show::Heatmap;
        let blocks: Vec<usize> = self.active();
        let page = self.page_mut();
        if heat {
            let hour = page.hour(page.focus) as isize + by;
            if (0..24).contains(&hour) {
                page.hour = Some(hour as usize);
                return;
            }
        }
        let at = blocks.iter().position(|at| *at == page.focus).unwrap_or(0);
        if let Some(next) = blocks.get(at.saturating_add_signed(by)) {
            page.set_focus(*next);
        }
    }

    /// Блоки страницы, которым на этом экране есть место.
    pub fn blocks(&self) -> Vec<usize> {
        let page = self.page();
        let suits = |at: &usize| {
            self.room.0 >= page.tab.blocks[*at].wide && self.room.1 >= page.tab.blocks[*at].tall
        };
        page.blocks(&self.answers)
            .into_iter()
            .filter(suits)
            .collect()
    }

    /// Блоки, по которым можно ходить. На низком экране видны не все, но выбранный покажут.
    pub fn active(&self) -> Vec<usize> {
        self.blocks()
            .into_iter()
            .filter(|at| self.page().tab.blocks[*at].is_active())
            .collect()
    }

    /// Как действие названо внизу экрана; `None`: сейчас оно ничего не делает.
    pub fn hint(&self, action: Action) -> Option<&'static str> {
        let (selected, record, tab) = (
            self.selected().is_some(),
            self.record().is_some(),
            self.windows.is_empty(),
        );
        let heat = self.focused() == Show::Heatmap && !record;
        let finding = !record && !self.page().states[self.page().focus].list.find.is_empty();
        let word = |shown: bool, word| shown.then_some(word);
        match action {
            Action::Step(_) => word(selected, "move"),
            Action::Side(_) if record => Some("previous/next"),
            Action::Side(_) if heat => Some("hour"),
            Action::Side(_) => word(self.active().len() > 1, "panel"),
            Action::Open => word(selected, "open"),
            Action::Copy => word(selected, "copy"),
            Action::Find => word(
                !record && !heat,
                if self.focused() == Show::Records {
                    "search"
                } else {
                    "find"
                },
            ),
            Action::Filter => word(selected, "filter by it"),
            Action::TypeFilter => word(tab, "filter"),
            Action::Group => word(
                tab && self.tabs[self.tab]
                    .tab
                    .blocks
                    .values()
                    .any(|block| block.regroup),
                "group",
            ),
            Action::Format => word(tab && self.settings.input != Some(Input::Stdin), "format"),
            Action::Sort => word(self.sorts().len() > 1, "sort"),
            Action::Zoom(_) => word(!record && self.is_zoomed(), "zoom"),
            Action::Pause => word(
                self.progress.stage != Stage::Ended,
                if self.paused { "resume" } else { "pause" },
            ),
            Action::Back if !tab => Some("back"),
            Action::Back => word(finding || !self.filter.is_empty(), "clear"),
            Action::Help => Some("help"),
            Action::Quit => Some("quit"),
            Action::Page(_) | Action::Home | Action::End | Action::Tab(_) | Action::TurnTab(_) => {
                None
            }
        }
    }

    fn sorts(&self) -> Vec<Sort> {
        if self.record().is_some() {
            return Vec::new();
        }
        let page = self.page();
        let state = &page.states[page.focus];
        columns(
            &page.tab.blocks[page.focus],
            state.by.as_ref(),
            &self.answers.store.stats,
        )
        .iter()
        .filter_map(|c| c.sort)
        .collect()
    }

    /// На странице есть таблица времени, шаг которой можно менять.
    fn is_zoomed(&self) -> bool {
        self.page()
            .states
            .iter()
            .any(|state| state.by == Some(By::Time))
    }

    pub fn key(&mut self, key: KeyEvent) {
        // Windows сообщает и об отпускании
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c' | 'C'))
        {
            self.quit = true;
            return;
        }
        // сообщение прочитано: на его месте показывается и набираемый фильтр
        self.toast = None;
        if let Some((choosing, chooser)) = &mut self.chooser {
            // в справке нечего ни искать, ни выбирать
            let moves = matches!(
                key.code,
                KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::PageUp
                    | KeyCode::PageDown
                    | KeyCode::Home
                    | KeyCode::End
            );
            self.quit = *choosing == Choosing::Help && key.code == KeyCode::Char('q');
            let answer = if *choosing == Choosing::Help && !moves {
                Answer::Close
            } else {
                chooser.key(&key)
            };
            return self.answer(answer);
        }
        if self.typing.is_some() && self.typed(&key) {
            return;
        }
        if let Some(action) = input::action(&key) {
            self.act(action);
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Step(by) => self.list().step(by),
            Action::Page(by) => self.list().turn(by),
            Action::Home => self.list().home(),
            Action::End => self.list().end(),
            Action::Side(by) => self.side(by),
            Action::Open => self.enter(),
            Action::Copy => self.copy(),
            Action::Filter => self.add_filter(),
            Action::Find if self.record().is_none() && self.focused() != Show::Heatmap => {
                self.typing = Some(Typing::Find)
            }
            Action::TypeFilter => {
                self.windows.clear();
                self.typing = Some(Typing::Filter);
            }
            Action::Group => self.choose_field(),
            Action::Format => self.choose_format(),
            Action::Sort => {
                let sorts = self.sorts();
                let list = self.list();
                if let Some(at) = sorts
                    .iter()
                    .position(|sort| *sort == list.sort)
                    .or(Some(0))
                    .filter(|_| sorts.len() > 1)
                {
                    list.sort = sorts[(at + 1) % sorts.len()];
                    list.reset();
                }
            }
            Action::Zoom(by) if self.is_zoomed() => {
                let page = self.page_mut();
                page.zoom = (page.zoom + by).clamp(-20, 20);
                page.states
                    .iter_mut()
                    .filter(|state| state.by == Some(By::Time))
                    .for_each(|state| state.list.reset());
            }
            Action::Tab(at) => self.select_tab(at),
            Action::TurnTab(by) => self
                .select_tab((self.tab as isize + by).rem_euclid(self.tabs.len() as isize) as usize),
            Action::Pause => self.paused = !self.paused,
            Action::Back => self.back(),
            Action::Help => self.help(),
            Action::Quit => self.quit = true,
            Action::Find | Action::Zoom(_) => {}
        }
    }

    /// Клавиша в поле ввода. `false`: поле её не взяло.
    fn typed(&mut self, key: &KeyEvent) -> bool {
        let filter = self.typing == Some(Typing::Filter);
        match key.code {
            KeyCode::Enter if filter => {
                if let Err(e) = self.typed_filter() {
                    self.say(&format!("{e:#}"), true);
                    return true;
                }
                self.entry.clear();
                self.typing = None;
            }
            KeyCode::Enter => self.typing = None,
            KeyCode::Esc => {
                self.change_text(|text| text.clear());
                self.typing = None;
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Tab
            | KeyCode::BackTab
                if !filter =>
            {
                self.typing = None;
                return false;
            }
            _ => self.change_text(|text| {
                input::edit(text, key);
            }),
        }
        true
    }

    fn change_text(&mut self, change: impl FnOnce(&mut String)) {
        if self.typing == Some(Typing::Filter) {
            return change(&mut self.entry);
        }
        let list = self.list();
        let old = list.find.clone();
        change(&mut list.find);
        if list.find != old {
            list.reset();
        }
    }

    pub fn paste(&mut self, text: &str) {
        let line = text.lines().next().unwrap_or_default();
        if self.typing.is_some() {
            self.change_text(|text| text.push_str(line));
        }
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        let (x, y) = (mouse.column, mouse.row);
        let wheel = match mouse.kind {
            MouseEventKind::ScrollUp => Some(-3),
            MouseEventKind::ScrollDown => Some(3),
            _ => None,
        };
        if let Some((choosing, chooser)) = &mut self.chooser {
            let answer = match mouse.kind {
                _ if wheel.is_some() => {
                    chooser.step(wheel.unwrap_or(0));
                    Answer::Stay
                }
                MouseEventKind::Down(MouseButton::Left) if *choosing != Choosing::Help => {
                    chooser.click(x, y)
                }
                MouseEventKind::Down(_) => Answer::Close,
                _ => Answer::Stay,
            };
            return self.answer(answer);
        }
        match mouse.kind {
            _ if wheel.is_some() => {
                if let Some(Hit::Block(at)) = self.hit(x, y).map(|(_, hit)| hit) {
                    let at = *at;
                    self.page_mut().set_focus(at);
                }
                self.list().step(wheel.unwrap_or(0));
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let double = self.clicks.is_double(x, y);
                self.click(x, y, double);
            }
            MouseEventKind::Down(MouseButton::Right) => self.back(),
            _ => {}
        }
    }

    fn hit(&self, x: u16, y: u16) -> Option<&(Place, Hit)> {
        self.hits
            .iter()
            .rev()
            .find(|(place, _)| place.area.contains((x, y).into()))
    }

    fn click(&mut self, x: u16, y: u16, double: bool) {
        let Some((place, hit)) = self.hit(x, y).cloned() else {
            return;
        };
        match hit {
            Hit::Tab(at) => self.select_tab(at),
            Hit::Block(_) | Hit::Record => {
                self.typing = None;
                if let Hit::Block(at) = hit {
                    self.page_mut().set_focus(at);
                    if self.focused() == Show::Heatmap {
                        let page = self.page_mut();
                        page.hour =
                            super::draw::hour_at(place.area, x, page.hour(at)).or(page.hour);
                    }
                }
                if place.click(self.list(), x, y) && double {
                    self.prepare();
                    self.enter();
                }
            }
        }
    }

    /// Место для окна поверх экрана осталось прежним, а размеры страницы под ним новые.
    pub fn resize(&mut self, body: Rect) {
        self.text_width = body.width.saturating_sub(4) as usize;
    }
}
