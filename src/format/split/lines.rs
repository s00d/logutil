//! Запись из нескольких строк: первая начинает её, остальные узнаются внутри в любом порядке.

use super::template::Template;
use crate::format::meaning::{Level, Record, Role};
use crate::format::{Each, Need, time::Clock};
use anyhow::{Result, ensure};

pub struct Lines {
    /// Строка, которая бывает перед первой и относится к той же записи.
    before: Option<Template>,
    first: Template,
    more: Vec<Template>,
}

/// Первая строка почти без постоянного текста бывает похожа на что угодно, поэтому таких строк должно быть много.
const FIXED: usize = 8;

/// Строки записи без пробелов в конце.
fn split(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let end = memchr::memchr(b'\n', text);
        rest = end.map(|end| &text[end + 1..]);
        Some(text[..end.unwrap_or(text.len())].trim_ascii_end())
    })
}

impl Lines {
    pub fn new(before: Option<Template>, mut lines: Vec<Template>) -> Result<Self> {
        ensure!(
            lines.len() > 1,
            "`lines` describes a record of several lines, for one line write `line`"
        );
        ensure!(
            before.as_ref().is_none_or(|b| !b.lead.needle().is_empty()),
            "`before` must start with a text"
        );
        Ok(Lines {
            before,
            first: lines.remove(0),
            more: lines,
        })
    }

    fn is_before(&self, line: &[u8]) -> bool {
        self.before
            .as_ref()
            .is_some_and(|b| line.starts_with(b.lead.needle()))
    }

    /// Начинается ли с этой строки новая запись. `previous`: строка перед ней.
    pub fn starts(&self, previous: &[u8], line: &[u8], clock: &mut Clock) -> bool {
        self.is_before(line) || !self.is_before(previous) && self.first.fits(line, clock)
    }

    /// Записи образца целиком и сколько строк они занимают; пусто: формат не тот.
    pub fn records(&self, sample: &[Vec<u8>], clock: &mut Clock) -> (Vec<Vec<u8>>, usize) {
        let mut records: Vec<Vec<u8>> = Vec::new();
        let (mut starts, mut lines) = (0, 0);
        for (at, line) in sample.iter().enumerate() {
            starts += self.first.fits(line, clock) as usize;
            if self.starts(at.checked_sub(1).map_or(b"", |at| &sample[at]), line, clock) {
                records.push(line.clone());
            } else if let Some(last) = records.last_mut() {
                last.extend_from_slice(b"\n");
                last.extend_from_slice(line);
            }
            lines += !records.is_empty() as usize;
        }
        let known = |line: &Vec<u8>, clock: &mut Clock| {
            self.more.iter().any(|t| t.fits(line.trim_ascii(), clock))
        };
        if self.first.fixed() < FIXED && starts * 5 <= sample.len()
            || !sample.iter().any(|line| known(line, clock))
        {
            return (Vec::new(), 0);
        }
        (records, lines)
    }

    /// `text` это запись целиком.
    pub fn parse<'a>(&self, text: &'a [u8], clock: &mut Clock) -> Option<Record<'a>> {
        let mut lines = split(text);
        let mut line = lines.next()?;
        let mut record = Record::default();
        if self.is_before(line) {
            self.before.as_ref()?.fill(line, clock, &mut record);
            line = lines.next()?;
        }
        self.first.fill(line, clock, &mut record)?;
        if self.first.has_role(Role::Level) && record.level == Level::None {
            return None;
        }
        self.each(lines, |template, line, new| {
            !new || template.fill(line, clock, &mut record).is_some()
        });
        self.first.finish(record, line, clock)
    }

    /// Находит шаблон для каждой следующей строки. `each` получает `false`, если шаблон уже был: значения остаются
    /// первые, а строка всё равно узнана.
    fn each<'a>(
        &self,
        lines: impl Iterator<Item = &'a [u8]>,
        mut each: impl FnMut(&Template, &'a [u8], bool) -> bool,
    ) {
        let mut used = 0u32;
        for line in lines.map(<[u8]>::trim_ascii).filter(|l| !l.is_empty()) {
            let found = self.more.iter().enumerate().find(|(at, t)| {
                line.starts_with(t.lead.needle()) && each(t, line, used >> at & 1 == 0)
            });
            used |= found.map_or(0, |(at, _)| 1 << at);
        }
    }

    pub fn fields(&self, text: &[u8], need: &Need, clock: &mut Clock, each: &mut Each) {
        let mut lines = split(text);
        let mut show = |template: &Template, line: &[u8]| match template.fill(
            line,
            clock,
            &mut Record::default(),
        ) {
            Some((_, wide)) => {
                template.fields(line, wide, need, clock, each);
                true
            }
            None => false,
        };
        let mut line = lines.next().unwrap_or_default();
        if let Some(before) = self.before.as_ref().filter(|_| self.is_before(line)) {
            show(before, line);
            line = lines.next().unwrap_or_default();
        }
        show(&self.first, line);
        self.each(lines, |template, line, new| !new || show(template, line));
    }
}
