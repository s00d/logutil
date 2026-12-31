//! The window for choosing a file: folders, settings, preview, warnings.

mod common;

use common::screen::{find, key, mouse, text};
use common::{built_in, log, temp, utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use logutil::data::load::Count;
use logutil::data::open::Input;
use logutil::mode::Settings;
use logutil::ui::picker::{Outcome, Picker};
use logutil::ui::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::path::Path;

struct Window {
    picker: Picker,
    buffer: Buffer,
}

impl Window {
    fn new(dir: &Path) -> Window {
        Window::with(
            dir,
            Settings {
                input: None,
                count: None,
                preset: None,
                config: built_in(),
                filters: Vec::new(),
                show: Vec::new(),
                top: None,
                log: false,
            },
        )
    }

    fn with(dir: &Path, settings: Settings) -> Window {
        let mut window = Window {
            picker: Picker::new(settings, dir.to_path_buf(), utc(), Theme::rich()),
            buffer: Buffer::empty(Rect::new(0, 0, 130, 40)),
        };
        window.draw();
        window
    }

    fn draw(&mut self) {
        while self.picker.work() {}
        self.buffer.reset();
        self.picker.screen(&mut self.buffer);
    }

    fn keys(&mut self, names: &str) -> &mut Self {
        for name in names.split(' ') {
            self.picker.key(key(name));
        }
        self.draw();
        self
    }

    fn write(&mut self, letters: &str) -> &mut Self {
        letters.chars().for_each(|c| {
            self.picker
                .key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
        });
        self.draw();
        self
    }

    fn click(&mut self, what: &str) -> &mut Self {
        let (x, y) = find(&self.buffer, what)
            .unwrap_or_else(|| panic!("«{what}» is not on the screen:\n{}", text(&self.buffer)));
        self.picker
            .mouse(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        self.draw();
        self
    }

    #[track_caller]
    fn has(&self, what: &str) {
        assert!(
            text(&self.buffer).contains(what),
            "«{what}» is not on the screen:\n{}",
            text(&self.buffer)
        );
    }

    fn started(&mut self) -> Option<Settings> {
        match self.picker.outcome.take()? {
            Outcome::Start(settings) => Some(*settings),
            Outcome::Quit => None,
        }
    }
}

fn opened(settings: Option<Settings>, name: &str) -> bool {
    matches!(settings.unwrap().input, Some(Input::Path(path)) if path.ends_with(name))
}

fn folder() -> tempfile::TempDir {
    let dir = temp();
    std::fs::create_dir(dir.path().join("inner")).unwrap();
    std::fs::copy(log("nginx.combined.log"), dir.path().join("web.log")).unwrap();
    std::fs::copy(log("kafka.log"), dir.path().join("inner/broker.log")).unwrap();
    std::fs::write(dir.path().join("zero.log"), "").unwrap();
    dir
}

#[test]
fn files_are_listed_and_previewed() {
    let dir = folder();
    let mut window = Window::new(dir.path());
    let screen = text(&window.buffer);
    let order: Vec<usize> = ["dir  .. ", "dir  inner ", "file web.log ", "file zero.log "]
        .iter()
        .map(|n| screen.find(n).unwrap_or_else(|| panic!("{n}\n{screen}")))
        .collect();
    assert!(order.is_sorted());
    for what in [
        "combined",
        "empty",
        "of 200 lines match",
        "10.77.1.1",
        "GET /",
        "2026-",
        "0, only new lines",
    ] {
        window.has(what);
    }
    // into a folder and back; the folder that was left is selected
    window.click("inner");
    window.has("broker.log");
    window.keys("h Enter");
    window.has("broker.log");
    window.keys("h j Enter");
    assert!(opened(window.started(), "web.log"));
}

#[test]
fn settings_are_edited_and_passed() {
    let dir = folder();
    let mut window = Window::new(dir.path());
    // Count: a wrong number stays in the field with an explanation
    window.keys("Tab j Enter").write("x");
    window.keys("Enter");
    window.has("Count must be a number");
    window.has("0x█");
    window
        .keys("Enter Backspace Backspace")
        .write("-1")
        .keys("Enter");
    window.has("-1, the whole file");
    window
        .keys("j Enter")
        .write("25")
        .keys("Enter j Enter")
        .write("ip, bots")
        .keys("Enter");
    for what in ["25", "ip,bots"] {
        window.has(what);
    }
    window.keys("j Space F10");
    let settings = window.started().unwrap();
    assert_eq!(
        (settings.count, settings.top, settings.show, settings.log),
        (
            Some(Count::All),
            Some(25),
            vec!["ip".to_string(), "bots".into()],
            true
        )
    );
    // Esc cancels the editing, the second Esc leaves
    window.keys("k k Enter").write("9").keys("Esc");
    window.has("25");
    window.keys("Esc");
    assert!(matches!(window.picker.outcome, Some(Outcome::Quit)));
}

/// A format is chosen from a list, there is no need to type it. An own one stands together with the built-in ones.
#[test]
fn a_format_is_chosen() {
    let dir = folder();
    let own = common::own(
        &temp(),
        "[[format]]\nname = \"mine\"\nline = '$remote_addr - $remote_user [$time_local] \"$request\" $status nonsense'\n",
    );
    let mut window = Window::with(
        dir.path(),
        Settings {
            config: own,
            ..common::settings(Path::new(""))
        },
    );
    window.keys("Tab Enter");
    window.has("combined");
    window.has("100%");
    window.write("mine").keys("Enter");
    // the chosen format is told where it did not fit
    window.has("mine: 0 of 200 lines match; line 1, column ");
    window.keys("Enter Home Enter");
    window.has("of 200 lines match");
    window.has("combined: ");
    window.keys("Enter").write("common").keys("Enter F10");
    assert!(window.started().unwrap().preset.is_some());
}

#[test]
fn clicks_and_warnings() {
    let dir = folder();
    let mut window = Window::new(dir.path());
    window.keys("Home F10");
    window.has("No file selected");
    assert!(window.started().is_none());
    window.click("file zero.log");
    assert!(window.started().is_none());
    window.click("file zero.log");
    assert!(opened(window.started(), "zero.log"));
    window
        .click("file web.log")
        .click("Log to file")
        .click("▶ Start");
    assert!(window.started().unwrap().log);
    std::fs::remove_file(dir.path().join("web.log")).unwrap();
    window.keys("F10");
    window.has("no longer exists");
    for width in 24..60 {
        window.buffer = Buffer::empty(Rect::new(0, 0, width, 24));
        window.draw();
        let text = text(&window.buffer);
        let last = text.lines().last().unwrap();
        assert!(
            last.contains("Enter") && last.contains("Esc exit"),
            "{width}\n{text}"
        );
    }
    for state in ["Tab", "Tab", "p"] {
        window.keys(state);
        for (width, height) in
            (1..=90).flat_map(|width| (1..=34).map(move |height| (width, height)))
        {
            window.buffer = Buffer::empty(Rect::new(0, 0, width, height));
            window.draw();
            let selected = window
                .buffer
                .content
                .iter()
                .any(|cell| cell.bg == Theme::rich().selected.bg.unwrap());
            assert!(
                selected || width < 20 || height < 5,
                "{state} {width}x{height}\n{}",
                text(&window.buffer)
            );
        }
    }
}
