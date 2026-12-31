//! Windows over the screen: one record with all its fields and the choice of one out of many (a field, a format, the
//! help).

use super::input::{edit, walk};
use super::theme::Theme;
use super::widget::{self, Frame, Place};
use crate::blocks::answers::Answers;
use crate::blocks::list::{List, Sort};
use crate::blocks::table::{Cell, Column, Field, Parts, Tone, equal, with_record};
use crate::config::Config;
use crate::data::condition::{Condition, NONE, show};
use crate::data::row::{ATTACKS, Column as Own, Kind};
use crate::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME};
use crate::format::split::json::pretty;
use crate::format::time::Clock;
use crate::format::{COMMON, Origin, detect, is_body, is_none};
use crate::mode::AUTO;
use crate::text::{clean, count, cut_middle, date_time, duration, size, url, width, wrap};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use std::cmp::Reverse;
use std::rc::Rc;

/// A line of the window of a record.
pub struct Line {
    /// Empty for the continuation of the previous one.
    pub name: String,
    pub text: String,
    /// What gets into the clipboard: the whole value, not this line.
    pub copy: Rc<str>,
    /// What this field can filter by.
    pub condition: Option<Condition>,
    /// The text of the record as in the file, over the whole width.
    pub raw: bool,
}

/// One whole record.
#[derive(Default)]
pub struct Record {
    pub index: u32,
    pub lines: Vec<Line>,
    pub list: List,
    width: usize,
}

/// The width of the column with the names of fields.
const NAME: usize = 11;
/// No more is read of one record: a stack trace of a gigabyte is not needed on the screen.
const LONGEST: usize = 16 << 20;

impl Record {
    pub fn new(index: u32) -> Record {
        Record {
            index,
            ..Record::default()
        }
    }

    pub fn line(&self) -> Option<&Line> {
        self.lines.get(self.list.at)
    }

    /// Reads the record again when the width of the window changes.
    pub fn fill(&mut self, width: usize, answers: &mut Answers) {
        if self.width != width || self.lines.is_empty() {
            self.lines = lines(self.index, width, answers);
            self.width = width;
        }
        self.list.settle_lines(self.lines.len());
    }

    pub fn draw(
        &mut self,
        buffer: &mut Buffer,
        area: Rect,
        theme: &Theme,
        title: &str,
        note: &str,
    ) -> Place {
        let inner = widget::frame(
            buffer,
            area,
            theme,
            &Frame {
                title,
                note,
                focused: true,
            },
        );
        let offset = self.list.scroll(inner.height as usize);
        let bold = theme.text.add_modifier(Modifier::BOLD);
        let side = self
            .lines
            .iter()
            .filter(|l| !l.raw)
            .map(|l| width(&l.name) + 1)
            .max()
            .unwrap_or(0)
            .clamp(NAME, (inner.width as usize / 3).max(NAME));
        for ((at, line), y) in self
            .lines
            .iter()
            .enumerate()
            .skip(offset)
            .zip(inner.y..inner.bottom())
        {
            let chosen = at == self.list.at;
            let base = if chosen { theme.selected } else { theme.text };
            let or = |style| if chosen { base } else { style };
            if chosen {
                buffer.set_style(Rect::new(inner.x, y, inner.width, 1), base);
            }
            let (x, room) = (inner.x + 1, inner.width.saturating_sub(2) as usize);
            let text = Cell::new(line.text.as_str(), Tone::Text);
            if line.raw && !line.name.is_empty() {
                widget::put(
                    buffer,
                    x,
                    y,
                    inner.right(),
                    &[(&line.name, or(theme.accent.patch(bold)))],
                );
            } else if line.raw {
                widget::text(buffer, x, y, room, &text, theme, base);
            } else {
                buffer.set_stringn(
                    x,
                    y,
                    cut_middle(&line.name, side - 1),
                    side - 1,
                    or(theme.dim),
                );
                widget::text(
                    buffer,
                    x + side as u16,
                    y,
                    room.saturating_sub(side),
                    &text,
                    theme,
                    base,
                );
            }
        }
        widget::scrollbar(
            buffer,
            Rect::new(area.right() - 1, inner.y, 1, inner.height),
            theme,
            offset,
            inner.height as usize,
            self.lines.len(),
            true,
        );
        Place::new(area, inner)
    }
}

