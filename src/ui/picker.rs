//! Choosing a file and settings when the program is started without a file.

use super::draw::hints;
use super::input::{Clicks, edit, walk};
use super::theme::Theme;
use super::widget::{self, Frame, Place, put};
use super::windows::{Answer, Chooser, formats};
use crate::blocks::list::{List, Sort};
use crate::blocks::table::{Cell, Column, Field as Kind, Tone};
use crate::data::load::Count;
use crate::data::open::{Input, peek};
use crate::format::detect::{coverage, detect};
use crate::format::meaning::{LEVELS, NO_TIME};
use crate::format::time::{Clock, Zone};
use crate::format::{Parsed, Scratch};
use crate::mode::{AUTO, Settings};
use crate::text::{clean, cut_end, cut_middle, date_time, size, url};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
    modified: i64,
    /// Found out in free time, one file at a time.
    format: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Preset,
    Count,
    Top,
    Show,
    Log,
    Start,
}

const FIELDS: [(Field, &str, &str); 6] = [
    (
        Field::Preset,
        "Preset",
        "Formats are detected automatically; choose one only when the preview is wrong",
    ),
    (
        Field::Count,
        "Count",
        "How many last lines to read: 0 is only new lines, -1 is the whole file",
    ),
    (Field::Top, "Top N", "Length of the tables"),
    (
        Field::Show,
        "Show",
        "Print this to the console and exit: ip, url, bots, any tab or field, or all",
    ),
    (
        Field::Log,
        "Log to file",
        "Write a diagnostic log to app.log",
    ),
    (Field::Start, "▶ Start", "Open the selected file"),
];

struct Preview {
    path: PathBuf,
    preset: Option<String>,
    title: String,
    /// Bad: not a single line fitted or a setting is wrong.
    bad: bool,
    lines: Vec<Vec<Cell>>,
}

pub enum Outcome {
    Quit,
    Start(Box<Settings>),
}

fn column(title: &str, width: u16, priority: u8) -> Column {
    Column::new(Kind::Name, title, width, priority)
}

pub struct Picker {
    chosen: Settings,
    dir: PathBuf,
    entries: Vec<Entry>,
    files: List,
    settings: List,
    places: [Place; 2],
    on_settings: bool,
    editing: Option<String>,
    presets: Option<Chooser>,
    preview: Option<Preview>,
    warning: Option<(String, Instant)>,
    theme: Theme,
    zone: Zone,
    clicks: Clicks,
    pub outcome: Option<Outcome>,
}

const WARNING: Duration = Duration::from_secs(3);

impl Picker {
    pub fn new(chosen: Settings, dir: PathBuf, zone: Zone, theme: Theme) -> Self {
        let mut picker = Picker {
            chosen,
            dir: PathBuf::new(),
            entries: Vec::new(),
            // these lists have no order
            files: List {
                sort: Sort::Duration,
                ..List::default()
            },
            settings: List {
                sort: Sort::Duration,
                len: FIELDS.len(),
                ..List::default()
            },
            places: Default::default(),
            on_settings: false,
            editing: None,
            presets: None,
            preview: None,
            warning: None,
            theme,
            zone,
            clicks: Clicks::default(),
            outcome: None,
        };
        picker.enter(dir);
        picker
    }

    pub fn warn(&mut self, text: String) {
        self.outcome = None;
        self.warning = Some((text, Instant::now()));
    }

