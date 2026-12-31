use anyhow::{Error, Result};
use logutil::cli::Cli;
use logutil::mode::Mode;
use logutil::{console, ui};
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match Mode::new(Cli::read()).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        // `logutil ... | head`: the reader got what it wanted
        Err(error) if is_closed(&error) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("logutil: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(mode: Mode) -> Result<()> {
    if let Mode::Screen(settings) | Mode::Print(settings) | Mode::Follow(settings) = &mode
        && settings.log
    {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("app.log")?;
        // what is chosen on the screen gets here for the second time: the log is being kept already
        let _ = env_logger::Builder::new()
            .filter_level(log::LevelFilter::Info)
            .target(env_logger::Target::Pipe(Box::new(file)))
            .try_init();
    }
    match mode {
        Mode::List(config) => Ok(io::stdout().write_all(config.list().as_bytes())?),
        Mode::Print(settings) => console::print(&settings),
        Mode::Follow(settings) => console::follow(&settings),
        Mode::Screen(settings) => match ui::run(settings)? {
            Some(chosen) => run(chosen),
            None => Ok(()),
        },
    }
}

fn is_closed(error: &Error) -> bool {
    error.chain().any(|e| {
        e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    })
}
