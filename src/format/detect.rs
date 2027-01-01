//! Choosing the format by a sample of the file. All formats, whatever they are, get one score: how many lines are
//! read and how many fields are found in them.

use super::columns::Layout;
use super::guess::{self, Anchor};
use super::meaning::{Record, Role, authority};
use super::peel::{Wrap, strip_ansi};
use super::split::{json::Keys, table::Table};
use super::time::Clock;
use super::{Format, Origin, Parsed, Reader, Rule, Scratch};
use crate::config::Config;
use std::sync::Arc;

const LINES: usize = 400;

/// Lines of the sample without the last unfinished one.
fn lines(sample: &[u8]) -> impl Iterator<Item = &[u8]> {
    sample
        .split(|c| *c == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .map(|l| &l[l.iter().take_while(|c| **c == 0).count()..])
        .filter(|l| !l.trim_ascii().is_empty())
}

/// How formats have read the sample.
struct Sample<'c> {
    lines: Vec<Vec<u8>>,
    keys: Keys,
    clock: &'c mut Clock,
}

/// How many lines are read, how many fields they have and how many lines have no tail left.
#[derive(Clone, Copy, Default, PartialEq)]
struct Score {
    lines: usize,
    fields: u32,
    exact: usize,
}

impl Sample<'_> {
    fn score(&mut self, format: &Format) -> Score {
        let mut score = Score::default();
        if let Rule::Lines(rule) = &format.rule {
            self.clock.follow(format.time.as_ref());
            let (records, lines) = rule.records(&self.lines, self.clock);
            score.lines = lines;
            score.fields = records
                .iter()
                .filter_map(|record| rule.parse(record, self.clock))
                .map(|r| r.richness())
                .sum();
            return score;
        }
        for line in &self.lines {
            if let Some(record) = format.parse(line, &mut self.keys, self.clock) {
                score.lines += 1;
                score.fields += record.richness();
                score.exact += record.exact as usize;
            } else if matches!(&format.rule, Rule::Table(table) if table.is_service(line)) {
                score.lines += 1;
            }
        }
        score
    }

    /// Removes the lines this format has read.
    fn take(&mut self, format: &Format) {
        if matches!(format.rule, Rule::Lines(_) | Rule::Table(_)) {
            // the rest continues the records
            return self.lines.clear();
        }
        let (keys, clock) = (&mut self.keys, &mut *self.clock);
        self.lines
            .retain(|line| format.parse(line, keys, clock).is_none());
    }

    fn records<'a>(&'a mut self, format: &'a Format) -> impl Iterator<Item = Record<'a>> {
        self.lines
            .iter()
            .filter_map(|line| format.parse(line, &mut self.keys, self.clock))
    }

    /// Takes off colours and envelopes and remembers them in `reader`.
    fn peel(&mut self, reader: &mut Reader) {
        let mut buffer = Vec::new();
        if self.lines.iter().any(|l| l.contains(&0x1b)) {
            reader.ansi = true;
            self.lines
                .iter_mut()
                .for_each(|l| *l = strip_ansi(l, &mut buffer).to_vec());
        }
        while reader.wraps.len() < 3 {
            let clock = &mut *self.clock;
            let Some(wrap) = Wrap::ALL.into_iter().find(|wrap| {
                self.lines
                    .iter()
                    .filter(|l| wrap.open(l, &mut buffer, clock).is_some())
                    .count()
                    * 2
                    > self.lines.len()
            }) else {
                break;
            };
            if reader.wraps.contains(&wrap) {
                break;
            }
            for line in &mut self.lines {
                if let Some(outer) = wrap.open(line, &mut buffer, clock) {
                    *line = outer.text.to_vec();
                }
            }
            self.lines.retain(|l| !l.trim_ascii().is_empty());
            reader.wraps.push(wrap);
        }
    }
}

/// `head` is the beginning of the file, `tail` its end (empty if the file is small). `preset`: the name of the format
/// if a person chose it.
pub fn detect(
    head: &[u8],
    tail: &[u8],
    config: &Config,
    preset: Option<&str>,
    clock: &mut Clock,
) -> Reader {
    let lines = lines(head)
        .take(LINES)
        .chain(lines(tail).take(LINES / 4))
        .map(<[u8]>::to_vec)
        .collect();
    let mut sample = Sample {
        lines,
        keys: Keys::default(),
        clock,
    };
    let mut reader = Reader {
        inside: config.inside.clone(),
        ..Reader::default()
    };
    let mut formats: Vec<Arc<Format>> = config
        .formats
        .iter()
        .filter(|f| preset.map_or(!f.is_text(), |name| f.is_named(name)))
        .cloned()
        .collect();
    // a format written for the whole line matters more than an envelope: `$host | $status` looks like the output of
    // docker compose
    let written: Vec<_> = formats
        .iter()
        .filter(|f| f.origin != Origin::BuiltIn)
        .cloned()
        .collect();
    let (keys, clock) = (&mut sample.keys, &mut *sample.clock);
    if sample
        .lines
        .iter()
        .filter(|l| written.iter().any(|f| f.parse(l, keys, clock).is_some()))
        .count()
        * 2
        <= sample.lines.len()
    {
        sample.peel(&mut reader);
    }
    if !reader.wraps.is_empty() {
        formats.retain(|f| !matches!(f.rule, Rule::Lines(_)));
    }
    if preset.is_none()
        && let Some(table) = Table::of(&sample.lines, &config.dictionary, sample.clock)
    {
        formats.insert(0, Format::found(table.name(), Rule::Table(table)));
    }
    let all = sample.lines.clone();
    reader.formats = cover(formats.clone(), &mut sample, config);
    if preset.is_none() {
        fallback(&mut reader, &sample, all.len(), config);
    } else if reader.formats.is_empty() {
        // the sample did not fit: let all variants of this name decide
        reader.formats = formats;
    }
    sample.lines = all;
    reader.site = site(&reader, &mut sample);
    reader
}