/// How the field is labelled in the window; the others are labelled with their own names.
fn label(name: &str) -> String {
    match name {
        "url" => "URL".into(),
        name if COMMON.contains(&name) => name[..1].to_uppercase() + &name[1..],
        name => name.into(),
    }
}

/// All fields of the record: none is hidden or cut.
pub fn lines(index: u32, width: usize, answers: &mut Answers) -> Vec<Line> {
    let mut zone = answers.zone.clone();
    let (store, config) = (&mut answers.store, answers.config.clone());
    let row = store.data.row(index);
    let mut found: Vec<(String, Vec<u8>)> = Vec::new();
    let read = with_record(
        store,
        &row,
        &zone,
        &mut answers.scratch,
        LONGEST,
        |_, parts| {
            if let Some(Parts {
                record,
                reader,
                clock,
            }) = parts
            {
                reader.fields(record, None, clock, &mut |name, value| {
                    found.push((name.to_string(), value.to_vec()))
                });
            }
        },
    );
    if read.is_none() || found.is_empty() && row.kind != Kind::Unparsed {
        // the text is no longer there: what is remembered stays
        let status = if row.status == 0 {
            String::new()
        } else {
            row.status.to_string()
        };
        let columns = row
            .columns()
            .into_iter()
            .filter(|(column, _)| *column != Own::Bot)
            .map(|(column, id)| (column.name(), store.names[column].get(id).to_vec()));
        let known = columns.chain([
            ("method", row.method().into()),
            ("status", status.into_bytes()),
        ]);
        found.extend(
            known
                .filter(|(_, value)| !value.is_empty() && row.kind != Kind::Unparsed)
                .map(|(name, value)| (name.to_string(), value)),
        );
    }
    let mut fields: Vec<(String, String, Rc<str>, Option<Condition>)> = Vec::new();
    if row.time != NO_TIME {
        let from = row.time.div_euclid(60_000) * 60_000;
        let shown = format!(
            "{}.{:03}",
            date_time(row.time, &mut zone),
            row.time.rem_euclid(1000)
        );
        fields.push((
            "Time".into(),
            shown.clone(),
            shown.into(),
            Some(Condition::Time(from, from + 60_000)),
        ));
    }
    // the size, the response time and what the program found stand after the common fields
    let mut numbers = Vec::new();
    if row.size != NO_SIZE {
        numbers.push((
            "Size".to_string(),
            format!("{} ({})", size(row.size), count(row.size, "byte")),
            row.size.to_string().into(),
            None,
        ));
    }
    if row.duration != NO_DURATION {
        numbers.push((
            "Duration".to_string(),
            duration(row.duration),
            duration(row.duration).into(),
            None,
        ));
    }
    let bot = store.names[Own::Bot].get(row.bot as u32).to_vec();
    if !bot.is_empty() {
        let name = clean(&bot);
        numbers.push((
            "Bot".to_string(),
            format!("{name} ({})", config.checks.bots.kind(&bot)),
            name.into(),
            Some(Condition::is(Own::Bot, row.bot as u32)),
        ));
    }
    if row.flags & ATTACKS != 0 {
        let condition = Condition::Attack(row.flags & ATTACKS);
        let name = show(&condition, store, &config, &mut zone).2;
        numbers.push((
            "Attack".to_string(),
            name.clone(),
            name.into(),
            Some(condition),
        ));
    }
    let mut numbers = Some(numbers);
    for (name, value) in &found {
        if !COMMON.contains(&name.as_str()) {
            fields.extend(numbers.take().into_iter().flatten());
        }
        let copy: Rc<str> = String::from_utf8_lossy(value).into();
        let shown = match name.as_str() {
            "url" | "query" => url(value),
            "status" => format!("{copy} {}", config.reason(row.status))
                .trim_end()
                .to_string(),
            _ if is_none(value) => NONE.to_string(),
            _ if is_body(name) => pretty(value).unwrap_or_else(|| copy.to_string()),
            _ => copy.to_string(),
        };
        let condition = match name.as_str() {
            "message" => {
                (row.kind == Kind::Message).then(|| Condition::is(Own::Template, row.what))
            }
            _ => Some(equal(
                name,
                if is_none(value) { b"" } else { value },
                store,
                &config,
            )),
        };
        fields.push((label(name), shown, copy, condition));
    }
    fields.extend(numbers.take().into_iter().flatten());

    let side = fields
        .iter()
        .map(|f| crate::text::width(&f.0) + 1)
        .max()
        .unwrap_or(0)
        .clamp(NAME, (width / 3).max(NAME));
    let mut out: Vec<Line> = Vec::new();
    for (name, shown, copy, condition) in fields {
        for (index, text) in split(&shown, width.saturating_sub(side))
            .into_iter()
            .enumerate()
        {
            out.push(Line {
                name: if index == 0 {
                    name.clone()
                } else {
                    String::new()
                },
                text,
                copy: copy.clone(),
                condition,
                raw: false,
            });
        }
    }
    let raw = store.data.text(&row, LONGEST);
    let whole: Rc<str> = raw
        .as_deref()
        .map(String::from_utf8_lossy)
        .unwrap_or_default()
        .into();
    let raw_line = |name: &str, text: String| Line {
        name: name.into(),
        text,
        copy: whole.clone(),
        condition: None,
        raw: true,
    };
    let Some(raw) = raw else {
        out.push(raw_line("Line", String::new()));
        out.push(raw_line(
            "",
            "This line is no longer in the file: it was truncated or rotated".into(),
        ));
        return out;
    };
    if row.kind == Kind::Unparsed
        && let Some(source) = store.data.locate(row.offset).map(|(source, _)| source)
        && let Some(why) = source
            .reader
            .as_ref()
            .and_then(|reader| reader.explain(&raw, &mut source.clock(zone.clone())))
    {
        out.push(raw_line("Why the format does not fit", String::new()));
        out.extend(
            split(&why, width)
                .into_iter()
                .map(|text| raw_line("", text)),
        );
    }
    out.push(raw_line("Line", String::new()));
    out.extend(
        split(&whole, width)
            .into_iter()
            .map(|text| raw_line("", text)),
    );
    if row.len as usize > LONGEST {
        out.push(raw_line(
            "",
            format!(
                "… only the first {} of {} are shown",
                size(LONGEST as u64),
                size(row.len as u64)
            ),
        ));
    }
    out
}

