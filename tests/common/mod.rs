#![allow(dead_code)]

pub mod screen;

use logutil::config::{Config, FILE, Places};
use logutil::data::load::{self, Count, Event, Options};
use logutil::data::open::Input;
use logutil::data::store::Store;
use logutil::format::time::Zone;
use logutil::format::{Parsed, Reader, Scratch};
use logutil::mode::Settings;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

pub fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

pub fn log(name: &str) -> PathBuf {
    corpus().join("logs").join(name)
}

pub fn utc() -> Zone {
    Zone::new(jiff::tz::TimeZone::UTC)
}

/// Built-in settings: tests do not see the developer's files.
pub fn built_in() -> Arc<Config> {
    static CONFIG: LazyLock<Arc<Config>> = LazyLock::new(|| Arc::new(Config::built_in()));
    CONFIG.clone()
}

/// Settings with this file of the user.
pub fn own(dir: &tempfile::TempDir, text: &str) -> Arc<Config> {
    let path = file(dir, FILE, text);
    let config = Config::load(&Places {
        files: vec![path],
        servers: Vec::new(),
    });
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    Arc::new(config)
}

/// The whole file, without hints.
pub fn settings(path: &Path) -> Settings {
    Settings {
        input: Some(Input::Path(path.to_path_buf())),
        count: Some(Count::All),
        preset: None,
        config: built_in(),
        filters: Vec::new(),
        show: Vec::new(),
        top: None,
        log: false,
    }
}

pub fn options(path: &Path) -> Options {
    settings(path).options(Count::All, false).unwrap()
}

/// As in the console mode.
pub fn load(options: Options) -> Result<(Store, Arc<Reader>), String> {
    let mut loading = load::start(options, utc()).map_err(|e| format!("{e:#}"))?;
    let mut store = Store::default();
    loop {
        match store.accept(
            loading
                .next(Duration::from_secs(30))
                .ok_or("the loader is silent")?,
        ) {
            Some(Event::Failed(text)) => return Err(text),
            Some(Event::Ended) => {
                let reader = store.reader().ok_or("no format")?.clone();
                return Ok((store, reader));
            }
            _ => {}
        }
    }
}

pub fn read(path: &Path) -> (Store, Arc<Reader>) {
    load(options(path)).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub struct Entry {
    pub file: String,
    columns: std::collections::HashMap<String, String>,
}

impl Entry {
    pub fn get(&self, column: &str) -> &str {
        self.columns
            .get(column)
            .unwrap_or_else(|| panic!("no column {column}"))
    }

    pub fn number(&self, column: &str) -> u64 {
        self.get(column).parse().unwrap_or(0)
    }

    pub fn is_access(&self) -> bool {
        self.get("kind") == "access"
    }
}

pub fn manifest() -> Vec<Entry> {
    let text = std::fs::read_to_string(corpus().join("manifest.tsv")).unwrap();
    let mut lines = text.lines().filter(|l| !l.starts_with("# "));
    let names: Vec<_> = lines
        .next()
        .unwrap()
        .split('\t')
        .map(|n| n.trim_start_matches('#').to_string())
        .collect();
    lines
        .map(|line| {
            let columns: std::collections::HashMap<_, _> = names
                .iter()
                .cloned()
                .zip(line.split('\t').map(str::to_string))
                .collect();
            Entry {
                file: columns["file"].clone(),
                columns,
            }
        })
        .collect()
}

/// The plan of requests the logs were made by: client, method, address, agent, source.
pub fn plan() -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(corpus().join("generate/plan.tsv")).unwrap();
    text.lines()
        .filter(|l| l.starts_with("10."))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// A folder of its own for each test, disappears together with the value.
pub fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// All fields of a record as the details, groups and the filter get them.
pub fn fields(store: &Store, index: u32) -> Vec<(String, String)> {
    let row = store.data.row(index);
    let raw = store.data.text(&row, usize::MAX).unwrap();
    let source = store.data.locate(row.offset).unwrap().0;
    let reader = source.reader.clone().unwrap();
    let mut clock = source.clock(utc());
    let line = reader.logical(&raw);
    let mut scratch = Scratch::default();
    let mut out = Vec::new();
    if let Parsed::Record(record) = reader.read(&line, &mut scratch, &mut clock) {
        reader.fields(&record, None, &mut clock, &mut |name, value| {
            out.push((
                name.to_string(),
                String::from_utf8_lossy(value).into_owned(),
            ))
        });
    }
    out
}

pub fn value<'a>(fields: &'a [(String, String)], name: &str) -> &'a str {
    fields
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v)
}

/// A file in a folder of its own.
pub fn file(dir: &tempfile::TempDir, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    path
}

pub fn counts(values: impl Iterator<Item = String>) -> Vec<(String, u64)> {
    let mut map = std::collections::HashMap::new();
    values.for_each(|v| *map.entry(v).or_insert(0) += 1);
    let mut all: Vec<_> = map.into_iter().collect();
    all.sort_by(|a: &(String, u64), b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all
}

/// Puts values in place of nginx variables, as nginx itself does. A small implementation of its own: the program has
/// nothing to do with it.
pub fn render(format: &str, json: bool, get: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = format;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let value = get(&rest[..len]);
        rest = &rest[len..];
        if json {
            let text = serde_json::to_string(&value).unwrap();
            out.push_str(&text[1..text.len() - 1]);
        } else if value.is_empty() {
            out.push('-');
        } else {
            for b in value.bytes() {
                match b {
                    b'"' | b'\\' | 0..=31 | 127..=255 => out.push_str(&format!("\\x{b:02X}")),
                    b => out.push(b as char),
                }
            }
        }
    }
    out + rest
}