    fn enter(&mut self, dir: PathBuf) {
        let found = match std::fs::read_dir(&dir) {
            Ok(found) => found,
            Err(e) => return self.warn(format!("Cannot open {}: {e}", dir.display())),
        };
        let mut entries: Vec<Entry> = found
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                // a link is shown as what it points at
                let meta = std::fs::metadata(&path).ok()?;
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(NO_TIME, |t| t.as_millis() as i64);
                Some(Entry {
                    name: clean(entry.file_name().to_string_lossy().as_bytes()),
                    path,
                    dir: meta.is_dir(),
                    size: meta.len(),
                    modified,
                    format: None,
                })
            })
            .collect();
        entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
        if let Some(parent) = dir.parent() {
            entries.insert(
                0,
                Entry {
                    name: "..".into(),
                    path: parent.to_path_buf(),
                    dir: true,
                    size: 0,
                    modified: NO_TIME,
                    format: None,
                },
            );
        }
        self.files.reset();
        // after going up the folder that was left is selected; otherwise the first file
        let at = entries
            .iter()
            .position(|e| e.path == self.dir)
            .or_else(|| entries.iter().position(|e| !e.dir))
            .unwrap_or(0);
        self.entries = entries;
        self.files.len = self.entries.len();
        self.files.step(at as isize);
        self.dir = dir;
    }

    fn file(&self) -> Option<&Entry> {
        self.entries.get(self.files.at).filter(|e| !e.dir)
    }

    fn field(&self) -> Field {
        FIELDS[self.settings.at.min(FIELDS.len() - 1)].0
    }

    /// A small portion of work in free time. Returns whether to redraw.
    pub fn work(&mut self) -> bool {
        if self
            .warning
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > WARNING)
        {
            self.warning = None;
            return true;
        }
        if let Some(path) = self.file().map(|f| f.path.clone()) {
            if self
                .preview
                .as_ref()
                .is_none_or(|p| p.path != path || p.preset != self.chosen.preset)
            {
                self.preview = Some(self.look(path));
                return true;
            }
        } else if self.preview.take().is_some() {
            return true;
        }
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| !e.dir && e.format.is_none())
        else {
            return false;
        };
        entry.format = Some(match peek(&entry.path) {
            Ok(head) if head.is_empty() => "empty".into(),
            Ok(head) if is_binary(&head) => "binary".into(),
            Ok(head) => {
                let mut clock = Clock::new(self.zone.clone(), entry.modified.max(0));
                // the beginning of a sample is enough for the list
                let part = &head[..head.len().min(16 << 10)];
                let part = &part[..memchr::memrchr(b'\n', part).map_or(part.len(), |at| at + 1)];
                detect(part, &[], &self.chosen.config, None, &mut clock).name()
            }
            Err(_) => "—".into(),
        });
        true
    }

    fn look(&mut self, path: PathBuf) -> Preview {
        let mut preview = Preview {
            path,
            preset: self.chosen.preset.clone(),
            title: String::new(),
            bad: true,
            lines: Vec::new(),
        };
        let head = match peek(&preview.path) {
            Ok(head) if head.is_empty() => {
                preview.title = "The file is empty".into();
                return preview;
            }
            Ok(head) if is_binary(&head) => {
                preview.title = "This is a binary file, not a log".into();
                return preview;
            }
            Ok(head) => head,
            Err(e) => {
                preview.title = format!("{e:#}");
                return preview;
            }
        };
        let modified = self.file().map_or(0, |f| f.modified.max(0));
        let mut clock = Clock::new(self.zone.clone(), modified);
        let reader = detect(
            &head,
            &[],
            &self.chosen.config,
            preview.preset.as_deref(),
            &mut clock,
        );
        let (good, all) = coverage(&reader, &head, &mut clock);
        preview.title = format!("{}: {good} of {all} lines match", reader.name());
        preview.bad = good * 2 < all;
        let mut scratch = Scratch::default();
        if good < all && preview.preset.is_some() {
            // the chosen format is told where it did not fit
            let bad = head.split(|c| *c == b'\n').enumerate().find(|(_, line)| {
                matches!(
                    reader.read(line, &mut Scratch::default(), &mut clock),
                    Parsed::Unknown
                )
            });
            if let Some((at, why)) = bad.and_then(|(at, line)| {
                Some((at, reader.explain(line.trim_ascii_end(), &mut clock)?))
            }) {
                preview
                    .title
                    .push_str(&format!("; line {}, {}", at + 1, clean(why.as_bytes())));
            }
        }
        for line in head
            .split(|c| *c == b'\n')
            .map(|l| l.trim_ascii_end())
            .filter(|l| !l.is_empty())
            .take(60)
        {
            preview
                .lines
                .push(match reader.read(line, &mut scratch, &mut clock) {
                    Parsed::Record(r) => {
                        let who = if r.is_request() { &r.client } else { &r.source };
                        let state = if r.status > 0 {
                            Cell::new(r.status.to_string(), Tone::status(r.status))
                        } else {
                            Cell::new(LEVELS[r.level as usize].1, Tone::level(r.level as u8))
                        };
                        let text = if r.is_request() {
                            format!("{} {}", clean(&r.method), url(&r.target))
                        } else {
                            clean(&r.message)
                        };
                        let time = if r.time == NO_TIME {
                            String::new()
                        } else {
                            date_time(r.time, &mut self.zone)
                        };
                        vec![
                            Cell::new(time, Tone::Dim),
                            Cell::new(clean(who), Tone::Text).middle(),
                            state,
                            Cell::new(text, Tone::Text),
                        ]
                    }
                    Parsed::Unknown => vec![
                        Cell::default(),
                        Cell::default(),
                        Cell::new("?", Tone::Warn),
                        Cell::new(clean(line), Tone::Dim),
                    ],
                    Parsed::Service => vec![
                        Cell::default(),
                        Cell::default(),
                        Cell::new("#", Tone::Dim),
                        Cell::new(clean(line), Tone::Dim),
                    ],
                });
        }
        preview
    }

    fn start(&mut self) {
        let field = self.field();
        if let Some(text) = self.editing.take()
            && let Err(e) = set(&mut self.chosen, field, &text)
        {
            return self.warn(e);
        }
        let Some(file) = self.file() else {
            return self.warn("No file selected: choose a log on the left".into());
        };
        if !file.path.exists() {
            return self.warn(format!("The file no longer exists: {}", file.name));
        }
        let settings = Settings {
            input: Some(Input::Path(file.path.clone())),
            ..self.chosen.clone()
        };
        self.outcome = Some(Outcome::Start(Box::new(settings)));
    }

    fn open_entry(&mut self) {
        match self.entries.get(self.files.at) {
            Some(entry) if entry.dir => self.enter(entry.path.clone()),
            _ => self.start(),
        }
    }

    fn change(&mut self) {
        match self.field() {
            Field::Start => self.start(),
            Field::Log => self.chosen.log = !self.chosen.log,
            Field::Preset => {
                let (head, modified) = self.file().map_or((Vec::new(), 0), |f| {
                    (peek(&f.path).unwrap_or_default(), f.modified.max(0))
                });
                let chosen = self.chosen.preset.as_deref();
                let rows = formats(
                    &head,
                    &self.chosen.config,
                    chosen,
                    &mut Clock::new(self.zone.clone(), modified),
                );
                self.presets = Some(Chooser::new(
                    "Preset",
                    [0, 34],
                    rows,
                    chosen.unwrap_or(AUTO),
                ));
            }
            field => self.editing = Some(value(&self.chosen, field)),
        }
    }

    fn up(&mut self) {
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.enter(parent);
        }
    }

    fn list(&mut self) -> &mut List {
        if self.on_settings {
            &mut self.settings
        } else {
            &mut self.files
        }
    }

    fn answer(&mut self, answer: Answer) {
        match answer {
            Answer::Stay => return,
            Answer::Close => {}
            Answer::Take(name) => self.chosen.preset = Some(name).filter(|n| n != AUTO),
        }
        self.presets = None;
    }

    pub fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && matches!(key.code, KeyCode::Char('c' | 'C')) {
            self.outcome = Some(Outcome::Quit);
            return;
        }
        if key.code == KeyCode::F(10) {
            self.presets = None;
            return self.start();
        }
        if let Some(presets) = &mut self.presets {
            let answer = presets.key(&key);
            return self.answer(answer);
        }
        let field = self.field();
        if let Some(text) = &mut self.editing {
            match key.code {
                KeyCode::Esc => self.editing = None,
                KeyCode::Enter | KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                    let text = std::mem::take(text);
                    match set(&mut self.chosen, field, &text) {
                        Ok(()) => self.editing = None,
                        Err(e) => {
                            self.editing = Some(text);
                            self.warn(e);
                        }
                    }
                }
                _ => {
                    edit(text, &key);
                }
            }
            return;
        }
        match key.code {
            _ if control => {}
            KeyCode::Esc | KeyCode::Char('q') => self.outcome = Some(Outcome::Quit),
            code if walk(self.list(), code) => {}
            KeyCode::Char('k') => self.list().step(-1),
            KeyCode::Char('j') => self.list().step(1),
            KeyCode::Char('g') => self.list().home(),
            KeyCode::Char('G') => self.list().end(),
            KeyCode::Tab | KeyCode::BackTab => self.on_settings = !self.on_settings,
            KeyCode::Left => self.on_settings = false,
            KeyCode::Right => self.on_settings = true,
            KeyCode::Enter if self.on_settings => self.change(),
            KeyCode::Char(' ') if self.on_settings && self.field() != Field::Start => self.change(),
            KeyCode::Enter => self.open_entry(),
            KeyCode::Char('h') | KeyCode::Backspace if !self.on_settings => self.up(),
            _ => {}
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(editing) = &mut self.editing {
            editing.push_str(text.lines().next().unwrap_or_default());
        }
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        let (x, y) = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let by = if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                };
                match &mut self.presets {
                    Some(presets) => presets.step(by),
                    None => self.list().step(by),
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let double = self.clicks.is_double(x, y);
                self.click(x, y, double);
            }
            _ => {}
        }
    }

    fn click(&mut self, x: u16, y: u16, double: bool) {
        if let Some(presets) = &mut self.presets {
            let answer = presets.click(x, y);
            return self.answer(answer);
        }
        let [files, settings] = self.places.clone();
        if files.area.contains((x, y).into()) {
            self.editing = None;
            self.on_settings = false;
            // the second click of a double one gets into the opened folder already: it opens nothing
            let before = self.files.at;
            if files.click(&mut self.files, x, y) {
                match self.entries.get(self.files.at) {
                    Some(entry) if entry.dir && !double => self.enter(entry.path.clone()),
                    Some(entry) if !entry.dir && double && before == self.files.at => self.start(),
                    _ => {}
                }
            }
        } else if settings.area.contains((x, y).into()) {
            self.on_settings = true;
            self.editing = None;
            if settings.click(&mut self.settings, x, y) && !double {
                self.change();
            }
        }
    }

    pub fn screen(&mut self, buffer: &mut Buffer) {
        let area = buffer.area;
        let theme = self.theme;
        let line = |rows: u16| Constraint::Length((area.height >= rows) as u16);
        let [head, body, info, foot] =
            Layout::vertical([line(8), Constraint::Fill(1), line(9), line(7)]).areas(area);
        let accent = theme.accent.add_modifier(Modifier::BOLD);
        if !head.is_empty() {
            put(
                buffer,
                area.x + 1,
                head.y,
                area.right(),
                &[
                    ("logutil", accent),
                    ("  choose a log   ", theme.dim),
                    (&self.chosen.config.used(), theme.dim),
                ],
            );
        }
        // on a narrow screen files and settings stand one under another, and on a low one what is chosen is visible
        let narrow = body.width < 60;
        let upper = if narrow && body.height < 30 {
            body.height
        } else {
            (body.height * 3 / 5).max(13).min(body.height)
        };
        let [top, bottom] =
            Layout::vertical([Constraint::Length(upper), Constraint::Fill(1)]).areas(body);
        let [left, right] = if !narrow {
            Layout::horizontal([Constraint::Percentage(58), Constraint::Fill(1)]).areas(top)
        } else if top.height >= 18 {
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(FIELDS.len() as u16 + 3),
            ])
            .areas(top)
        } else if self.on_settings {
            [Rect::ZERO, top]
        } else {
            [top, Rect::ZERO]
        };

        let (entries, zone) = (&self.entries, &mut self.zone);
        self.files.settle_lines(entries.len());
        let title = self.dir.display().to_string();
        let focused = !self.on_settings && self.presets.is_none();
        let cells = |at: usize| {
            let entry = &entries[at];
            let name = Cell::new(
                entry.name.as_str(),
                if entry.dir { Tone::Accent } else { Tone::Text },
            )
            .middle();
            let modified = date_time(entry.modified, zone);
            let format = Cell::new(entry.format.clone().unwrap_or_default(), Tone::Dim);
            let bytes = if entry.dir {
                String::new()
            } else {
                size(entry.size)
            };
            Some(vec![
                Cell::new(if entry.dir { "dir" } else { "file" }, Tone::Dim),
                name,
                Cell::new(bytes, Tone::Text),
                Cell::new(modified.get(..16).unwrap_or_default(), Tone::Dim),
                format,
            ])
        };
        let columns = [
            column("Type", 4, 2),
            column("Name", 0, 0),
            column("Size", 8, 1).right(),
            column("Modified", 16, 4),
            column("Format", 16, 3),
        ];
        self.places[0] = widget::draw(
            buffer,
            left,
            &theme,
            &Frame {
                title: &title,
                note: "",
                focused,
            },
            &columns,
            "No files here",
            &mut self.files,
            cells,
        );

        self.settings.settle_lines(FIELDS.len());
        let (chosen, editing, at) = (&self.chosen, &self.editing, self.settings.at);
        let cells = |line: usize| {
            let (field, title, _) = FIELDS[line];
            let title = Cell::new(
                title,
                if field == Field::Start {
                    Tone::Accent
                } else {
                    Tone::Text
                },
            );
            let value = match editing {
                Some(text) if line == at => {
                    // the end of what is typed is visible
                    let skip = text
                        .chars()
                        .count()
                        .saturating_sub(right.width.saturating_sub(20) as usize);
                    Cell::new(
                        text.chars().skip(skip).chain(['█']).collect::<String>(),
                        Tone::Text,
                    )
                }
                _ => shown(chosen, field),
            };
            Some(vec![title, value])
        };
        let file = self
            .entries
            .get(self.files.at)
            .filter(|e| !e.dir)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let columns = [column("Setting", 13, 0), column("Value", 0, 0)];
        let frame = Frame {
            title: "Settings",
            note: &cut_middle(&file, 24),
            focused: self.on_settings && self.presets.is_none(),
        };
        self.places[1] = widget::draw(
            buffer,
            right,
            &theme,
            &frame,
            &columns,
            "",
            &mut self.settings,
            cells,
        );

        if bottom.height >= 3 {
            let empty = Vec::new();
            let (title, bad, lines) = self
                .preview
                .as_ref()
                .map_or(("Preview", false, &empty), |p| {
                    (p.title.as_str(), p.bad, &p.lines)
                });
            // nobody moves along the lines of the sample: it has no selection
            let mut list = List {
                len: lines.len(),
                at: usize::MAX,
                sort: Sort::Duration,
                ..List::default()
            };
            let columns = [
                column("Time", 19, 1),
                column("From", 16, 2),
                column("Status", 6, 0),
                column("URL or message", 0, 0),
            ];
            widget::draw(
                buffer,
                bottom,
                &theme,
                &Frame {
                    title,
                    note: "",
                    focused: false,
                },
                &columns,
                "",
                &mut list,
                |at| lines.get(at).cloned(),
            );
            if bad {
                buffer.set_style(
                    Rect::new(bottom.x + 2, bottom.y, bottom.width.saturating_sub(4), 1),
                    theme.warn,
                );
            }
        }

        let (text, style) = match &self.warning {
            Some((text, _)) => (text.as_str(), theme.warn.add_modifier(Modifier::BOLD)),
            None if self.on_settings => {
                (FIELDS[self.settings.at.min(FIELDS.len() - 1)].2, theme.dim)
            }
            None => (
                "Enter opens the file with these settings; the format is detected by itself",
                theme.dim,
            ),
        };
        if !info.is_empty() {
            let room = info.width.saturating_sub(2) as usize;
            buffer.set_stringn(info.x + 1, info.y, cut_end(text, room), room, style);
        }
        let keys: &[(&str, &str, u8)] = if self.editing.is_some() {
            &[
                ("Enter", "save", 0),
                ("Esc", "cancel", 0),
                ("Ctrl+U", "clear", 1),
            ]
        } else if self.presets.is_some() {
            &[
                ("↑↓", "move", 4),
                ("type", "to find", 2),
                ("Enter", "choose", 0),
                ("Esc", "back", 0),
            ]
        } else if self.on_settings {
            &[
                ("↑↓", "move", 4),
                ("Enter", "change", 0),
                ("Tab", "files", 1),
                ("F10", "start", 2),
                ("Esc", "exit", 0),
            ]
        } else {
            &[
                ("↑↓", "move", 4),
                ("Enter", "open", 0),
                ("h", "up", 3),
                ("Tab", "settings", 1),
                ("F10", "start", 2),
                ("Esc", "exit", 0),
            ]
        };
        hints(buffer, foot, &theme, keys.to_vec());

        if let Some(presets) = &mut self.presets {
            presets.draw(buffer, body, &theme, "");
        }
    }
}

