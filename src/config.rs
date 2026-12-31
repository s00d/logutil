//! Everything the program knows about formats, fields, bots and attacks. The built-in lists are in `config/*.toml`,
//! users write their own into one file `.logutil.toml`; they are read the same way and put together here.

use crate::blocks::Tab;
use crate::checks::attacks::{self, Attacks};
use crate::checks::{Checks, bots::Bots};
use crate::cli::Options;
use crate::format::guess::{Anchor, Guess};
use crate::format::meaning::{Dictionary, Role, Unit};
use crate::format::split::{json::Json, lines::Lines, template::Template};
use crate::format::{Format, Layout, Origin, Rule, servers};
use anyhow::{Result, bail, ensure};
use indexmap::IndexMap;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use toml::Spanned;

const BUILT_IN: [(&str, &str); 5] = [
    ("fields.toml", include_str!("../config/fields.toml")),
    ("formats.toml", include_str!("../config/formats.toml")),
    ("bots.toml", include_str!("../config/bots.toml")),
    ("attacks.toml", include_str!("../config/attacks.toml")),
    ("screens.toml", include_str!("../config/screens.toml")),
];

/// The name of the user's file.
pub const FILE: &str = ".logutil.toml";

/// One file: it may have any part of the settings.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct File {
    options: Option<Spanned<Options>>,
    inside: Vec<String>,
    base: IndexMap<String, String>,
    format: Vec<Spanned<Entry>>,
    fields: Section<Role, Names>,
    variables: Words,
    asked: Words,
    bots: Section<String, Vec<Bot>>,
    attacks: Section<String, Vec<String>>,
    logins: Logins,
    tab: Vec<Spanned<Tab>>,
    details: Option<Tab>,
    codes: IndexMap<String, String>,
    stream: Vec<String>,
}

/// Login pages: where sending the form is suspicious by itself, where only a refusal is, and what does not count.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Logins {
    pub form: Vec<String>,
    pub inside: Vec<String>,
    pub except: Vec<String>,
}

#[derive(Deserialize)]
#[serde(default)]
struct Section<K: std::hash::Hash + Eq, V> {
    /// The built-in list is not needed.
    replace: bool,
    #[serde(flatten)]
    parts: IndexMap<K, V>,
}

impl<K: std::hash::Hash + Eq, V> Default for Section<K, V> {
    fn default() -> Self {
        Section {
            replace: false,
            parts: IndexMap::new(),
        }
    }
}

pub type Words = IndexMap<Role, Names>;

/// Names of a field: just a list or lists by importance.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Names {
    List(Vec<String>),
    Ranks(IndexMap<String, Vec<String>>),
}

/// A bot: a name that is also its sign, or a name with other signs.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub enum Bot {
    Name(String),
    Find { name: String, find: Vec<String> },
}

impl Bot {
    pub fn name(&self) -> &str {
        match self {
            Bot::Name(name) | Bot::Find { name, .. } => name,
        }
    }

