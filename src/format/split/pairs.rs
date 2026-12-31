//! `ключ=значение ключ="значение в кавычках"`. Перед парами может стоять текст (роутер Heroku, межсетевой экран).

use crate::format::meaning::{Builder, Dictionary, Record, Text};
use crate::format::{Each, time::Clock, unescape};
use std::borrow::Cow;

fn is_key(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'/' | b'@' | b'$')
}

/// Перебирает пары; ответ: сколько их и сколько байт в словах без `=`.
pub fn split<'a>(line: &'a [u8], mut each: impl FnMut(&'a [u8], Text<'a>)) -> (usize, usize) {
    let (mut at, mut found, mut loose) = (0, 0, 0);
    while at < line.len() {
        if line[at] == b' ' || line[at] == b'\t' {
            at += 1;
            continue;
        }
        let from = at;
        while at < line.len() && is_key(line[at]) {
            at += 1;
        }
        if at == from || line.get(at) != Some(&b'=') {
            at += line[at..].iter().take_while(|c| **c != b' ').count();
            loose += at - from;
            continue;
        }
        let name = &line[from..at];
        at += 1;
        let value = if line.get(at) == Some(&b'"') {
            let from = at + 1;
            at = from;
            while at < line.len() && line[at] != b'"' {
                at += if line[at] == b'\\' { 2 } else { 1 };
            }
            at = at.min(line.len());
            let value = unescape(&line[from..at]);
            at += 1;
            value
        } else {
            let from = at;
            at += line[at..].iter().take_while(|c| **c != b' ').count();
            Cow::Borrowed(&line[from..at])
        };
        found += 1;
        each(name, value);
    }
    (found, loose)
}

/// Состоит ли текст только из пар.
pub fn is_pairs(text: &[u8]) -> bool {
    split(text, |_, _| {}).1 == 0
}

/// Строка, которая начинается с пары: иначе это текст, в котором просто встретилось `=`.
pub fn parse<'a>(line: &'a [u8], dictionary: &Dictionary, clock: &mut Clock) -> Option<Record<'a>> {
    let start = line.iter().take_while(|c| is_key(**c)).count();
    if start == 0 || line.get(start) != Some(&b'=') {
        return None;
    }
    Some(find(line, dictionary, clock, 2)?.finish(line))
}

/// Поля из любого места строки, если пар не меньше `least`.
pub fn find<'a>(
    line: &'a [u8],
    dictionary: &Dictionary,
    clock: &mut Clock,
    least: usize,
) -> Option<Builder<'a>> {
    let mut builder = Builder::new(None);
    let (found, _) = split(line, |name, value| {
        if let Some(alias) = dictionary.find(name) {
            builder.offer(alias, 0, value, clock);
        }
    });
    (found >= least).then_some(builder)
}

pub fn fields(line: &[u8], each: &mut Each) {
    split(line, |name, value| {
        each(&String::from_utf8_lossy(name), &value)
    });
}