/// Parsing by the look for lines that no known format has read.
fn fallback(reader: &mut Reader, sample: &Sample, all: usize, config: &Config) {
    if reader
        .formats
        .iter()
        .any(|f| matches!(f.rule, Rule::Table(_)))
    {
        return;
    }
    let mut clock = sample.clock.clone();
    let left = &sample.lines;
    let layout = Layout::of(left);
    let shape = config.guess(Anchor::Any, layout);
    let some = left.len().min(LINES / 4);
    let requests = left[..some]
        .iter()
        .filter(|l| {
            shape
                .parse(l, &mut Keys::default(), &mut clock)
                .is_some_and(|r| r.is_request())
        })
        .count()
        * 2
        > some;
    let timed = left
        .iter()
        .filter(|l| guess::locate(l, &mut clock).is_some())
        .count();
    let leveled = left.iter().filter(|l| guess::starts_with_level(l)).count();
    let anchor = if !reader.wraps.is_empty() {
        // a line in an envelope has a time and a source: it is always a record
        Anchor::Any
    } else if !reader.formats.is_empty() && left.len() <= 20
        || timed > 0 && timed * 2 >= leveled
        // what an application log leaves is the continuation of its records: `Error: ...` above a stack trace
        || reader
            .formats
            .iter()
            .any(|f| matches!(&f.rule, Rule::Message(rule) if rule.0.has_role(Role::Time)))
    {
        Anchor::Time
    } else if leveled > 0 && leveled * 20 >= left.len() {
        Anchor::Level
    } else if reader.formats.is_empty() {
        Anchor::Any
    } else {
        Anchor::Time
    };
    // the fallback has no name while the recognised format reads at least half of the lines
    let name = match reader.formats.is_empty() || left.len() * 2 > all {
        true if requests => "access log",
        true => "app log",
        false => "",
    };
    reader.formats.push(Format::found(
        name,
        Rule::Text(config.guess(anchor, layout)),
    ));
    if anchor == Anchor::Time && leveled > 0 {
        reader.starting = Some(reader.formats.len() as u8);
        reader.formats.push(Format::found(
            "",
            Rule::Text(config.guess(Anchor::Level, None)),
        ));
    }
}

/// The server whose name stands in the addresses of almost all requests. A forward proxy has different servers, and
/// its addresses stay full.
fn site(reader: &Reader, sample: &mut Sample) -> Option<Vec<u8>> {
    let (keys, clock) = (&mut sample.keys, &mut *sample.clock);
    let target = |line: &Vec<u8>| {
        let record = reader
            .formats
            .iter()
            .find_map(|f| f.parse(line, keys, clock))?;
        (record.is_request() && !record.bad_request).then(|| record.target.into_owned())
    };
    let targets: Vec<Vec<u8>> = sample.lines.iter().filter_map(target).collect();
    let name = authority(targets.iter().find(|t| t.starts_with(b"http"))?)?.0;
    let same = targets
        .iter()
        .filter(|t| authority(t).is_some_and(|(n, _)| n == name))
        .count();
    (same > 1 && same * 10 >= targets.len() * 9).then(|| name.to_vec())
}