    pub fn words(&self) -> &[String] {
        match self {
            Bot::Name(name) => std::slice::from_ref(name),
            Bot::Find { find, .. } => find,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Entry {
    name: String,
    program: Vec<String>,
    about: String,
    line: Option<String>,
    before: Option<String>,
    lines: Option<Vec<String>>,
    json: bool,
    /// What is taken from where in JSON.
    fields: IndexMap<String, String>,
    from: Option<PathBuf>,
    logfmt: bool,
    duration: Option<Unit>,
    time: Option<String>,
}

/// Where to read the settings from. In tests these are always their own files, not the ones the developer has.
pub struct Places {
    /// The user's files, the important one last.
    pub files: Vec<PathBuf>,
    /// Settings of the servers.
    pub servers: Vec<PathBuf>,
}

impl Places {
    /// The home file and the project file: the nearest one up from the current folder, and if there is none, up from
    /// the log.
    pub fn usual(log: Option<&Path>) -> Self {
        let home = std::env::home_dir();
        let here = std::env::current_dir().ok();
        // a project is never above the home folder, and the file of the home folder is read anyway
        let up = |from: &Path| {
            from.ancestors()
                .take_while(|dir| Some(*dir) != home.as_deref())
                .map(|dir| dir.join(FILE))
                .find(|file| file.is_file())
        };
        let project = here.as_deref().and_then(up).or_else(|| {
            let log = log?;
            let dir = if log.is_dir() { log } else { log.parent()? };
            // `a.log` without a folder is in the current one, which has been looked through already
            up(&dir.canonicalize().ok()?)
        });
        let project = project.or_else(|| here.map(|here| here.join(FILE)));
        let mut files: Vec<PathBuf> = home.map(|home| home.join(FILE)).into_iter().collect();
        files.extend(project);
        files.dedup();
        Places {
            files,
            servers: servers::usual(),
        }
    }
}

pub struct Config {
    /// Important ones first: the user's own, from server settings, built-in.
    pub formats: Vec<Arc<Format>>,
    pub dictionary: Arc<Dictionary>,
    pub inside: Arc<Vec<Template>>,
    pub checks: Arc<Checks>,
    /// Words people ask about fields with: `ip` is `client`.
    asked: Dictionary,
    /// Tabs in order and the details window.
    pub tabs: Vec<Arc<Tab>>,
    pub details: Arc<Tab>,
    /// What response codes mean.
    codes: IndexMap<String, String>,
    /// Which other fields `-f` shows in each line.
    pub stream: Vec<String>,
    /// Launch options from the user's files and where they are written, important ones last.
    pub options: Vec<(String, Options)>,
    /// What is wrong in the user's files: file, line and reason.
    pub problems: Vec<String>,
    /// The user's files that were read and all places where they were looked for.
    pub read: Vec<PathBuf>,
    pub searched: Vec<PathBuf>,
}

/// A format as it is written and where it is from.
struct Written {
    entry: Entry,
    origin: Origin,
    /// `file:line`
    place: String,
}

/// What the settings are put together from while the files are read one after another.
#[derive(Default)]
struct Parts {
    base: IndexMap<String, String>,
    inside: Vec<String>,
    formats: Vec<Written>,
    fields: Dictionary,
    variables: Dictionary,
    asked: Dictionary,
    /// The kind and the bot itself; the upper ones matter more.
    bots: Vec<(String, Bot)>,
    attacks: IndexMap<String, Vec<String>>,
    logins: Logins,
    tabs: Vec<Arc<Tab>>,
    details: Option<Arc<Tab>>,
    codes: IndexMap<String, String>,
    stream: Vec<String>,
    options: Vec<(String, Options)>,
}

impl Parts {
    /// Adds a file: its entries matter more than the previous ones.
    fn add(&mut self, text: &str, place: &str, origin: Origin) -> Result<(), String> {
        let line = |at: usize| {
            format!(
                "{place}:{}",
                text[..at.min(text.len())].matches('\n').count() + 1
            )
        };
        let file: File = toml::from_str(text).map_err(|e| {
            format!(
                "{}: {}",
                e.span().map_or(place.into(), |s| line(s.start)),
                e.message()
            )
        })?;
        let mut formats: Vec<_> = file
            .format
            .into_iter()
            .map(|e| Written {
                origin: origin.clone(),
                place: line(e.span().start),
                entry: e.into_inner(),
            })
            .collect();
        formats.append(&mut self.formats);
        self.formats = formats;
        self.base.extend(file.base);
        self.inside.extend(file.inside);
        if file.fields.replace {
            self.fields = Dictionary::default();
        }
        let named = |e: anyhow::Error| format!("{place}: {e:#}");
        self.fields.extend(&file.fields.parts).map_err(named)?;
        self.variables.extend(&file.variables).map_err(named)?;
        self.asked.extend(&file.asked).map_err(named)?;
        if file.bots.replace {
            self.bots.clear();
        }
        let mut bots: Vec<(String, Bot)> = Vec::new();
        for (kind, new) in file.bots.parts {
            let kind = self
                .bots
                .iter()
                .map(|(known, _)| known)
                .find(|known| known.eq_ignore_ascii_case(&kind))
                .cloned()
                .unwrap_or(kind);
            bots.extend(new.into_iter().map(|bot| (kind.clone(), bot)));
        }
        self.bots.retain(|(_, old)| {
            !bots
                .iter()
                .any(|(_, new)| new.name().eq_ignore_ascii_case(old.name()))
        });
        bots.append(&mut self.bots);
        self.bots = bots;
        if file.attacks.replace {
            self.attacks.clear();
        }
        for (name, words) in file.attacks.parts {
            self.attacks.entry(name).or_default().extend(words);
        }
        self.logins.form.extend(file.logins.form);
        self.logins.inside.extend(file.logins.inside);
        self.logins.except.extend(file.logins.except);
        self.codes.extend(file.codes);
        self.stream.extend(file.stream);
        if let Some(options) = file.options {
            let place = line(options.span().start);
            let mut options = options.into_inner();
            // the path of the log is counted from the file it is written in, wherever the program is started
            if let (Some(log), Origin::User(path)) = (&mut options.file, &origin)
                && log.as_os_str() != "-"
                && let Some(dir) = path.parent()
            {
                *log = dir.join(&*log);
            }
            self.options.push((place, options));
        }
        for tab in file.tab {
            let place = line(tab.span().start);
            let tab = tab.into_inner();
            tab.check().map_err(|e| format!("{place}: {e:#}"))?;
            match self.tabs.iter_mut().find(|known| known.is_named(&tab.name)) {
                Some(known) => *known = Arc::new(tab),
                None => self.tabs.push(Arc::new(tab)),
            }
        }
        if let Some(details) = file.details {
            details.check().map_err(|e| format!("{place}: {e:#}"))?;
            self.details = Some(Arc::new(details));
        }
        if self.attacks.len() > attacks::MOST {
            self.attacks.truncate(attacks::MOST);
            return Err(format!(
                "{place}: there may be at most {} kinds of attacks",
                attacks::MOST
            ));
        }
        Ok(())
    }

    /// `{combined} $request_time` -> the full text.
    fn expand(&self, line: &str) -> String {
        let mut line = line.to_string();
        // a base may refer to a base, but not endlessly
        for _ in 0..8 {
            for (name, text) in &self.base {
                line = line.replace(&format!("{{{name}}}"), text);
            }
        }
        line
    }

    fn build(
        &self,
        entry: &Entry,
        origin: &Origin,
        dictionary: &Arc<Dictionary>,
        shape: impl Fn() -> Guess,
    ) -> Result<Vec<Format>> {
        let given = *origin != Origin::BuiltIn;
        let template = |line: &str| Template::new(line, &self.variables, given);
        let one = |line: &str| {
            servers::given(&self.expand(line))
                .into_iter()
                .next()
                .map_or(Ok(None), |(_, text)| template(&text).map(Some))
        };
        let wanted = [
            entry.line.is_some(),
            entry.lines.is_some(),
            entry.json,
            entry.from.is_some(),
            entry.logfmt,
        ];
        ensure!(
            wanted.into_iter().filter(|w| *w).count() == 1,
            "a format needs exactly one of: line, lines, json, from, logfmt"
        );
        ensure!(
            entry.json || entry.fields.is_empty(),
            "`fields` is for `json = true`; in a line the names stand in the line itself"
        );
        let format = |name: &str, rule| Format {
            name: name.into(),
            programs: entry.program.clone(),
            about: entry.about.clone(),
            origin: origin.clone(),
            time: entry.time.as_deref().map(Into::into),
            rule,
        };
        let named = |found: Vec<(String, String)>| {
            let only = found.len() == 1;
            let mut formats = Vec::new();
            for (name, text) in found {
                let name = if only && !entry.name.is_empty() {
                    &entry.name
                } else {
                    &name
                };
                ensure!(!name.is_empty(), "the format has no name");
                let line = template(&text)?;
                // in the user's format the message is what the user calls the message
                let rule =
                    if !given && line.has_role(Role::Message) && !line.has_role(Role::Request) {
                        Rule::Message(Box::new((line, shape())))
                    } else {
                        Rule::Line(line)
                    };
                formats.push(format(name, rule));
            }
            Ok(formats)
        };
        if let Some(line) = &entry.line {
            return named(servers::given(&self.expand(line)));
        }
        if let Some(path) = &entry.from {
            let found: Vec<_> = servers::read(path)
                .into_iter()
                .map(|f| (f.name, f.format))
                .collect();
            ensure!(
                !found.is_empty(),
                "no log_format or LogFormat in {}",
                path.display()
            );
            return named(found);
        }
        ensure!(!entry.name.is_empty(), "the format has no name");
        let rule = if let Some(lines) = &entry.lines {
            let before = entry.before.as_deref().map_or(Ok(None), one)?;
            Rule::Lines(Box::new(Lines::new(
                before,
                lines
                    .iter()
                    .filter_map(|l| one(l).transpose())
                    .collect::<Result<_>>()?,
            )?))
        } else if entry.json && entry.fields.is_empty() {
            Rule::Json(Json::any(entry.duration, dictionary.clone()))
        } else if entry.json {
            Rule::Json(Json::new(
                &entry.fields,
                &self.variables,
                entry.duration,
                dictionary,
            )?)
        } else {
            Rule::Pairs(dictionary.clone())
        };
        Ok(vec![format(&entry.name, rule)])
    }
}

impl Config {
    /// The user's files that were read, for showing: `~/.logutil.toml, ~/shop/.logutil.toml`.
    pub fn used(&self) -> String {
        let home = std::env::home_dir();
        let short = |path: &PathBuf| match home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
            Some(rest) => Path::new("~").join(rest).display().to_string(),
            None => path.display().to_string(),
        };
        self.read.iter().map(short).collect::<Vec<_>>().join(", ")
    }

    /// Only the built-in part.
    pub fn built_in() -> Self {
        Config::load(&Places {
            files: Vec::new(),
            servers: Vec::new(),
        })
    }

    pub fn load(places: &Places) -> Self {
        let mut parts = Parts::default();
        for (name, text) in BUILT_IN {
            parts
                .add(text, name, Origin::BuiltIn)
                .unwrap_or_else(|e| panic!("config/{e}"));
        }
        let (mut problems, mut read) = (Vec::new(), Vec::new());
        // formats of the servers matter more than the built-in ones but less than the user's own
        let servers = servers::found(&places.servers)
            .into_iter()
            .map(|f| Written {
                place: f.path.display().to_string(),
                entry: Entry {
                    name: f.name,
                    line: Some(f.format),
                    ..Entry::default()
                },
                origin: Origin::Server(f.path),
            });
        parts.formats.splice(0..0, servers.collect::<Vec<_>>());
        for path in &places.files {
            // there is no file: this is quite usual
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            read.push(path.clone());
            problems.extend(
                parts
                    .add(
                        &String::from_utf8_lossy(&bytes),
                        &path.display().to_string(),
                        Origin::User(path.clone()),
                    )
                    .err(),
            );
        }
        let dictionary = Arc::new(std::mem::take(&mut parts.fields));
        let inside = Arc::new(
            parts
                .inside
                .iter()
                .filter_map(|line| Template::new(line, &parts.variables, false).ok())
                .collect::<Vec<_>>(),
        );
        let shape = || Guess::new(Anchor::Time, None, dictionary.clone(), inside.clone());
        let mut formats: Vec<Arc<Format>> = Vec::new();
        for Written {
            entry,
            origin,
            place,
        } in &parts.formats
        {
            // the user's name replaces all less important formats with the same name
            let replaced = |f: &Arc<Format>| {
                matches!(f.origin, Origin::User(_))
                    && f.origin != *origin
                    && f.name.eq_ignore_ascii_case(&entry.name)
            };
            if formats.iter().any(replaced) {
                continue;
            }
            match parts.build(entry, origin, &dictionary, shape) {
                Ok(new) => formats.extend(new.into_iter().map(Arc::new)),
                // server settings may have things that cannot be parsed: this is not the user's mistake
                Err(_) if matches!(origin, Origin::Server(_)) => {}
                Err(e) => problems.push(format!("{place}: {e:#}")),
            }
        }
        // everything the formats above do not read is read by its look; the name is for `--preset`
        formats.push(Arc::new(Format {
            name: "text".into(),
            programs: Vec::new(),
            about: "any other log: time, level, source and message are found by their looks".into(),
            origin: Origin::BuiltIn,
            time: None,
            rule: Rule::Text(shape()),
        }));
        let checks = Arc::new(Checks {
            bots: Bots::new(&parts.bots),
            attacks: Attacks::new(&parts.attacks, parts.logins),
        });
        let details = parts
            .details
            .expect("the built-in file has the details window");
        Config {
            formats,
            dictionary,
            inside,
            checks,
            asked: parts.asked,
            tabs: parts.tabs,
            details,
            codes: parts.codes,
            stream: parts.stream,
            options: parts.options,
            problems,
            read,
            searched: places.files.clone(),
        }
    }

    /// Parsing by the look: for lines that have no format of their own.
    pub fn guess(&self, anchor: Anchor, layout: Option<Layout>) -> Guess {
        Guess::new(anchor, layout, self.dictionary.clone(), self.inside.clone())
    }

    /// Whether there is such a format. The error names similar ones and the places where the user's own were looked
    /// for.
    pub fn check_preset(&self, name: &str) -> Result<()> {
        if self.formats.iter().any(|f| f.is_named(name)) {
            return Ok(());
        }
        let mut names: Vec<&str> = Vec::new();
        for format in &self.formats {
            for name in format
                .programs
                .iter()
                .chain([&format.name])
                .map(String::as_str)
            {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    names.push(name);
                }
            }
        }
        let close = close(name, names.into_iter());
        let close = if close.is_empty() {
            "see --list-presets".to_string()
        } else {
            format!("maybe {}", close.join(", "))
        };
        let places: Vec<_> = self
            .searched
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        bail!(
            "Unknown format «{name}»: {close}. Your own formats are looked for in {}",
            places.join(" and ")
        );
    }

    pub fn reason(&self, status: u16) -> &str {
        let usual = if status < 500 {
            "Client error"
        } else {
            "Server error"
        };
        self.codes
            .get(status.to_string().as_str())
            .map_or(if status < 400 { "" } else { usual }, String::as_str)
    }

    /// The name of a field as the program calls it.
    pub fn field<'n>(&self, name: &'n str) -> &'n str {
        self.asked
            .find(name.as_bytes())
            .map_or(name, |alias| alias.role.name())
    }

    /// For `--list-presets`.
    pub fn list(&self) -> String {
        let mut out =
            String::from("Formats are detected automatically; --preset=NAME forces one.\n\n");
        for format in &self.formats {
            let from = match &format.origin {
                Origin::BuiltIn => String::new(),
                Origin::User(path) | Origin::Server(path) => format!("  [{}]", path.display()),
            };
            let programs: Vec<_> = format
                .programs
                .iter()
                .filter(|p| **p != format.name)
                .cloned()
                .collect();
            let programs = if programs.is_empty() {
                String::new()
            } else {
                format!(" ({})", programs.join(", "))
            };
            out.push_str(&format!(
                "  {:<30} {}{from}\n",
                format!("{}{programs}", format.name),
                format.about
            ));
        }
        out.push_str("\nDocker, Kubernetes, compose and syslog envelopes, CSV, TSV and W3C headers are recognised with any format.\n\nYour own formats, bots, attack signs and tabs:\n");
        for path in &self.searched {
            out.push_str(&format!(
                "  {}{}\n",
                path.display(),
                if self.read.contains(path) {
                    ""
                } else {
                    "  (no such file)"
                }
            ));
        }
        out
    }
}

/// Similar words: what a person may have mistyped.
pub fn close<'a>(word: &str, known: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let word = word.to_lowercase();
    let mut found: Vec<(usize, &str)> = known
        .map(|k| (distance(&word, &k.to_lowercase()), k))
        .filter(|(d, k)| *d <= 1 + word.len() / 4 || k.to_lowercase().contains(&word))
        .collect();
    found.sort();
    found.into_iter().take(4).map(|(_, k)| k).collect()
}

/// How many letters must be inserted, removed or replaced.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (corner + (x != *y) as usize)
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}
