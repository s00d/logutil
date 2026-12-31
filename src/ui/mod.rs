//! Экран: `app` хранит состояние и принимает клавиши, `draw` рисует страницу по её описанию, `widget` рамки и списки,
//! `windows` запись целиком и окна выбора, `picker` выбор файла. Здесь терминал и главный цикл.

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

/// Занимает терминал и возвращает его при любом выходе.
struct Guard;

impl Guard {
    fn new() -> Result<Guard> {
        // при панике программа завершается сразу, деструкторы не работают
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

/// Программу просят завершиться: закрыли окно терминала, `kill`. Терминал нужно вернуть и в этом случае.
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

    /// Завершается так, как если бы сигнал никто не ловил: тот, кто его послал, видит это.
    fn obey(&self) {
        #[cfg(unix)]
        if self.came() {
            let _ = signal_hook::low_level::emulate_default_handler(
                self.0.load(Ordering::Relaxed) as i32
            );
        }
    }
}

/// Кадры чаще этого не видны.
const FRAME: Duration = Duration::from_millis(33);

/// Ответ `Some`: в окне выбора попросили печать в консоль.
pub fn run(mut settings: Settings) -> Result<Option<Mode>> {
    if !stdout().is_terminal() {
        bail!(
            "The output is not a terminal. To print use --show NAME, for example --show ip, or --follow"
        );
    }
    let start =
        |settings: Settings| App::open(settings, Zone::system(), Theme::detect(), clipboard());
    // вместо файла назван каталог: выбор начинается в нём, даже если файл записан в настройках
    let mut folder = None;
    if let Some(Input::Path(path)) = &settings.input
        && path.is_dir()
    {
        folder = Some(path.canonicalize()?);
        settings.input = None;
    }
    // ошибки в файле и настройках видны до того, как занят экран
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
        // предпросмотр считается, пока нет клавиш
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
        // первые данные и конец загрузки кадра не ждут
        touched |= std::mem::replace(&mut generation, app.generation) != app.generation;
        if app.is_done() || signal.came() {
            return Ok(());
        }
        // на клавишу экран отвечает сразу, на данные не чаще кадров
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
            // накопившиеся нажатия обрабатываются до перерисовки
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

/// Системный буфер, а по SSH и там, где его нет, буфер терминала (OSC 52).
fn clipboard() -> Clipboard {
    let remote = std::env::var_os("SSH_TTY").is_some();
    // в Linux содержимое живёт, пока жив владелец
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
