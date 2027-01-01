//! Printing to the console: `--show` and `--follow`. The tabs are the same as on the screen and are counted by the
//! same code; here they are text.

use crate::blocks::answers::Answers;
use crate::blocks::facts;
use crate::blocks::page::Page;
use crate::blocks::series::day_name;
use crate::blocks::table::{By, Cell, Cells, Field, Tone, columns, row_cell, what, with_record};
use crate::blocks::{Block, Show, Tab};
use crate::config::{Config, close};
use crate::data::condition::{Condition, first, known, parse};
use crate::data::keys::Keys;
use crate::data::load::{self, Count, Event, Loading};
use crate::data::row::{Column, Kind, Row};
use crate::data::stats::SLOW_US;
use crate::data::view::{Query, View, Want};
use crate::format::Scratch;
use crate::format::meaning::NO_DURATION;
use crate::format::time::Zone;
use crate::mode::Settings;
use crate::text::{clean, cut_end, date_time, duration, number, percent, size, width};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::io::{IsTerminal, Write, stderr, stdout};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lines in a table unless said otherwise.
const TOP: usize = 10;
/// This many bars of time are still easy to read as lines.
const STEPS: usize = 24;
/// A longer record is not read.
const LONGEST: usize = 16 << 20;
const SECOND: Duration = Duration::from_secs(1);

/// What to print.
enum Part {
    Page(Box<Page>),
    /// Any field.
    Field(String),
    /// Addresses and clients: they have a short table of their own.
    Short(Column),
}

struct Console {
    answers: Answers,
    loading: Loading,
    filter: Vec<Condition>,
    warning: Option<String>,
    ended: bool,
    /// How much is read out of how much: for the progress of loading.
    read: u64,
    total: u64,
}

pub fn print(settings: &Settings) -> Result<()> {
    let mut console = Console::load(settings, Count::All, false)?;
    let stats = &console.answers.store.stats;
    if stats.unparsed > 0 {
        eprintln!(
            "logutil: {} of {} lines were not recognised",
            stats.unparsed,
            stats.unparsed + stats.records()
        );
    }
    let mut parts = console.parts(settings)?;
    if parts
        .iter()
        .any(|part| matches!(part, Part::Page(page) if !page.tab.name.is_empty()))
    {
        writeln!(stdout(), "{}", console.head(settings))?;
    }
    let text = console.text(&mut parts, stdout().is_terminal(), None);
    stdout().write_all(text.as_bytes())?;
    stdout().flush()?;
    match console.warning {
        Some(text) => bail!(text),
        None => Ok(()),
    }
}

pub fn follow(settings: &Settings) -> Result<()> {
    let terminal = stdout().is_terminal();
    if settings.show.is_empty() {
        let console = Console::load(settings, Count::Last(TOP as u64), true)?;
        return console.stream(terminal);
    }
    if !terminal {
        bail!(
            "--follow with --show redraws the tables in place and needs a terminal. Without --follow they are printed once; without --show new lines go to the pipe"
        );
    }
    let mut console = Console::load(settings, Count::All, true)?;
    let mut parts = console.parts(settings)?;
    console.live(settings, &mut parts)
}

impl Console {
    /// Reads what is already in the log.
    fn load(settings: &Settings, count: Count, follow: bool) -> Result<Console> {
        let zone = Zone::system();
        let loading = load::start(settings.options(count, follow)?, zone.clone())?;
        let answers = Answers::new(
            settings.config.clone(),
            zone,
            Some(settings.top.unwrap_or(TOP)),
        );
        let mut console = Console {
            answers,
            loading,
            filter: Vec::new(),
            warning: None,
            ended: false,
            read: 0,
            total: 0,
        };
        let started = Instant::now();
        let mut shown = None;
        while !console.pull(SECOND / 4)? {
            // a short loading needs no extra words
            if stderr().is_terminal()
                && started.elapsed() > SECOND / 2
                && shown.is_none_or(|at: Instant| at.elapsed() > SECOND / 4)
            {
                let share = (console.read * 100).checked_div(console.total).map_or_else(
                    || size(console.read),
                    |share| format!("{}%", share.min(100)),
                );
                eprint!("\rReading {share}\x1b[K");
                shown = Some(Instant::now());
            }
        }
        if shown.is_some() {
            eprint!("\r\x1b[K");
        }
        console.answers.learn(true);
        for text in &settings.filters {
            let condition = parse(text, &mut console.answers.store, &settings.config)?;
            console.filter.push(condition);
        }
        Ok(console)
    }