/// Divides into lines of the screen; tabs matter in stack traces.
fn split(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = text
        .split('\n')
        .flat_map(|line| wrap(&clean(line.replace('\t', "    ").as_bytes()), width))
        .collect();
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub struct Choice {
    pub name: String,
    pub note: String,
    pub about: String,
}

/// A list where letters select lines by name.
pub struct Chooser {
    title: String,
    /// How much space the name and the explanation get; 0 is all free space.
    widths: [u16; 2],
    rows: Vec<Choice>,
    list: List,
    /// Which lines fit what is typed.
    shown: Vec<usize>,
    place: Place,
}

pub enum Answer {
    Stay,
    Close,
    Take(String),
}

impl Chooser {
    pub fn new(title: &str, widths: [u16; 2], rows: Vec<Choice>, chosen: &str) -> Self {
        // this list has no order of its own, so the headings have no arrow either
        let list = List {
            sort: Sort::Duration,
            ..List::default()
        };
        let mut new = Chooser {
            title: title.into(),
            widths,
            rows: Vec::new(),
            list,
            shown: Vec::new(),
            place: Place::default(),
        };
        new.set(rows);
        new.select(chosen);
        new
    }

    /// New lines: the chosen one stays chosen.
    pub fn set(&mut self, rows: Vec<Choice>) {
        let chosen = self.chosen().filter(|_| self.list.touched);
        self.rows = rows;
        self.filter();
        if let Some(name) = chosen {
            self.select(&name);
        }
    }

    fn select(&mut self, name: &str) {
        if let Some(at) = self
            .shown
            .iter()
            .position(|at| self.rows[*at].name.eq_ignore_ascii_case(name))
        {
            self.list.go(at);
        }
    }

    fn filter(&mut self) {
        let find = self.list.find.to_lowercase();
        self.shown = (0..self.rows.len())
            .filter(|at| self.rows[*at].name.to_lowercase().contains(&find))
            .collect();
        self.list.len = self.shown.len();
    }

    fn chosen(&self) -> Option<String> {
        self.shown
            .get(self.list.at)
            .map(|at| self.rows[*at].name.clone())
    }

    fn take(&self) -> Answer {
        self.chosen().map_or(Answer::Stay, Answer::Take)
    }

    pub fn step(&mut self, by: isize) {
        self.list.step(by);
    }

    pub fn key(&mut self, key: &KeyEvent) -> Answer {
        match key.code {
            KeyCode::Esc => return Answer::Close,
            KeyCode::Enter => return self.take(),
            code if walk(&mut self.list, code) => {}
            _ => {
                if edit(&mut self.list.find, key) {
                    self.filter();
                    self.list.home();
                }
            }
        }
        Answer::Stay
    }

    pub fn click(&mut self, x: u16, y: u16) -> Answer {
        if self.place.click(&mut self.list, x, y) {
            self.take()
        } else if self.place.area.contains((x, y).into()) {
            Answer::Stay
        } else {
            Answer::Close
        }
    }

    pub fn draw(&mut self, buffer: &mut Buffer, body: Rect, theme: &Theme, note: &str) {
        let (wide, high) = (
            80.min(body.width),
            (self.rows.len() as u16 + 3)
                .clamp(6, body.height.max(6))
                .min(body.height),
        );
        let window = Rect::new(
            body.x + (body.width - wide) / 2,
            body.y + (body.height - high) / 2,
            wide,
            high,
        );
        widget::clear(buffer, window);
        self.list.settle_lines(self.shown.len());
        let title = format!("{} · {}█", self.title, self.list.find);
        let empty = if self.list.find.is_empty() {
            note
        } else {
            "Nothing matches"
        };
        let (rows, shown) = (&self.rows, &self.shown);
        let has = |text: fn(&Choice) -> &String| rows.iter().any(|row| !text(row).is_empty());
        let mut columns = vec![Column::new(Field::Name, "Name", self.widths[0], 0)];
        if has(|row| &row.note) {
            columns.push(Column::new(Field::Count, "", 14, 1).right());
        }
        if has(|row| &row.about) {
            columns.push(Column::new(Field::Meaning, "What it is", self.widths[1], 2));
        }
        let cells = |at: usize| {
            let row = &rows[shown[at]];
            let cell = |column: &Column| match column.field {
                Field::Name => Cell::new(row.name.as_str(), Tone::Text).middle(),
                Field::Count => Cell::new(row.note.as_str(), Tone::Accent),
                _ => Cell::new(row.about.as_str(), Tone::Dim),
            };
            Some(columns.iter().map(cell).collect())
        };
        self.place = widget::draw(
            buffer,
            window,
            theme,
            &Frame {
                title: &title,
                note,
                focused: true,
            },
            &columns,
            empty,
            &mut self.list,
            cells,
        );
    }
}

/// Formats for choosing: first "by itself", then the chosen one, then those that understand more lines and fields.
/// All that read a line as plain text understand any line, so they are one line.
pub fn formats(
    head: &[u8],
    config: &Config,
    chosen: Option<&str>,
    clock: &mut Clock,
) -> Vec<Choice> {
    let mut found = detect::matches(head, config, clock);
    let is_chosen = |found: &detect::Match| chosen.is_some_and(|name| found.format.is_named(name));
    found.sort_by_key(|m| (!is_chosen(m), Reverse(m.lines * m.fields)));
    let mut texts = 0;
    found.retain(|m| {
        texts += m.format.is_text() as usize;
        !m.format.is_text() || texts == 1 || is_chosen(m)
    });
    // they read the log the same way: the first one is enough, the others add nothing
    let mut seen = Vec::new();
    found.retain(|m| {
        let result = (m.lines, m.fields);
        let new = m.lines == 0 || !seen.contains(&result);
        seen.push(result);
        new || is_chosen(m)
    });
    let rows = found.into_iter().map(|m| {
        let about = match &m.format.origin {
            _ if m.format.is_text() && !is_chosen(&m) => {
                "plain text: time, level and message by their looks".into()
            }
            Origin::BuiltIn => m.format.about.clone(),
            Origin::User(path) | Origin::Server(path) => format!("from {}", path.display()),
        };
        let note = if m.lines > 0 {
            format!("{}% {} fields", m.lines, m.fields)
        } else {
            String::new()
        };
        Choice {
            name: m.format.name.clone(),
            note,
            about,
        }
    });
    std::iter::once(Choice {
        name: AUTO.into(),
        note: String::new(),
        about: "detect the format".into(),
    })
    .chain(rows)
    .collect()
}
