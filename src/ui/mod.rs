//! The screen: `app` keeps the state and takes keys, `draw` draws a page by its description, `widget` frames and
//! lists, `windows` a whole record and the windows for choosing, `picker` the choice of a file. Here are the terminal
//! and the main loop.

pub mod app;
pub mod draw;
pub mod input;
pub mod picker;
pub mod theme;
pub mod widget;
pub mod windows;

use crate::data::open::Input;
use crate::format::time::Zone;
use crate::mode::{Mode, Settings};
use anyhow::{Context, Result, bail};
use app::{App, Clipboard, Stage};
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use picker::{Outcome, Picker};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{IsTerminal, Stdout, stdout};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use theme::Theme;

type Screen = Terminal<CrosstermBackend<Stdout>>;

/// Takes the terminal and gives it back at any exit.
struct Guard;

impl Guard {
    fn new() -> Result<Guard> {
        // at a panic the program ends at once, destructors do not run
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        enable_raw_mode().context("Cannot control the terminal")?;
        let guard = Guard;
        execute!(
            stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        Ok(guard)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
    }
}

fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(
        stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}

/// The program is asked to end: the terminal window was closed, `kill`. The terminal must be given back in this case
/// too.
#[derive(Clone, Default)]
struct Signal(Arc<AtomicUsize>);

impl Signal {
    fn listen() -> Result<Signal> {
        let signal = Signal::default();
        #[cfg(unix)]
        for number in [
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
            signal_hook::consts::SIGINT,
        ] {
            signal_hook::flag::register_usize(number, signal.0.clone(), number as usize)?;
        }
        Ok(signal)
    }

    fn came(&self) -> bool {
        self.0.load(Ordering::Relaxed) != 0
    }

    /// Ends as if nobody had caught the signal: the one who sent it sees this.
    fn obey(&self) {
        #[cfg(unix)]
        if self.came() {
            let _ = signal_hook::low_level::emulate_default_handler(
                self.0.load(Ordering::Relaxed) as i32
            );
        }
    }
}

/// Frames more frequent than this are not visible.
const FRAME: Duration = Duration::from_millis(33);

/// `Some`: printing to the console was asked for in the window for choosing.
pub fn run(mut settings: Settings) -> Result<Option<Mode>> {
    if !stdout().is_terminal() {
        bail!(
            "The output is not a terminal. To print use --show NAME, for example --show ip, or --follow"
        );
    }
    let start =
        |settings: Settings| App::open(settings, Zone::system(), Theme::detect(), clipboard());
    // a folder is named instead of a file: choosing begins in it, even if the settings name a file
    let mut folder = None;
    if let Some(Input::Path(path)) = &settings.input
        && path.is_dir()
    {
        folder = Some(path.canonicalize()?);
        settings.input = None;
    }
    // errors in the file and the settings are visible before the screen is taken
    let mut opened = if settings.input.is_some() {
        Some(start(settings.clone())?)
    } else {
        None
    };
    let signal = Signal::listen()?;
    let guard = Guard::new()?;
    let mut screen = Terminal::new(CrosstermBackend::new(stdout()))?;
    if opened.is_none() {
        let dir = match folder {
            Some(dir) => dir,
            None => std::env::current_dir().context("Cannot read the current directory")?,
        };
        let mut picker = Picker::new(settings, dir, Zone::system(), Theme::detect());
        while opened.is_none() {
            let Some(chosen) = pick(&mut screen, &mut picker, &signal)? else {
                drop(guard);
                signal.obey();
                return Ok(None);
            };
            if !chosen.show.is_empty() {
                return Ok(Some(Mode::Print(chosen)));
            }
            match start(chosen) {
                Ok(app) => opened = Some(app),
                Err(e) => picker.warn(format!("{e:#}")),
            }
        }
    }
    let Some(mut app) = opened else {
        return Ok(None);
    };
    let result = watch(&mut screen, &mut app, &signal);
    drop(guard);
    signal.obey();
    result?;
    if let Some(text) = &app.warning {
        eprintln!("logutil: {text}");
    }
    match app.failed.take() {
        Some(text) => bail!(text),
        None => Ok(None),
    }
}

fn pick(screen: &mut Screen, picker: &mut Picker, signal: &Signal) -> Result<Option<Settings>> {
    let mut dirty = true;
    loop {
        if dirty {
            screen.draw(|frame| picker.screen(frame.buffer_mut()))?;
        }
        dirty = false;
        // the preview is counted while there are no keys
        let idle = !event::poll(Duration::ZERO)?;
        if idle && picker.work() {
            dirty = true;
            continue;
        }
        if event::poll(Duration::from_millis(200))? {
            match event::read()? {
                Event::Key(key) => picker.key(key),
                Event::Mouse(mouse) => picker.mouse(mouse),
                Event::Paste(text) => picker.paste(&text),
                _ => {}
            }
            dirty = true;
        }
        if signal.came() {
            return Ok(None);
        }
        match picker.outcome.take() {
            Some(Outcome::Quit) => return Ok(None),
            Some(Outcome::Start(settings)) => return Ok(Some(*settings)),
            None => {}
        }
    }
}

fn watch(screen: &mut Screen, app: &mut App, signal: &Signal) -> Result<()> {
    let (mut dirty, mut touched) = (true, true);
    let mut drawn = Instant::now();
    let mut generation = 0;
    loop {
        dirty |= app.pull();
        // the first data and the end of loading do not wait for a frame
        touched |= std::mem::replace(&mut generation, app.generation) != app.generation;
        if app.is_done() || signal.came() {
            return Ok(());
        }
        // the screen answers a key at once, and data not more often than frames
        if touched || dirty && drawn.elapsed() >= FRAME {
            screen.draw(|frame| draw::screen(app, frame.buffer_mut()))?;
            drawn = Instant::now();
            (dirty, touched) = (false, false);
        }
        let busy = dirty || app.progress.stage == Stage::Loading || app.answers.is_busy();
        if event::poll(Duration::from_millis(if app.behind {
            0
        } else if busy {
            2
        } else {
            20
        }))? {
            // keys that have piled up are handled before redrawing
            while event::poll(Duration::ZERO)? {
                match event::read()? {
                    Event::Key(key) => app.key(key),
                    Event::Mouse(mouse) => app.mouse(mouse),
                    Event::Paste(text) => app.paste(&text),
                    _ => {}
                }
                touched = true;
                app.prepare();
            }
        }
    }
}

/// The system clipboard, and over SSH and where there is none, the clipboard of the terminal (OSC 52).
fn clipboard() -> Clipboard {
    let remote = std::env::var_os("SSH_TTY").is_some();
    // on Linux the contents live as long as their owner
    let mut board: Option<arboard::Clipboard> = None;
    Box::new(move |text| {
        if !remote {
            if board.is_none() {
                board = arboard::Clipboard::new().ok();
            }
            if board
                .as_mut()
                .is_some_and(|board| board.set_text(text).is_ok())
            {
                return Ok("Copied");
            }
        }
        execute!(stdout(), CopyToClipboard::to_clipboard_from(text))
            .map(|()| "Sent to the terminal clipboard")
            .map_err(|e| e.to_string())
    })
}
