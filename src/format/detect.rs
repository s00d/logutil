//! Выбор формата по образцу файла. Все форматы, какими бы они ни были, получают одну оценку: сколько строк прочитано
//! и сколько в них нашлось полей.

use super::columns::Layout;
use super::guess::{self, Anchor};
use super::meaning::{Record, authority};
use super::peel::{Wrap, strip_ansi};
use super::split::{json::Keys, table::Table};
use super::time::Clock;
use super::{Format, Origin, Parsed, Reader, Rule, Scratch};
use crate::config::Config;
use std::sync::Arc;

const LINES: usize = 400;

/// Строки образца, без последней недописанной.
fn lines(sample: &[u8]) -> impl Iterator<Item = &[u8]> {
    sample
        .split(|c| *c == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .map(|l| &l[l.iter().take_while(|c| **c == 0).count()..])
        .filter(|l| !l.trim_ascii().is_empty())
}

/// Как форматы прочитали образец.
struct Sample<'c> {
    lines: Vec<Vec<u8>>,
    keys: Keys,
    clock: &'c mut Clock,
}

/// Сколько строк прочитано, сколько в них полей и у скольких строк не осталось лишнего хвоста.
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

    /// Убирает строки, которые этот формат прочитал.
    fn take(&mut self, format: &Format) {
        if matches!(format.rule, Rule::Lines(_) | Rule::Table(_)) {
            // остальное это продолжения записей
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

    /// Снимает цвета и обёртки и запоминает их в `reader`.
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

/// `head` это начало файла, `tail` его конец (пустой, если файл маленький). `preset`: имя формата, если его выбрал человек.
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
    let mut reader = Reader::default();
    let mut formats: Vec<Arc<Format>> = config
        .formats
        .iter()
        .filter(|f| preset.map_or(!f.is_text(), |name| f.is_named(name)))
        .cloned()
        .collect();
    // формат, написанный под всю строку, важнее обёртки: `$host | $status` похоже на вывод docker compose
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
        // образец не подошёл: пусть решают все варианты этого имени
        reader.formats = formats;
    }
    sample.lines = all;
    reader.site = site(&reader, &mut sample);
    reader
}

/// Разбор по форме для строк, которые не прочитал ни один известный формат.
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
        // у строки в обёртке есть время и источник: она всегда запись
        Anchor::Any
    } else if !reader.formats.is_empty() && left.len() <= 20 || timed > 0 && timed * 2 >= leveled {
        Anchor::Time
    } else if leveled > 0 && leveled * 20 >= left.len() {
        Anchor::Level
    } else if reader.formats.is_empty() {
        Anchor::Any
    } else {
        Anchor::Time
    };
    // запасной разбор не назван, пока узнанный формат читает хотя бы половину строк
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

/// Сервер, чьё имя стоит в адресах почти всех запросов. У прямого прокси серверы разные, и его адреса остаются полными.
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

/// Берёт формат, который прочитал больше строк (с точностью до 5%), а среди таких больше полей, убирает его строки
/// и повторяет: в одном потоке бывает несколько форматов.
fn cover(
    mut candidates: Vec<Arc<Format>>,
    sample: &mut Sample,
    config: &Config,
) -> Vec<Arc<Format>> {
    let mut chosen: Vec<Arc<Format>> = Vec::new();
    let shape = Format::found(
        "",
        Rule::Text(config.guess(Anchor::Any, Layout::of(&sample.lines))),
    );
    let least = (sample.lines.len() / 50).max(1);
    while !sample.lines.is_empty() {
        let all = sample.lines.len();
        let mut best: Option<((usize, u32, usize), usize, Score)> = None;
        for (index, format) in candidates.iter().enumerate() {
            let score = sample.score(format);
            // при равных полях лучше тот, у кого не осталось лишнего хвоста
            let order = ((score.lines * 20).div_ceil(all), score.fields, score.exact);
            // у программы бывает второй вид строк, и он может быть редким
            let related = chosen.iter().any(|c| c.name == format.name);
            if (score.lines >= least || related && score.lines > 0)
                && best.is_none_or(|(s, ..)| order > s)
            {
                best = Some((order, index, score));
            }
        }
        let Some((_, index, score)) = best else { break };
        let format = candidates.remove(index);
        // сервер пишет строку целиком: формат из его настроек, после которого остаётся хвост, не от этого журнала
        if matches!(format.origin, Origin::Server(_)) && score.exact * 2 < score.lines {
            continue;
        }
        if let Rule::Line(template) = &format.rule {
            sample.clock.follow(format.time.as_ref());
            if template.is_doubtful(&sample.lines, sample.clock) {
                continue;
            }
            // похожий чужой формат кладёт значения не в свои поля; разбор по форме, нашедший больше, вернее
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
    // точные форматы раньше общих: иначе общий заберёт их строки
    let general = |f: &Arc<Format>| matches!(&f.rule, Rule::Json(json) if json.is_general());
    chosen.sort_by_key(general);
    if !chosen.iter().any(general)
        && let Some((name, json)) = chosen.iter().find_map(|f| {
            if let Rule::Json(json) = &f.rule {
                Some((f.name.clone(), json.general()))
            } else {
                None
            }
        })
    {
        chosen.push(Format::found(&name, Rule::Json(json)));
    }
    chosen
}

/// Насколько формат подходит файлу.
pub struct Match {
    pub format: Arc<Format>,
    /// Сколько строк образца прочитано, в процентах, и сколько полей в среднем находится.
    pub lines: usize,
    pub fields: usize,
}

/// Оценка каждого известного формата, для выбора вручную.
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

/// Сколько строк образца понятно выбранному формату и сколько их всего.
pub fn coverage(reader: &Reader, sample: &[u8], clock: &mut Clock) -> (usize, usize) {
    let mut scratch = Scratch::default();
    let (mut good, mut all) = (0, 0);
    for line in lines(sample).take(200) {
        match reader.read(line, &mut scratch, clock) {
            Parsed::Record(_) => (good, all) = (good + 1, all + 1),
            Parsed::Unknown => all += 1,
            Parsed::Service => {}
        }
    }
    (good, all)
}