/// A log has almost no control characters, an archive or a program has many.
fn is_binary(head: &[u8]) -> bool {
    head.iter()
        .filter(|c| **c < 32 && !matches!(**c, b'\t' | b'\n' | b'\r' | 0x1b))
        .count()
        * 50
        > head.len()
}

/// The value of a field for editing.
fn value(settings: &Settings, field: Field) -> String {
    match field {
        Field::Count => match settings.count {
            None | Some(Count::New) => "0".into(),
            Some(Count::All) => "-1".into(),
            Some(Count::Last(count)) => count.to_string(),
        },
        Field::Top => settings.top.map_or(String::new(), |top| top.to_string()),
        Field::Show => settings.show.join(","),
        _ => String::new(),
    }
}

fn shown(settings: &Settings, field: Field) -> Cell {
    let or = |value: String, none: &str| {
        if value.is_empty() {
            Cell::new(none, Tone::Dim)
        } else {
            Cell::new(value, Tone::Text)
        }
    };
    match field {
        Field::Preset => or(settings.preset.clone().unwrap_or_default(), AUTO),
        Field::Count => match settings.count {
            None if !settings.show.is_empty() => Cell::new("the whole file", Tone::Text),
            None | Some(Count::New) => Cell::new("0, only new lines", Tone::Text),
            Some(Count::All) => Cell::new("-1, the whole file", Tone::Text),
            Some(Count::Last(count)) => Cell::new(format!("{count}, last lines"), Tone::Text),
        },
        Field::Top => or(value(settings, field), "all"),
        Field::Show => or(value(settings, field), "the screen"),
        Field::Log if settings.log => Cell::new("yes", Tone::Good),
        Field::Log => Cell::new("no", Tone::Dim),
        Field::Start => Cell::default(),
    }
}

fn set(settings: &mut Settings, field: Field, text: &str) -> Result<(), String> {
    let text = text.trim();
    match field {
        Field::Count => {
            settings.count = Some(match text.parse::<i64>() {
                Ok(-1) => Count::All,
                Ok(0) => Count::New,
                Ok(count @ 1..) => Count::Last(count as u64),
                _ => return Err("Count must be a number: -1, 0 or more".into()),
            })
        }
        Field::Top if text.is_empty() => settings.top = None,
        Field::Top => {
            settings.top = Some(
                text.parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Top N must be a number, 1 or more")?,
            )
        }
        Field::Show => {
            settings.show = text
                .split(',')
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect()
        }
        _ => {}
    }
    Ok(())
}
