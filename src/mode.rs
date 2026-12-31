//! Options and settings -> what to do. All default values are chosen here.

use crate::cli::{self, Cli};
use crate::config::{Config, Places};
use crate::data::condition::parse;
use crate::data::load::{Count, Options};
use crate::data::open::Input;
use crate::data::store::Store;
use anyhow::{Context, Result};
use std::io::IsTerminal;
use std::sync::Arc;

/// What to read and show, and how.
#[derive(Clone)]
pub struct Settings {
    /// `None`: the file is chosen on the screen.
    pub input: Option<Input>,
    /// `None`: how much to read depends on what is done with it.
    pub count: Option<Count>,
    pub preset: Option<String>,
    pub config: Arc<Config>,
    /// Conditions of the filter as they were written.
    pub filters: Vec<String>,
    /// Which tabs and fields to print.
    pub show: Vec<String>,
    pub top: Option<usize>,
    pub log: bool,
}

impl Settings {
    pub fn options(&self, count: Count, follow: bool) -> Result<Options> {
        let input = self.input.clone().context("No file")?;
        Ok(Options {
            input,
            count: self.count.unwrap_or(count),
            config: self.config.clone(),
            preset: self.preset.clone(),
            follow,
        })
    }

    pub fn title(&self) -> String {
        self.input.as_ref().map(Input::title).unwrap_or_default()
    }
}

pub enum Mode {
    List(Arc<Config>),
    Screen(Settings),
    /// Print what is named and finish.
    Print(Settings),
    /// Print what is new until stopped; if nothing is named, the records themselves.
    Follow(Settings),
}

/// Instead of the name of a format: find out by itself.
pub const AUTO: &str = "auto";

/// A typo is seen at once, not after the log is read; whether the log has such a field it will tell itself.
fn check(options: &cli::Options, config: &Config) -> Result<()> {
    if let Some(name) = options.preset.as_ref().filter(|name| *name != AUTO) {
        config.check_preset(name)?;
    }
    options
        .filter
        .iter()
        .flatten()
        .filter(|text| !text.is_empty())
        .try_for_each(|text| parse(text, &mut Store::default(), config).map(drop))
}

/// Whether anything is given on the input. From cron and services an empty device comes instead of input: this is not
/// a given log.
fn is_piped() -> bool {
    #[cfg(unix)]
    let empty = {
        use std::os::{fd::AsFd, unix::fs::FileTypeExt};
        std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| std::fs::File::from(fd).metadata())
            .is_ok_and(|m| m.file_type().is_char_device())
    };
    #[cfg(not(unix))]
    let empty = false;
    !empty && !std::io::stdin().is_terminal()
}

impl Mode {
    pub fn new(cli: Cli) -> Result<Mode> {
        let log = cli.options.file.as_deref().filter(|p| p.as_os_str() != "-");
        let mut places = Places::usual(log);
        if cli.no_config {
            places.files.clear();
        }
        let mut config = Config::load(&places);
        // an error on the command line stops, and a section of a file with an error is skipped, as the whole file is
        let mut options = cli.options;
        // what is given on the input matters more than the file written down
        if options.file.is_none() && is_piped() {
            options.file = Some("-".into());
        }
        let mut problems = Vec::new();
        for (place, written) in std::mem::take(&mut config.options).into_iter().rev() {
            match check(&written, &config) {
                Ok(()) => options = options.or(written),
                Err(e) => problems.push(format!("{place}: {e:#}")),
            }
        }
        config.problems.extend(problems);
        for problem in &config.problems {
            eprintln!("logutil: {problem}");
        }
        if cli.list_presets {
            return Ok(Mode::List(Arc::new(config)));
        }
        check(&options, &config)?;
        // `docker logs web | logutil`: once something is given on the input, no file need be chosen
        let input = match options.file {
            Some(path) if path.as_os_str() == "-" => Some(Input::Stdin),
            Some(path) => Some(Input::Path(path)),
            None => (!std::io::stdin().is_terminal()).then_some(Input::Stdin),
        };
        let count = options.count.map(|count| match count {
            0 => Count::New,
            count => u64::try_from(count).map_or(Count::All, Count::Last),
        });
        let show = options
            .show
            .iter()
            .flatten()
            .flat_map(|names| names.split(','))
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect();
        let settings = Settings {
            input,
            count,
            preset: options.preset.filter(|name| name != AUTO),
            config: Arc::new(config),
            filters: options
                .filter
                .into_iter()
                .flatten()
                .filter(|text| !text.is_empty())
                .collect(),
            show,
            top: options.top.map(|top| top as usize),
            log: options.log_to_file == Some(true),
        };
        let prints = options.follow == Some(true) || !settings.show.is_empty();
        let used = settings.config.used();
        // the screen names the file itself, and another program gets only the table
        if prints && !used.is_empty() && std::io::stderr().is_terminal() {
            eprintln!("logutil: settings from {used}");
        }
        Ok(if options.follow == Some(true) {
            Mode::Follow(settings)
        } else if settings.input.is_some() && !settings.show.is_empty() {
            Mode::Print(settings)
        } else {
            Mode::Screen(settings)
        })
    }
}
