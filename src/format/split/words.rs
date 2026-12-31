//! A line of an unknown kind by words: words, values in quotes and brackets, `name=value` pairs, columns. A value
//! without a name gets a number: `field 7`.

use crate::format::{Each, unescape};

/// Words are not told apart any further: their places are remembered as bits.
pub const WORDS: usize = 64;

/// A word, a value in quotes or brackets, a column between `|` or tabs.
#[derive(Clone, Copy)]
pub struct Word<'a> {
    pub text: &'a [u8],
    /// `rt=0.1`, `agent: "..."`
    pub name: &'a [u8],
    pub at: usize,
    pub bare: bool,
}

fn in_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
}

/// The closing quote: a separator follows it. If there is none nearby, then the first one not escaped.
fn closing(line: &[u8], from: usize) -> Option<usize> {
    let escaped = |at: usize| {
        line[from..at]
            .iter()
            .rev()
            .take_while(|c| **c == b'\\')
            .count()
            % 2
            == 1
    };
    let mut first = None;
    for at in memchr::memchr_iter(b'"', &line[from..])
        .map(|at| from + at)
        .filter(|at| !escaped(*at))
        .take(32)
    {
        if line
            .get(at + 1)
            .is_none_or(|c| matches!(c, b' ' | b'\t' | b'|' | b',' | b':' | b']' | b')'))
        {
            return Some(at);
        }
        first = first.or(Some(at));
    }
    first
}

pub fn split(line: &[u8]) -> Vec<Word<'_>> {
    let mut found = Vec::with_capacity(24);
    if let Some(separator) = (*b"\t|")
        .into_iter()
        .find(|s| memchr::memchr_iter(*s, line).take(3).count() == 3)
    {
        let mut from = 0;
        for column in line.split(|c| *c == separator).take(WORDS) {
            let start = from + column.iter().take_while(|c| **c == b' ').count();
            let text = column.trim_ascii();
            let inside = text.strip_prefix(b"\"").and_then(|t| t.strip_suffix(b"\""));
            found.push(Word {
                text: inside.unwrap_or(text),
                name: b"",
                at: start + inside.is_some() as usize,
                bare: false,
            });
            from += column.len() + 1;
        }
        return found;
    }
    let mut at = 0;
    let mut name: &[u8] = b"";
    while found.len() < WORDS {
        at += line[at..]
            .iter()
            .take_while(|c| matches!(c, b' ' | b'\t' | b'|'))
            .count();
        if at >= line.len() {
            break;
        }
        let mut from = at;
        let len = line[at..].iter().take_while(|c| in_name(**c)).count();
        if line.get(at + len) == Some(&b'=') && line[at].is_ascii_alphabetic() {
            name = &line[at..at + len];
            from = at + len + 1;
        }
        let close = match line.get(from) {
            Some(b'"') => closing(line, from + 1),
            Some(b'[') if name.is_empty() => {
                memchr::memchr(b']', &line[from..]).map(|len| from + len)
            }
            _ => None,
        };
        if let Some(end) = close {
            found.push(Word {
                text: &line[from + 1..end],
                name: std::mem::take(&mut name),
                at: from + 1,
                bare: false,
            });
            at = end + 1;
            at += line[at..]
                .iter()
                .take_while(|c| matches!(c, b':' | b',' | b']' | b')'))
                .count();
            continue;
        }
        let word_end = |from: usize| {
            line[from..]
                .iter()
                .position(|c| matches!(c, b' ' | b'\t'))
                .map_or(line.len(), |len| from + len)
        };
        let in_list = |at: usize| {
            line.get(at)
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'u'))
        };
        let mut end = word_end(from);
        // a list of upstreams: `10.0.0.1:80, 10.0.0.2:80 : 10.0.0.3:80`
        while in_list(from) {
            let next = if line[end..].starts_with(b" : ") {
                end + 3
            } else if line[from..end].ends_with(b",") {
                end + 1
            } else {
                break;
            };
            if !in_list(next) {
                break;
            }
            end = word_end(next);
        }
        let text = &line[from..end];
        at = end;
        if let Some(label) = text.strip_suffix(b":").filter(|l| {
            name.is_empty()
                && l.first().is_some_and(u8::is_ascii_alphabetic)
                && l.iter().all(|c| in_name(*c))
        }) {
            name = label;
            continue;
        }
        found.push(Word {
            text: text.strip_suffix(b",").unwrap_or(text),
            name: std::mem::take(&mut name),
            at: from,
            bare: true,
        });
    }
    found
}

/// An ordinary word: so there is text beside it, not columns.
pub fn is_prose(word: &Word) -> bool {
    word.bare
        && word
            .text
            .iter()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, b'.' | b'!' | b';'))
        && word.text.iter().any(u8::is_ascii_lowercase)
        && !matches!(word.text, b"http" | b"https")
}

pub fn is_integer(text: &[u8]) -> bool {
    !text.is_empty() && text.iter().all(u8::is_ascii_digit)
}

/// `Mozilla/5.0 (...)`, `curl/8.0`
pub fn is_agent(text: &[u8]) -> bool {
    let slash = memchr::memchr(b'/', text).unwrap_or(0);
    text.first().is_some_and(u8::is_ascii_alphabetic)
        && (1..60).contains(&slash)
        && text.get(slash + 1).is_some_and(u8::is_ascii_digit)
        && !text.starts_with(b"HTTP/")
        && !text[..slash].contains(&b'=')
}

/// The same for the tail of a line after `from`: the known format has ended and the line has not.
pub fn tail(line: &[u8], from: usize, each: &mut Each) {
    rest(&split(line), |_, word| word.at < from, each);
}

pub fn rest(words: &[Word], known: impl Fn(usize, &Word) -> bool, each: &mut Each) {
    for (at, word) in words.iter().enumerate() {
        if known(at, word)
            || word.text.iter().all(u8::is_ascii_punctuation)
            || word.name.is_empty() && is_prose(word)
        {
            continue;
        }
        let name = if word.name.is_empty() {
            format!("field {}", at + 1)
        } else {
            String::from_utf8_lossy(word.name).into_owned()
        };
        each(&name, &unescape(word.text));
    }
}

/// The tail begins with a whole number: then the number before it differs in nothing from its neighbour.
pub fn starts_with_integer(rest: &[u8]) -> bool {
    is_integer(
        rest.trim_ascii_start()
            .split(|c| *c == b' ')
            .next()
            .unwrap_or_default(),
    )
}
