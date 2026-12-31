//! A screen without a terminal: real loading, real keys, drawing into memory.

use super::{settings, utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use logutil::blocks::answers::Rows;
use logutil::blocks::list::List;
use logutil::data::stats::Stats;
use logutil::data::store::Store;
use logutil::mode::Settings;
use logutil::ui::app::{App, Stage, Window};
use logutil::ui::draw;
use logutil::ui::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Screen {
    pub app: App,
    pub buffer: Buffer,
    pub copied: Rc<RefCell<Vec<String>>>,
    pub broken_clipboard: Rc<RefCell<bool>>,
}

pub fn key(name: &str) -> KeyEvent {
    let code = match name {
        "Enter" => KeyCode::Enter,
        "Esc" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "BackTab" => KeyCode::BackTab,
        "Up" => KeyCode::Up,
        "Down" => KeyCode::Down,
        "Left" => KeyCode::Left,
        "Right" => KeyCode::Right,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PgUp" => KeyCode::PageUp,
        "PgDn" => KeyCode::PageDown,
        "Backspace" => KeyCode::Backspace,
        "Space" => KeyCode::Char(' '),
        "F10" => KeyCode::F(10),
        one => KeyCode::Char(one.chars().next().unwrap()),
    };
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub fn mouse(kind: MouseEventKind, x: u16, y: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }
}

pub fn text(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        let mut skip = 0;
        for x in 0..buffer.area.width {
            // a wide character takes two cells
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let symbol = buffer[(x, y)].symbol();
            skip = unicode_width::UnicodeWidthStr::width(symbol).saturating_sub(1);
            line.push_str(symbol);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Where on the screen the text stands.
pub fn find(buffer: &Buffer, what: &str) -> Option<(u16, u16)> {
    text(buffer).lines().enumerate().find_map(|(y, line)| {
        line.find(what)
            .map(|at| (line[..at].chars().count() as u16, y as u16))
    })
}

impl Screen {
    pub fn open(settings: Settings) -> Screen {
        let copied = Rc::new(RefCell::new(Vec::new()));
        let broken = Rc::new(RefCell::new(false));
        let (into, fails) = (copied.clone(), broken.clone());
        let clipboard = Box::new(move |text: &str| {
            if *fails.borrow() {
                return Err("no display".to_string());
            }
            into.borrow_mut().push(text.to_string());
            Ok("Copied")
        });
        let app = App::open(settings, utc(), Theme::rich(), clipboard).unwrap();
        let mut screen = Screen {
            app,
            buffer: Buffer::empty(Rect::new(0, 0, 140, 45)),
            copied,
            broken_clipboard: broken,
        };
        screen.draw();
        screen
    }

    /// The whole file, loading is finished.
    pub fn whole(path: &Path) -> Screen {
        Screen::ready(settings(path))
    }

    pub fn ready(settings: Settings) -> Screen {
        let mut screen = Screen::open(settings);
        screen.loaded();
        screen.settle();
        screen
    }

    pub fn store(&self) -> &Store {
        &self.app.answers.store
    }

    /// Counters of the whole log, without a filter.
    pub fn all(&self) -> &Stats {
        &self.store().stats
    }

    /// The list that obeys the keys.
    pub fn list(&self) -> &List {
        match self.app.windows.last() {
            Some(Window::Record(record)) => &record.list,
            _ => &self.app.page().states[self.app.page().focus].list,
        }
    }

    /// The records in the list that obeys the keys.
    pub fn rows(&self) -> Rows<'_> {
        let page = self.app.page();
        page.states[page.focus].asked.rows(&self.app.answers)
    }

    pub fn copied(&self) -> String {
        self.copied.borrow_mut().pop().expect("nothing was copied")
    }

    pub fn loaded(&mut self) {
        self.wait("the file is loaded", |s| {
            s.app.progress.stage != Stage::Loading
        });
    }

    pub fn size(&mut self, width: u16, height: u16) -> &mut Self {
        self.buffer = Buffer::empty(Rect::new(0, 0, width, height));
        self.draw();
        self.settle();
        self
    }

    pub fn draw(&mut self) {
        self.buffer.reset();
        draw::screen(&mut self.app, &mut self.buffer);
    }

    pub fn text(&self) -> String {
        text(&self.buffer)
    }

    pub fn keys(&mut self, names: &str) -> &mut Self {
        for name in names.split(' ') {
            self.app.key(key(name));
            self.app.prepare();
        }
        self.settle();
        self
    }

    pub fn write(&mut self, letters: &str) -> &mut Self {
        for letter in letters.chars() {
            self.app
                .key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE));
        }
        self.settle();
        self
    }

    pub fn click(&mut self, at: (u16, u16)) -> &mut Self {
        self.app
            .mouse(mouse(MouseEventKind::Down(MouseButton::Left), at.0, at.1));
        self.settle();
        self
    }

    pub fn find(&self, what: &str) -> (u16, u16) {
        find(&self.buffer, what)
            .unwrap_or_else(|| panic!("«{what}» is not on the screen:\n{}", self.text()))
    }

    /// Finishes everything that is counted in the background.
    pub fn settle(&mut self) {
        self.wait("background work is over", |s| {
            let answers = &s.app.answers;
            !answers.is_busy()
                && s.app.whole.is_ready(answers)
                && s.app.page().is_ready(&s.app.visible.1, answers)
        });
    }

    /// Waits for a state of the screen, not for a time.
    pub fn wait(&mut self, what: &str, ready: impl Fn(&Screen) -> bool) {
        let started = Instant::now();
        loop {
            self.app.pull();
            self.app.prepare();
            self.draw();
            if ready(self) {
                return;
            }
            assert!(self.app.failed.is_none(), "{:?}", self.app.failed);
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "never happened: {what}\n{}",
                self.text()
            );
            std::thread::yield_now();
        }
    }

    pub fn wait_text(&mut self, what: &str) {
        self.wait(what, |s| s.text().contains(what));
    }

    #[track_caller]
    pub fn has(&self, what: &str) {
        assert!(
            self.text().contains(what),
            "«{what}» is not on the screen:\n{}",
            self.text()
        );
    }

    #[track_caller]
    pub fn hasnt(&self, what: &str) {
        assert!(
            !self.text().contains(what),
            "«{what}» is on the screen:\n{}",
            self.text()
        );
    }

    /// The line of the screen that has this text.
    #[track_caller]
    pub fn line(&self, what: &str) -> String {
        self.text()
            .lines()
            .find(|l| l.contains(what))
            .unwrap_or_else(|| panic!("«{what}» is not on the screen:\n{}", self.text()))
            .to_string()
    }
}
