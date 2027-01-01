//! Launch options: only their description, one for the command line and for the file. `mode` decides what to do with
//! them.

use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser};
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "logutil",
    version,
    about = "Fast terminal analyser for web server and application logs",
    after_help = "\
Examples:
  logutil access.log                          follow new lines on the screen
  logutil access.log --count -1               read the whole file, then follow it
  docker logs -f web 2>&1 | logutil           read a stream
  logutil access.log --show ip,url --top 20   print tables and exit
  logutil access.log --show bots              print a whole tab
  logutil access.log -f                       new lines right in the console
  logutil access.log -f --filter 'status >= 500'

Your own formats, bots, attack signs and tabs, and these options too, may be written
in .logutil.toml in the home folder and in the project: [options] count = -1; see README"
)]
pub struct Cli {
    #[command(flatten)]
    pub options: Options,

    /// List known formats and where your own ones are looked for
    #[arg(long)]
    pub list_presets: bool,

    /// Read no .logutil.toml at all
    #[arg(long)]
    pub no_config: bool,
}

const COUNT: i64 = -1;
const TOP: i64 = 1;

/// Everything that can be both passed and written in `[options]` of `.logutil.toml`. `None`: not said.
#[derive(Args, Deserialize, Debug, Default, Clone)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Options {
    /// Log file, or - for standard input. Without it, or with a folder, a file picker opens
    pub file: Option<PathBuf>,

    /// How many last lines to read: 0 only new ones, -1 the whole file
    ///
    /// By default the screen shows only new lines, printing reads the whole file,
    /// and --follow starts with the last 10 records.
    #[arg(verbatim_doc_comment, short, long, value_name = "N", help_heading = "Reading", allow_negative_numbers = true, value_parser = clap::value_parser!(i64).range(COUNT..))]
    #[serde(deserialize_with = "from::<COUNT, _, _>")]
    pub count: Option<i64>,

    /// Read the log as this format, see --list-presets; auto detects it
    #[arg(long, value_name = "NAME", help_heading = "Reading")]
    pub preset: Option<String>,

    /// Only matching records: 'status >= 500', 'apikey = KEY', error
    ///
    /// The same language as the F key: =, !=, >, >=, <, <=, contains with any field, or one of
    /// the words error, bot, attack, unrecognised. 'url contains /api' finds a part of a value.
    /// Repeat the option to join conditions with AND.
    #[arg(
        verbatim_doc_comment,
        long,
        value_name = "EXPR",
        help_heading = "Reading"
    )]
    #[serde(deserialize_with = "texts")]
    pub filter: Option<Vec<String>>,

    /// Print and exit: a tab (bots, errors), any field (ip, apikey), or all
    ///
    /// Tabs: overview, requests, clients, timeline, heatmap, security, performance, errors, bots,
    /// queries, logins, dns, mail, firewall, fields and your own ones, if the log has data.
    /// A field may be a part of the address or the body: arg.page, body.id.
    /// Several names are written with commas: --show ip,url,bots
    #[arg(
        verbatim_doc_comment,
        long,
        value_name = "NAME",
        help_heading = "Printing"
    )]
    #[serde(deserialize_with = "texts")]
    pub show: Option<Vec<String>>,

    /// Print new records as they come; with --show, redraw the tables every second
    #[arg(short, long, value_name = "BOOL", help_heading = "Printing", num_args = 0..=1, require_equals = true, default_missing_value = "true", hide_possible_values = true)]
    pub follow: Option<bool>,

    /// Number of rows in the tables, 10 when printing
    #[arg(short, long, value_name = "N", help_heading = "Printing", value_parser = clap::value_parser!(u32).range(TOP..))]
    #[serde(deserialize_with = "from::<TOP, _, _>")]
    pub top: Option<u32>,

    /// Write a diagnostic log to app.log
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true", hide_possible_values = true)]
    pub log_to_file: Option<bool>,
}