    /// Takes one event. Returns whether the existing data has been read.
    fn pull(&mut self, wait: Duration) -> Result<bool> {
        let Some(event) = self.loading.next(wait) else {
            return Ok(false);
        };
        if let Event::Source {
            base: 1..,
            truncated,
            ..
        } = &event
        {
            eprintln!(
                "logutil: the file was {}, reading the new one",
                if *truncated { "truncated" } else { "replaced" }
            );
        }
        if let Event::Batch(batch) = &event {
            self.read += batch.bytes;
        }
        match self.answers.accept(event) {
            Some(Event::Failed(text)) => bail!(text),
            Some(Event::Warning(text)) => self.warning = Some(text),
            Some(Event::Total(total)) => self.total = total,
            Some(Event::Loaded) => return Ok(true),
            Some(Event::Ended) => self.ended = true,
            _ => {}
        }
        Ok(self.ended)
    }

    /// A name from `--show` as the log calls it: `ips` is `ip` if it has no field `ips`.
    fn singular(&self, name: &str, config: &Config) -> String {
        let name = name.to_ascii_lowercase();
        let is_real = |name: &String| {
            let field = config.field(name).to_ascii_lowercase();
            // any name fits an empty log, so only the built-in ones are trusted there
            !matches!(By::new(&field, &self.answers), By::Field(_))
                || !self.answers.store.data.is_empty() && known(&field, &self.answers.store).is_ok()
        };
        let shorter = [("ies", "y"), ("es", ""), ("s", "")]
            .iter()
            .filter_map(|(end, one)| Some(format!("{}{one}", name.strip_suffix(end)?)));
        std::iter::once(name.clone())
            .chain(shorter)
            .find(is_real)
            .unwrap_or(name)
    }

    fn parts(&self, settings: &Settings) -> Result<Vec<Part>> {
        let config = &settings.config;
        let page = |tab: Arc<Tab>| Part::Page(Box::new(Page::new(tab, Vec::new(), STEPS)));
        let mut parts = Vec::new();
        for name in &settings.show {
            if name.eq_ignore_ascii_case("all") {
                let pages = config
                    .tabs
                    .iter()
                    .map(|tab| Page::new(tab.clone(), Vec::new(), STEPS));
                let suits = pages.filter(|page| page.suits(&self.answers));
                parts.extend(suits.map(|page| Part::Page(Box::new(page))));
                continue;
            }
            // `queries` is a tab for a database and the field `query` for a web server
            if let Some(tab) = config.tabs.iter().find(|tab| {
                tab.is_named(name)
                    && Page::new((*tab).clone(), Vec::new(), STEPS).suits(&self.answers)
            }) {
                parts.push(page(tab.clone()));
                continue;
            }
            let one = self.singular(name, config);
            if one == "ip" {
                parts.push(Part::Short(Column::Client));
            } else if one == "url" {
                parts.push(Part::Short(Column::Url));
            } else {
                let field = config.field(&one).to_ascii_lowercase();
                parts.push(match By::new(&field, &self.answers) {
                    By::Field(_)
                    | By::Column(
                        Column::Client
                        | Column::Url
                        | Column::Source
                        | Column::Template
                        | Column::Agent
                        | Column::Host,
                    ) => {
                        if let Err(e) = known(&field, &self.answers.store) {
                            let tabs: Vec<String> = config
                                .tabs
                                .iter()
                                .filter(|tab| {
                                    Page::new((*tab).clone(), Vec::new(), STEPS)
                                        .suits(&self.answers)
                                })
                                .map(|tab| {
                                    tab.title(self.answers.store.is_messages()).to_lowercase()
                                })
                                .collect();
                            let close = close(name, tabs.iter().map(String::as_str));
                            let close = if close.is_empty() {
                                String::new()
                            } else {
                                format!(", maybe the tab {}", close.join(", "))
                            };
                            bail!(
                                "Nothing to show as «{name}»{close}. {e}. Tabs: {}",
                                tabs.join(", ")
                            );
                        }
                        Part::Field(field)
                    }
                    _ => page(Arc::new(Tab::single(Block::by(&field)))),
                });
            }
        }
        Ok(parts)
    }