/// Takes the format that read more lines (to within 5%), and among those the one with more fields, removes its lines
/// and repeats: one stream may have several formats.
fn cover(
    mut candidates: Vec<Arc<Format>>,
    sample: &mut Sample,
    config: &Config,
) -> Vec<Arc<Format>> {
    let mut chosen: Vec<Arc<Format>> = Vec::new();
    let general = |f: &Arc<Format>| matches!(&f.rule, Rule::Json(json) if json.is_general());
    let shape = Format::found(
        "",
        Rule::Text(config.guess(Anchor::Any, Layout::of(&sample.lines))),
    );
    let least = (sample.lines.len() / 50).max(1);
    while !sample.lines.is_empty() {
        let all = sample.lines.len();
        let mut fit = Vec::new();
        for (index, format) in candidates.iter().enumerate() {
            let score = sample.score(format);
            // a program may have a second kind of lines, and it may be rare
            let related = chosen
                .iter()
                .any(|c| !c.programs.is_empty() && c.programs == format.programs);
            if score.lines >= least || related && score.lines > 0 {
                // JSON that has all the names of a longer list is of that program, whatever the others find in it
                let named = match &format.rule {
                    Rule::Json(json) => json.required(),
                    _ => 0,
                };
                // of equal fields the one that leaves no tail is better
                let order = (
                    (score.lines * 20).div_ceil(all),
                    named,
                    score.fields,
                    score.exact,
                );
                fit.push((order, index, score));
            }
        }
        // the upper one of equals
        let best = |fit: &mut dyn Iterator<Item = &(_, usize, Score)>| {
            fit.fold(None, |best: Option<&(_, usize, Score)>, new| match best {
                Some(best) if best.0 >= new.0 => Some(best),
                _ => Some(new),
            })
            .copied()
        };
        let mut found = best(&mut fit.iter());
        // any JSON reads every line, but the format of the program knows what the fields mean
        if found.is_some_and(|(_, index, _)| general(&candidates[index])) {
            let known = |f: &Arc<Format>| matches!(f.rule, Rule::Json(_)) && !general(f);
            found = best(
                &mut fit
                    .iter()
                    .filter(|(_, index, _)| known(&candidates[*index])),
            )
            .or(found);
        }
        let Some((_, index, score)) = found else {
            break;
        };
        let format = candidates.remove(index);
        // the server writes the whole line: a format from its settings that leaves a tail is not of this log
        if matches!(format.origin, Origin::Server(_)) && score.exact * 2 < score.lines {
            continue;
        }
        if let Rule::Line(template) = &format.rule {
            sample.clock.follow(format.time.as_ref());
            if template.is_doubtful(&sample.lines, sample.clock) {
                continue;
            }
            // a similar foreign format puts values into the wrong fields; parsing by the look that found more is more
            // correct
            if chosen.is_empty()
                && score.exact * 2 < all
                && sample
                    .records(&shape)
                    .filter(Record::is_request)
                    .map(|r| r.richness())
                    .sum::<u32>()
                    > score.fields
            {
                break;
            }
        }
        sample.take(&format);
        chosen.push(format);
    }
    // other lines of the program are read with the same names, after the exact ones
    let rest = chosen.iter().find_map(|f| match &f.rule {
        Rule::Json(json) if !json.is_general() => {
            Some(Format::found(&f.name, Rule::Json(json.general())))
        }
        _ => None,
    });
    if let Some(rest) = rest {
        chosen.retain(|f| !general(f));
        chosen.push(rest);
    }
    chosen
}

/// How well a format fits the file.
pub struct Match {
    pub format: Arc<Format>,
    /// How many lines of the sample are read, in per cent, and how many fields are found on average.
    pub lines: usize,
    pub fields: usize,
}

/// The score of every known format, for choosing by hand.
pub fn matches(head: &[u8], config: &Config, clock: &mut Clock) -> Vec<Match> {
    let mut sample = Sample {
        lines: lines(head).take(LINES / 4).map(<[u8]>::to_vec).collect(),
        keys: Keys::default(),
        clock,
    };
    sample.peel(&mut Reader::default());
    let all = sample.lines.len().max(1);
    config
        .formats
        .iter()
        .map(|format| {
            let score = sample.score(format);
            Match {
                format: format.clone(),
                lines: score.lines * 100 / all,
                fields: score.fields as usize / score.lines.max(1),
            }
        })
        .collect()
}

/// The first `limit` lines of the sample; those of one record, as in the slow log of MySQL, are together.
pub fn pieces(reader: &Reader, sample: &[u8], limit: usize, clock: &mut Clock) -> Vec<Vec<u8>> {
    let mut all: Vec<Vec<u8>> = lines(sample).take(limit).map(<[u8]>::to_vec).collect();
    for format in &reader.formats {
        if let Rule::Lines(rule) = &format.rule {
            let (records, taken) = rule.records(&all, clock);
            all.truncate(all.len() - taken);
            all.extend(records);
        }
    }
    all
}

/// How many lines of the sample the chosen format understands and how many there are.
pub fn coverage(reader: &Reader, sample: &[u8], clock: &mut Clock) -> (usize, usize) {
    let mut scratch = Scratch::default();
    let (mut good, mut all) = (0, 0);
    for piece in pieces(reader, sample, 200, clock) {
        let len = piece.split(|c| *c == b'\n').count();
        match reader.read(&piece, &mut scratch, clock) {
            Parsed::Record(_) => (good, all) = (good + len, all + len),
            Parsed::Unknown => all += len,
            Parsed::Service => {}
        }
    }
    (good, all)
}