impl Options {
    /// What is not said here is taken from `other`. Lists are not added together.
    pub fn or(self, other: Options) -> Options {
        Options {
            file: self.file.or(other.file),
            count: self.count.or(other.count),
            preset: self.preset.or(other.preset),
            filter: self.filter.or(other.filter),
            show: self.show.or(other.show),
            follow: self.follow.or(other.follow),
            top: self.top.or(other.top),
            log_to_file: self.log_to_file.or(other.log_to_file),
        }
    }
}

/// A number with the same lower bound as on the command line.
fn from<'de, const LEAST: i64, T: TryFrom<i64>, D: Deserializer<'de>>(
    source: D,
) -> Result<Option<T>, D::Error> {
    let number = i64::deserialize(source)?;
    let value = T::try_from(number).ok().filter(|_| number >= LEAST);
    value
        .map(Some)
        .ok_or_else(|| D::Error::custom(format!("{number} does not fit, the least is {LEAST}")))
}

/// One text or a list.
fn texts<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged, expecting = "expected a text or a list of texts")]
    enum Texts {
        One(String),
        Many(Vec<String>),
    }
    Ok(Some(match Texts::deserialize(source)? {
        Texts::One(text) => vec![text],
        Texts::Many(texts) => texts,
    }))
}

const FORMAT: &str = "put the format into .logutil.toml in the current or the home folder, it is found by itself:\n\n[[format]]\nname = \"my\"\nline = '$ip [$time] \"$request\" $status $size'\n\nAn nginx log_format or an Apache LogFormat fits as it is; see README";

/// Options that no longer exist and what replaces them.
const REMOVED: [(&str, &str); 9] = [
    ("--show-ips", "write --show ip"),
    ("--show-urls", "write --show url"),
    ("--top-by", "write --show FIELD"),
    ("--format", FORMAT),
    ("--regex", FORMAT),
    ("-r", FORMAT),
    (
        "--date-format",
        "write time = \"%d.%m.%Y %H:%M:%S\" next to line in your [[format]] in .logutil.toml",
    ),
    (
        "-d",
        "write time = \"%d.%m.%Y %H:%M:%S\" next to line in your [[format]] in .logutil.toml",
    ),
    (
        "--enable-",
        "every tab the log has data for is there, just leave the option out",
    ),
];

impl Cli {
    /// Reads the options. An error, help and version are printed right here, and the program ends.
    pub fn read() -> Cli {
        let given: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .take_while(|arg| arg != "--")
            .collect();
        if let Some(text) = given
            .iter()
            .enumerate()
            .find_map(|(at, arg)| removed(arg, given.get(at + 1)))
        {
            Cli::command()
                .error(ErrorKind::UnknownArgument, text)
                .exit();
        }
        Cli::parse()
    }
}

fn removed(arg: &str, next: Option<&String>) -> Option<String> {
    let (name, value) = arg
        .split_once('=')
        .map_or((arg, next), |(name, _)| (name, None));
    let (option, hint) = REMOVED
        .iter()
        .find(|(option, _)| name == *option || option.ends_with('-') && name.starts_with(option))?;
    let value = arg
        .split_once('=')
        .map(|(_, value)| value)
        .or(value.map(String::as_str))
        .filter(|v| *option == "--top-by" && !v.starts_with('-'));
    let hint = value.map_or(hint.to_string(), |value| hint.replace("FIELD", value));
    Some(format!("{name} was removed: {hint}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_fits_and_old_options_name_the_new_ones() {
        for help in [
            Cli::command().render_help(),
            Cli::command().render_long_help(),
        ] {
            let help = help.to_string();
            assert!(
                help.lines().all(|line| line.chars().count() <= 100),
                "{help}"
            );
        }
        assert_eq!(
            removed("--top-by", Some(&"apikey".into())).as_deref(),
            Some("--top-by was removed: write --show apikey")
        );
        assert_eq!(
            removed("--top-by=arg.x", None).as_deref(),
            Some("--top-by was removed: write --show arg.x")
        );
        assert!(
            [
                "--show-ips",
                "--show-urls",
                "--format=x",
                "--enable-security",
                "-r"
            ]
            .iter()
            .all(|arg| removed(arg, None).is_some())
        );
        assert!(
            ["--show", "--follow", "-f", "access.log"]
                .iter()
                .all(|arg| removed(arg, None).is_none())
        );
    }
}
