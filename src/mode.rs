//! Параметры и настройки -> что делать. Все значения по умолчанию выбираются здесь.

use crate::cli::{self, Cli};
use crate::config::{Config, Places};
use crate::data::condition::parse;
use crate::data::load::{Count, Options};
use crate::data::open::Input;
use crate::data::store::Store;
use anyhow::{Context, Result};
use std::io::IsTerminal;
use std::sync::Arc;

/// Что и как читать и показывать.
#[derive(Clone)]
pub struct Settings {
    /// `None`: файл выбирают на экране.
    pub input: Option<Input>,
    /// `None`: сколько прочитать, зависит от того, что с этим делать.
    pub count: Option<Count>,
    pub preset: Option<String>,
    pub config: Arc<Config>,
    /// Условия фильтра, как их написали.
    pub filters: Vec<String>,
    /// Какие вкладки и поля напечатать.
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
    /// Напечатать названное и закончить.
    Print(Settings),
    /// Печатать новое, пока не остановят; если ничего не названо, то сами записи.
    Follow(Settings),
}

/// Вместо имени формата: определить самому.
pub const AUTO: &str = "auto";

/// Опечатка видна сразу, а не после чтения журнала; есть ли в нём такое поле, скажет он сам.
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

/// Подано ли что-то на вход. Из cron и служб вместо входа приходит пустое устройство: это не поданный журнал.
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
        let mut config = Config::load(&Places::usual());
        // ошибка в командной строке останавливает, а раздел файла с ошибкой пропускается, как и весь файл
        let mut options = cli.options;
        // поданное на вход важнее записанного файла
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
        // `docker logs web | logutil`: раз что-то подано на вход, выбирать файл не нужно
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
        Ok(if options.follow == Some(true) {
            Mode::Follow(settings)
        } else if settings.input.is_some() && !settings.show.is_empty() {
            Mode::Print(settings)
        } else {
            Mode::Screen(settings)
        })
    }
}
