//! Choosing a file when the program is started without a file.

use super::draw::hints;
use super::input::{Clicks, walk};
use super::theme::Theme;
use super::widget::{self, Frame, Place, put};
use crate::blocks::list::{List, Sort};
use crate::blocks::table::{Cell, Column, Field as Kind, Tone};
use crate::data::open::{Input, peek};
use crate::format::detect::{coverage, detect, pieces};
use crate::format::meaning::{LEVELS, NO_TIME};
use crate::format::time::{Clock, Zone};
use crate::format::{Parsed, Scratch};
use crate::mode::Settings;
use crate::text::{clean, cut_end, date_time, size, url};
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

struct Preview {
    path: PathBuf,
    title: String,
    /// Bad: less than half of the lines fitted.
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
    place: Place,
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
            // this list has no order
            files: List {
                sort: Sort::Duration,
                ..List::default()
            },
            place: Place::default(),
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
            if self.preview.as_ref().is_none_or(|p| p.path != path) {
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
            self.chosen.preset.as_deref(),
            &mut clock,
        );
        let (good, all) = coverage(&reader, &head, &mut clock);
        preview.title = format!("{}: {good} of {all} lines match", reader.name());
        preview.bad = good * 2 < all;
        let mut scratch = Scratch::default();
        if good < all && self.chosen.preset.is_some() {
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
        for line in pieces(&reader, &head, 200, &mut clock).iter().take(60) {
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
        let Some(file) = self.file() else {
            return self.warn("No file selected: choose a log".into());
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

    fn up(&mut self) {
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.enter(parent);
        }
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
        match key.code {
            _ if control => {}
            KeyCode::Esc | KeyCode::Char('q') => self.outcome = Some(Outcome::Quit),
            code if walk(&mut self.files, code) => {}
            KeyCode::Char('k') => self.files.step(-1),
            KeyCode::Char('j') => self.files.step(1),
            KeyCode::Char('g') => self.files.home(),
            KeyCode::Char('G') => self.files.end(),
            KeyCode::Enter => self.open_entry(),
            KeyCode::Char('h') | KeyCode::Backspace => self.up(),
            _ => {}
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
                self.files.step(by);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let double = self.clicks.is_double(x, y);
                self.click(x, y, double);
            }
            _ => {}
        }
    }

    fn click(&mut self, x: u16, y: u16, double: bool) {
        let place = self.place.clone();
        // the second click of a double one gets into the opened folder already: it opens nothing
        let before = self.files.at;
        if place.area.contains((x, y).into()) && place.click(&mut self.files, x, y) {
            match self.entries.get(self.files.at) {
                Some(entry) if entry.dir && !double => self.enter(entry.path.clone()),
                Some(entry) if !entry.dir && double && before == self.files.at => self.start(),
                _ => {}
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
        // on a low screen what is chosen is visible
        let upper = (body.height * 3 / 5).max(13).min(body.height);
        let [top, bottom] =
            Layout::vertical([Constraint::Length(upper), Constraint::Fill(1)]).areas(body);

        let (entries, zone) = (&self.entries, &mut self.zone);
        self.files.settle_lines(entries.len());
        let title = self.dir.display().to_string();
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
        self.place = widget::draw(
            buffer,
            top,
            &theme,
            &Frame {
                title: &title,
                note: "",
                focused: true,
            },
            &columns,
            "No files here",
            &mut self.files,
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
            None => (
                "Enter opens the file; the format is detected by itself",
                theme.dim,
            ),
        };
        if !info.is_empty() {
            let room = info.width.saturating_sub(2) as usize;
            buffer.set_stringn(info.x + 1, info.y, cut_end(text, room), room, style);
        }
        let keys = vec![
            ("↑↓", "move", 2),
            ("Enter", "open", 0),
            ("h", "up", 1),
            ("Esc", "exit", 0),
        ];
        hints(buffer, foot, &theme, keys);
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
