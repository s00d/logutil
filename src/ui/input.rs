//! Keys: one table that gives the actions, the hints at the bottom and the help window.

use crate::blocks::list::List;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Step(isize),
    Page(isize),
    Home,
    End,
    /// The neighbour block, hour, record.
    Side(isize),
    Open,
    Copy,
    Find,
    Filter,
    TypeFilter,
    Group,
    Format,
    Sort,
    Zoom(i32),
    Tab(usize),
    TurnTab(isize),
    Pause,
    Back,
    Help,
    Quit,
}

pub struct Binding {
    keys: &'static [(Key, Action)],
    /// What the keys are called in the help and what they do.
    pub names: &'static str,
    pub about: &'static str,
    /// What they are called at the bottom of the screen. The larger the number, the sooner the hint disappears when
    /// there is little space.
    pub hint: &'static str,
    pub rank: u8,
}

impl Binding {
    pub fn action(&self) -> Action {
        self.keys[0].1
    }
}

enum Key {
    Code(KeyCode),
    Control(char),
}

const fn key(c: char) -> Key {
    Key::Code(KeyCode::Char(c))
}

use Action::*;
use Key::{Code, Control};

pub const KEYS: &[Binding] = &[
    Binding {
        keys: &[
            (Code(KeyCode::Up), Step(-1)),
            (Code(KeyCode::Down), Step(1)),
            (key('k'), Step(-1)),
            (key('j'), Step(1)),
        ],
        names: "↑ ↓  k j",
        about: "move",
        hint: "↑↓",
        rank: 6,
    },
    Binding {
        keys: &[
            (Code(KeyCode::Left), Side(-1)),
            (Code(KeyCode::Right), Side(1)),
            (key('h'), Side(-1)),
            (key('l'), Side(1)),
        ],
        names: "← →  h l",
        about: "panel; hour in the heatmap; previous and next record",
        hint: "←→",
        rank: 5,
    },
    Binding {
        keys: &[(Code(KeyCode::Enter), Open)],
        names: "Enter",
        about: "open details of the selected",
        hint: "Enter",
        rank: 2,
    },
    Binding {
        keys: &[(key('y'), Copy), (key('c'), Copy)],
        names: "y  c",
        about: "copy the selected in full",
        hint: "y",
        rank: 7,
    },
    Binding {
        keys: &[(key('/'), Find)],
        names: "/",
        about: "search in lines (records) or find in a table",
        hint: "/",
        rank: 3,
    },
    Binding {
        keys: &[(key('f'), Filter)],
        names: "f",
        about: "filter all tabs by the selected",
        hint: "f",
        rank: 4,
    },
    Binding {
        keys: &[(key('F'), TypeFilter)],
        names: "F",
        about: "type a filter: status >= 500, apikey = KEY, url contains /api, error",
        hint: "F",
        rank: 4,
    },
    Binding {
        keys: &[(key('b'), Group)],
        names: "b",
        about: "group by any field: API key, user, host, argument",
        hint: "b",
        rank: 4,
    },
    Binding {
        keys: &[(key('p'), Format)],
        names: "p",
        about: "read the log as another format",
        hint: "p",
        rank: 8,
    },
    Binding {
        keys: &[(key('s'), Sort)],
        names: "s",
        about: "change sorting (or click a column title)",
        hint: "s",
        rank: 7,
    },
    Binding {
        keys: &[
            (key('+'), Zoom(-1)),
            (key('='), Zoom(-1)),
            (key('-'), Zoom(1)),
        ],
        names: "+ -",
        about: "Timeline: finer and coarser",
        hint: "+-",
        rank: 3,
    },
    Binding {
        keys: &[(key(' '), Pause)],
        names: "Space",
        about: "pause and resume new lines",
        hint: "Space",
        rank: 9,
    },
    Binding {
        keys: &[
            (Code(KeyCode::Tab), TurnTab(1)),
            (Code(KeyCode::BackTab), TurnTab(-1)),
            (key('t'), TurnTab(1)),
            (key('T'), TurnTab(-1)),
        ],
        names: "1-9  Tab  Shift+Tab",
        about: "tabs (also t, T)",
        hint: "",
        rank: 0,
    },
    Binding {
        keys: &[
            (Code(KeyCode::PageUp), Page(-1)),
            (Code(KeyCode::PageDown), Page(1)),
            (Control('b'), Page(-1)),
            (Control('f'), Page(1)),
            (Control('u'), Page(-1)),
            (Control('d'), Page(1)),
        ],
        names: "PgUp PgDn  Ctrl+B F",
        about: "move by a page",
        hint: "",
        rank: 0,
    },
    Binding {
        keys: &[
            (Code(KeyCode::Home), Home),
            (Code(KeyCode::End), End),
            (key('g'), Home),
            (key('G'), End),
        ],
        names: "Home End  g G",
        about: "first and last; Home follows new lines",
        hint: "",
        rank: 0,
    },
    Binding {
        keys: &[(Code(KeyCode::Esc), Back)],
        names: "Esc",
        about: "one step back: window, search, filter",
        hint: "Esc",
        rank: 1,
    },
    Binding {
        keys: &[(key('?'), Help), (Code(KeyCode::F(1)), Help)],
        names: "?  F1",
        about: "this list",
        hint: "?",
        rank: 0,
    },
    Binding {
        keys: &[(key('q'), Quit), (Control('c'), Quit)],
        names: "q  Ctrl+C",
        about: "quit",
        hint: "q",
        rank: 0,
    },
];

pub fn action(event: &KeyEvent) -> Option<Action> {
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    if let KeyCode::Char(digit @ '1'..='9') = event.code
        && !control
    {
        return Some(Tab(digit as usize - '1' as usize));
    }
    let suits = |key: &Key| match key {
        Code(code) => !control && *code == event.code,
        Control(letter) => {
            control && matches!(event.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(letter))
        }
    };
    KEYS.iter()
        .flat_map(|binding| binding.keys)
        .find(|(key, _)| suits(key))
        .map(|(_, action)| *action)
}

/// Editing one line of text. Returns whether the field took this key.
pub fn edit(text: &mut String, event: &KeyEvent) -> bool {
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    match event.code {
        KeyCode::Char('u' | 'w') if control => text.clear(),
        KeyCode::Char(c) if !control => text.push(c),
        KeyCode::Backspace => {
            text.pop();
        }
        _ => return false,
    }
    true
}

/// Keys of movement, the same in any list. `false`: it is not one of them.
pub fn walk(list: &mut List, code: KeyCode) -> bool {
    match code {
        KeyCode::Up => list.step(-1),
        KeyCode::Down => list.step(1),
        KeyCode::PageUp => list.turn(-1),
        KeyCode::PageDown => list.turn(1),
        KeyCode::Home => list.home(),
        KeyCode::End => list.end(),
        _ => return false,
    }
    true
}

/// The last click: a second one at the same place soon after it is a double click.
#[derive(Default)]
pub struct Clicks(Option<(Instant, u16, u16)>);

impl Clicks {
    pub fn is_double(&mut self, x: u16, y: u16) -> bool {
        let double = self.0.is_some_and(|(at, a, b)| {
            at.elapsed() < Duration::from_millis(400) && (a, b) == (x, y)
        });
        self.0 = (!double).then(|| (Instant::now(), x, y));
        double
    }
}