    /// The same as in the header of the screen.
    fn head(&mut self, settings: &Settings) -> String {
        let query = Query {
            conditions: self.filter.clone(),
            want: Want::Stats,
            ..Query::default()
        };
        self.wait(&query);
        let facts = facts::head(self.answers.stats(&query), self.answers.store.is_messages());
        format!(
            "{}: {}",
            settings.title(),
            facts
                .iter()
                .map(|fact| fact.text.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn text(
        &mut self,
        parts: &mut [Part],
        colour: bool,
        mut growth: Option<&mut Growth>,
    ) -> String {
        let mut out = String::new();
        for part in parts {
            match part {
                Part::Short(column) => self.short(*column, colour, growth.as_deref_mut(), &mut out),
                Part::Field(field) => self.field(field, colour, growth.as_deref_mut(), &mut out),
                Part::Page(page) => self.page(page, colour, growth.as_deref_mut(), &mut out),
            }
        }
        out
    }

    /// The whole answer to a question: the console waits for it.
    fn wait(&mut self, query: &Query) {
        self.answers.ask(query);
        self.answers.update();
        self.answers.wait();
    }

    fn short(
        &mut self,
        column: Column,
        colour: bool,
        growth: Option<&mut Growth>,
        out: &mut String,
    ) {
        let query = Query {
            conditions: self.filter.clone(),
            want: Want::Stats,
            ..Query::default()
        };
        self.wait(&query);
        let (title, plural, wide) = if column == Column::Url {
            ("URL", "URLs", 50)
        } else {
            ("IP", "IPs", 15)
        };
        let (keys, names, top) = (
            &self.answers.stats(&query)[column],
            &self.answers.store.names[column],
            self.answers.top.unwrap_or(TOP),
        );
        if keys.unique() == 0 {
            eprintln!("logutil: no {plural} found in this log");
        }
        out.push_str(&format!(
            "\nTop {top} {plural} (total unique: {}):\n",
            keys.unique()
        ));
        let mut table = Text::new(
            [Head::left(title, wide), Head::left("Requests", 10)],
            title,
            growth,
        );
        for (id, key) in best(keys, top) {
            table.add(
                vec![
                    plain(String::from_utf8_lossy(names.get(id)).into_owned()),
                    plain(key.count.to_string()),
                ],
                key.count,
            );
        }
        table.write(colour, out);
    }

    fn field(&mut self, field: &str, colour: bool, growth: Option<&mut Growth>, out: &mut String) {
        let query = Query {
            conditions: self.filter.clone(),
            want: Want::Groups(field.to_string()),
            ..Query::default()
        };
        self.wait(&query);
        let Some(View { groups, .. }) = self.answers.view(&query) else {
            return;
        };
        let top = self.answers.top.unwrap_or(TOP);
        let sized = self.answers.store.stats.sizes > 0;
        let total = groups.keys.iter().map(|(_, key)| key.count).sum::<u64>() + groups.other;
        let without = groups.keys.get(0).count;
        if without == total {
            eprintln!("logutil: no record has the field {field}");
        }
        let mut zone = self.answers.zone.clone();
        out.push_str(&format!(
            "\nTop {top} by {field} (total unique: {}):\n",
            groups.count() - (without > 0) as u64
        ));
        let heads = [
            Head::left(field, 40),
            Head::right("Requests", 10),
            Head::right("Share", 6),
            Head::right("Errors", 6),
            Head::right("Traffic", 8),
            Head::right("Average", 8),
            Head {
                width: 0,
                ..Head::left("Last seen", 19)
            },
        ];
        let mut table = Text::new(heads, field, growth);
        for (id, key) in best(&groups.keys, top) {
            let name = if id == 0 {
                "(none)".to_string()
            } else {
                clean(groups.names.get(id))
            };
            let numbers = [
                number(key.count),
                percent(key.count, total),
                percent(key.errors, key.count),
                if sized { size(key.bytes) } else { "-".into() },
                key.average().map_or("-".into(), duration),
                date_time(key.last, &mut zone),
            ];
            table.add(
                [name].into_iter().chain(numbers).map(plain).collect(),
                key.count,
            );
        }
        table.write(colour, out);
        if groups.other > 0 {
            out.push_str(&format!(
                "Too many different values: {} more records are not in the table\n",
                number(groups.other)
            ));
        }
    }

    fn page(
        &mut self,
        page: &mut Page,
        colour: bool,
        mut growth: Option<&mut Growth>,
        out: &mut String,
    ) {
        let blocks = page.blocks(&self.answers);
        self.answers.update();
        // a table may follow the selection in another one: each pass answers the questions asked in the previous one
        loop {
            page.prepare(&mut self.answers, &self.filter, &blocks, 0);
            self.answers.sweep();
            if page.is_ready(&blocks, &self.answers) {
                break;
            }
            self.answers.wait();
        }
        let messages = self.answers.store.is_messages();
        let tab = page.tab.clone();
        let timed = blocks
            .iter()
            .any(|at| page.states[*at].by == Some(By::Time));
        if blocks.len() > 1 {
            out.push_str(&format!("\n=== {} ===\n", tab.title(messages)));
        }
        for at in blocks {
            let (block, state) = (&tab.blocks[at], &page.states[at]);
            // the same chart is beside it as a table
            if block.show() == Show::Chart && timed {
                continue;
            }
            // nothing can be selected in the neighbour block: it is empty
            if page
                .parent(at)
                .is_some_and(|parent| page.states[parent].list.len == 0)
            {
                continue;
            }
            let title = page.title(at, &self.answers);
            let top = self.answers.top.unwrap_or(TOP);
            let limited = block.show() == Show::Records || state.by == Some(By::Suspect);
            let note = if limited && state.list.len > 0 {
                format!(
                    "{} of {}",
                    number(top.min(state.list.len) as u64),
                    number(state.list.len as u64)
                )
            } else {
                page.note(at, &self.answers)
            };
            out.push_str(&format!(
                "\n{title}{}:\n",
                if note.is_empty() {
                    String::new()
                } else {
                    format!(" ({note})")
                }
            ));
            let stats = state.asked.stats(&self.answers);
            let before = out.len();
            match block.show() {
                Show::Summary => facts::summary(stats, &mut self.answers.zone.clone())
                    .iter()
                    .for_each(|line| {
                        out.push_str(
                            &line
                                .iter()
                                .map(|cell| paint(&cell.text, cell.tone, colour))
                                .collect::<Vec<_>>()
                                .join("   "),
                        );
                        out.push('\n');
                    }),
                Show::Numbers => {
                    facts::numbers(stats, &state.table.series)
                        .iter()
                        .for_each(|(name, cell)| {
                            out.push_str(&format!(
                                "{name:<10} {}\n",
                                paint(&cell.text, cell.tone, colour)
                            ))
                        })
                }
                Show::Heatmap => {
                    let heads = [Head::left("Date", 0)]
                        .into_iter()
                        .chain((0..24).map(|hour| Head::right(&format!("{hour:02}"), 0)));
                    let mut table = Text::new(heads, &title, None);
                    for (day, hours) in &state.table.heat.days {
                        table.add(
                            [day_name(*day)]
                                .into_iter()
                                .chain(hours.iter().map(|hour| hour.count.to_string()))
                                .map(plain)
                                .collect(),
                            0,
                        );
                    }
                    table.write(colour, out);
                }
                Show::Chart => {
                    let series = &state.table.series;
                    let mut table = Text::new(
                        [
                            Head::left("Time", 0),
                            Head::right("Count", 0),
                            Head::right("Errors", 0),
                        ],
                        &title,
                        None,
                    );
                    for (index, value) in series.values.iter().enumerate() {
                        let time = date_time(
                            (series.start + index as i64 * series.step) * 1000,
                            &mut self.answers.zone.clone(),
                        );
                        table.add(
                            vec![
                                plain(time),
                                plain(number(value.count)),
                                Cell::new(
                                    number(value.errors),
                                    Tone::errors(value.errors, value.count),
                                ),
                            ],
                            0,
                        );
                    }
                    table.write(colour, out);
                }
                Show::Table | Show::Records => {
                    let mut columns = columns(block, state.by.as_ref(), &self.answers.store.stats);
                    // the bar and the share beside it say the same thing
                    let part = columns.iter().any(|column| column.field == Field::Part);
                    columns.retain(|column| column.field != Field::Share || !part);
                    let heads = columns.iter().map(|column| Head {
                        right: column.right || column.field == Field::Share,
                        ..Head::left(
                            if column.field == Field::Share {
                                "Share"
                            } else {
                                &column.title
                            },
                            0,
                        )
                    });
                    let counted = columns.iter().any(|column| column.field == Field::Count);
                    let mut table =
                        Text::new(heads, &title, growth.as_deref_mut().filter(|_| counted));
                    let mut cells = Cells::new(&self.answers, state, LONGEST);
                    for line in 0..if limited {
                        top.min(state.list.len)
                    } else {
                        state.list.len
                    } {
                        table.add(
                            cells.line(&columns, line).unwrap_or_default(),
                            state.table.lines.get(line).map_or(0, |line| line.key.count),
                        );
                    }
                    table.write(colour, out);
                }
            }
            let nothing = match block.show() {
                Show::Table | Show::Records => state.list.len == 0,
                Show::Chart => state.table.series.values.is_empty(),
                Show::Heatmap => state.table.heat.days.is_empty(),
                Show::Summary | Show::Numbers => out.len() == before,
            };
            if nothing {
                out.truncate(before);
                out.push_str(&page.empty(at, &self.answers));
                out.push('\n');
            }
        }
    }

    /// The same tables at the same place once a second. After Ctrl+C the last one stays.
    fn live(&mut self, settings: &Settings, parts: &mut [Part]) -> Result<()> {
        let mut growth = Growth::default();
        let (mut drawn, mut before) = (0, None::<(Instant, u64)>);
        loop {
            let stats = &self.answers.store.stats;
            let (now, records) = (Instant::now(), stats.records());
            growth.seconds = before.map_or(0.0, |(at, _)| (now - at).as_secs_f64());
            let rate = before.map_or(0.0, |(_, old)| {
                records.saturating_sub(old) as f64 / growth.seconds
            });
            before = Some((now, records));
            let mut text = format!("{}, {rate:.0}/s\n", self.head(settings));
            text.push_str(&self.text(parts, true, Some(&mut growth)));
            let (wide, high) = crossterm::terminal::size()
                .map_or((80, 24), |(wide, high)| (wide as usize, high as usize));
            let lines: Vec<&str> = text.lines().collect();
            let fit = high.saturating_sub(2).max(1).min(lines.len());
            // written in one piece: stopping does not leave half of a table
            let mut screen = if drawn > 0 {
                format!("\x1b[{drawn}A\r")
            } else {
                String::new()
            };
            for line in &lines[..fit] {
                screen.push_str(&fit_line(line, wide));
                screen.push_str("\x1b[K\n");
            }
            if fit < lines.len() {
                screen.push_str(&format!(
                    "… {} more lines do not fit\x1b[K\n",
                    lines.len() - fit
                ));
            }
            screen.push_str("\x1b[J");
            drawn = fit + (fit < lines.len()) as usize;
            stdout().write_all(screen.as_bytes())?;
            stdout().flush()?;
            while !self.ended && now.elapsed() < SECOND {
                self.pull(SECOND.saturating_sub(now.elapsed()))?;
            }
            if self.ended
                && before.is_some_and(|(_, old)| old == self.answers.store.stats.records())
            {
                return self.warning.take().map_or(Ok(()), |text| bail!(text));
            }
        }
    }

    /// Records one after another: parsed ones to a terminal, the original lines to a pipe.
    fn stream(mut self, terminal: bool) -> Result<()> {
        let mut view = View::new(
            Query {
                conditions: self.filter.clone(),
                ..Query::default()
            },
            &self.answers.store,
        );
        let more: Vec<String> = self
            .answers
            .config
            .stream
            .iter()
            .filter(|field| self.answers.store.has(field))
            .cloned()
            .collect();
        let mut shown = 0;
        // the text up to this place has been given out
        let mut done = 0;
        loop {
            view.update(&self.answers.store);
            view.wait(&self.answers.store);
            let mut out = String::new();
            let mut raw = Vec::new();
            for at in (0..view.len() - shown)
                .rev()
                .filter_map(|position| view.at(position))
            {
                let row = self.answers.store.data.row(at);
                if terminal {
                    out.push_str(&self.record(&row, &more));
                } else {
                    raw.extend(
                        self.answers
                            .store
                            .data
                            .text(&row, usize::MAX)
                            .unwrap_or_default(),
                    );
                    raw.push(b'\n');
                }
                done = row.offset + row.len as u64;
            }
            shown = view.len();
            stdout().write_all(out.as_bytes())?;
            stdout().write_all(&raw)?;
            stdout().flush()?;
            if self.ended {
                return self.warning.take().map_or(Ok(()), |text| bail!(text));
            }
            let last = self.answers.store.data.len();
            self.pull(SECOND)?;
            // everything that has already come is printed together
            while !self.ended && self.loading_more()? {}
            let data = &self.answers.store.data;
            if data.len() < last {
                view.restart(&self.answers.store);
                view.wait(&self.answers.store);
                shown = view.len();
            } else if last > 0 && shown > 0 {
                // the last record got a continuation: the next lines of a stack trace
                let row = data.row(last - 1);
                let end = row.offset + row.len as u64;
                view.update(&self.answers.store);
                if view.position(last - 1).is_some() && end > done {
                    let text = data.text(&row, usize::MAX).unwrap_or_default();
                    let from = (done.saturating_sub(row.offset) as usize + 1).min(text.len());
                    stdout().write_all(&[&text[from..], b"\n"].concat())?;
                    done = end;
                }
            }
        }
    }

    fn loading_more(&mut self) -> Result<bool> {
        let before = self.read;
        self.pull(Duration::ZERO)?;
        Ok(self.read != before)
    }

    /// A record in one line: an error is red, a slow one is yellow.
    fn record(&self, row: &Row, more: &[String]) -> String {
        let store = &self.answers.store;
        let mut zone = self.answers.zone.clone();
        let mut scratch = Scratch::default();
        let mut line = String::new();
        for (field, wide) in [
            (Field::Time, 14),
            (Field::State, 6),
            (Field::Duration, 8),
            (Field::Who, 15),
            (Field::Method, 4),
        ] {
            if store.stats.durations.count == 0 && field == Field::Duration
                || store.stats.requests == 0 && field == Field::Method
            {
                continue;
            }
            line.push_str(&format!(
                "{:<wide$}  ",
                row_cell(store, row, field, &mut zone).text
            ));
        }
        line.push_str(&what(store, row, &zone, &mut scratch, LONGEST).unwrap_or_default());
        for name in more {
            let value = with_record(store, row, &zone, &mut scratch, LONGEST, |_, parts| {
                let mut value = Vec::new();
                if let Some(parts) = parts {
                    first(parts.reader, parts.record, name, parts.clock, &mut value);
                }
                clean(&value)
            });
            line.push_str(
                &value
                    .filter(|value| !value.is_empty())
                    .map_or(String::new(), |value| format!("  {name}={value}")),
            );
        }
        // a stack trace stands under its message, as in the file
        if row.kind == Kind::Message
            && !store.reader().is_some_and(|reader| reader.is_long())
            && let Some(text) = store.data.text(row, LONGEST)
            && let Some(at) = memchr::memchr(b'\n', &text)
        {
            text[at + 1..]
                .split(|c| *c == b'\n')
                .for_each(|more| line.push_str(&format!("\n{}", clean(more))));
        }
        let slow = row.duration != NO_DURATION && row.duration > SLOW_US;
        format!(
            "{}\n",
            paint(
                &line,
                if row.is_error() {
                    Tone::Bad
                } else if slow {
                    Tone::Warn
                } else {
                    Tone::Text
                },
                true
            )
        )
    }
}

fn best(keys: &Keys, top: usize) -> impl Iterator<Item = (u32, crate::data::keys::Key)> {
    keys.sorted(top, |key| key.count, |_| true)
        .into_iter()
        .map(|id| (id, keys.get(id)))
}

fn plain(text: String) -> Cell {
    Cell::new(text, Tone::Text)
}

fn paint(text: &str, tone: Tone, colour: bool) -> String {
    let code = match tone {
        Tone::Dim => 90,
        Tone::Good => 32,
        Tone::Moved => 34,
        Tone::Warn => 33,
        Tone::Bad => 31,
        Tone::Accent => 36,
        Tone::Text | Tone::Heat(_) => 0,
    };
    if colour && code > 0 && !text.trim().is_empty() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// A coloured line not wider than the screen.
fn fit_line(line: &str, wide: usize) -> String {
    let mut out = String::new();
    let mut room = wide;
    for (index, piece) in line.split('\x1b').enumerate() {
        let (code, text) = if index == 0 {
            ("", piece)
        } else {
            piece.split_at(piece.find('m').map_or(0, |at| at + 1))
        };
        if index > 0 {
            out.push('\x1b');
            out.push_str(code);
        }
        out.push_str(&cut_end(text, room));
        room = room.saturating_sub(width(text));
    }
    out
}

/// How many each line of the table had last time: this shows what grows.
#[derive(Default)]
struct Growth {
    counts: HashMap<(String, String), u64>,
    seconds: f64,
}

struct Head {
    title: String,
    /// The least width of a column and the length of the rule under it.
    width: usize,
    rule: usize,
    right: bool,
}

impl Head {
    fn left(title: &str, width: usize) -> Head {
        Head {
            title: title.into(),
            width,
            rule: width,
            right: false,
        }
    }

    fn right(title: &str, width: usize) -> Head {
        Head {
            right: true,
            ..Head::left(title, width)
        }
    }
}

/// A table as text: columns by the width of their contents, values are not cut.
struct Text<'a> {
    heads: Vec<Head>,
    rows: Vec<Vec<Cell>>,
    name: String,
    growth: Option<&'a mut Growth>,
}

impl<'a> Text<'a> {
    fn new(
        heads: impl IntoIterator<Item = Head>,
        name: &str,
        growth: Option<&'a mut Growth>,
    ) -> Self {
        let mut heads: Vec<Head> = heads.into_iter().collect();
        if growth.is_some() {
            heads.iter_mut().for_each(|head| head.width = head.rule);
            heads.push(Head::right("+/s", 6));
        }
        Text {
            heads,
            rows: Vec::new(),
            name: name.into(),
            growth,
        }
    }

    fn add(&mut self, mut cells: Vec<Cell>, count: u64) {
        if let Some(growth) = &mut self.growth {
            let key = (
                self.name.clone(),
                cells
                    .first()
                    .map(|cell| cell.text.clone())
                    .unwrap_or_default(),
            );
            let old = growth.counts.insert(key, count);
            let rate = old
                .filter(|_| growth.seconds > 0.0)
                .map_or(0.0, |old| count.saturating_sub(old) as f64 / growth.seconds);
            cells.push(Cell::new(
                if rate > 0.0 {
                    format!("+{rate:.0}")
                } else {
                    String::new()
                },
                Tone::Good,
            ));
        }
        self.rows.push(cells);
    }

    fn write(mut self, colour: bool, out: &mut String) {
        let last = self.heads.len() - 1;
        for (at, head) in self
            .heads
            .iter_mut()
            .enumerate()
            .filter(|(_, head)| head.rule == 0)
        {
            let most = self
                .rows
                .iter()
                .filter_map(|row| row.get(at))
                .map(|cell| width(&cell.text))
                .max()
                .unwrap_or(0)
                .max(width(&head.title));
            // nothing is aligned after the last column, and a message of thousands of characters is no reason to draw
            // a rule as long
            (head.width, head.rule) = if at == last && !head.right {
                (0, most.min(80))
            } else {
                (most, most)
            };
        }
        let pad = |text: &str, head: &Head, tone, colour| {
            let space = " ".repeat(head.width.saturating_sub(width(text)));
            if head.right {
                format!("{space}{}", paint(text, tone, colour))
            } else {
                format!("{}{space}", paint(text, tone, colour))
            }
        };
        let heads: Vec<String> = self
            .heads
            .iter()
            .map(|head| pad(&head.title, head, Tone::Text, false))
            .collect();
        let rules: Vec<String> = self
            .heads
            .iter()
            .map(|head| "-".repeat(head.rule))
            .collect();
        out.push_str(&format!("{}\n{}\n", heads.join(" | "), rules.join("-+-")));
        for row in &self.rows {
            let cells: Vec<String> = row
                .iter()
                .zip(&self.heads)
                .map(|(cell, head)| pad(&cell.text, head, cell.tone, colour))
                .collect();
            out.push_str(&cells.join(" | "));
            out.push('\n');
        }
    }
}
