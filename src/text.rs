//! Texts for the screen and the console: numbers, sizes, times, cutting by width.

use crate::format::meaning::{NO_DURATION, NO_SIZE, NO_TIME, micros};
use crate::format::time::{Zone, date};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// `1932183` -> `1,932,183`
pub fn number(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `1 record`, `2,000 records`.
pub fn count(value: u64, word: &str) -> String {
    format!(
        "{} {word}{}",
        number(value),
        if value == 1 { "" } else { "s" }
    )
}

/// Short, for labels of axes: `12.3K`.
pub fn short(value: u64) -> String {
    let scaled = |by: f64, unit: &str| {
        let v = value as f64 / by;
        if v < 10.0 {
            format!("{v:.1}{unit}")
        } else {
            format!("{v:.0}{unit}")
        }
    };
    match value {
        0..10_000 => value.to_string(),
        10_000..1_000_000 => scaled(1e3, "K"),
        1_000_000..1_000_000_000 => scaled(1e6, "M"),
        _ => scaled(1e9, "G"),
    }
}

pub fn size(bytes: u64) -> String {
    if bytes == NO_SIZE {
        return String::new();
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < 5 {
        value /= 1024.0;
        unit += 1;
    }
    let name = ["B", "KB", "MB", "GB", "TB", "PB"][unit];
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {name}")
    } else {
        format!("{value:.1} {name}")
    }
}

/// A duration from `Row` -> `850 us`, `12.3 ms`, `1.24 s`, `2h 05m 07s`.
pub fn duration(packed: u32) -> String {
    if packed == NO_DURATION {
        return String::new();
    }
    let micros = micros(packed);
    let seconds = micros / 1_000_000;
    match micros {
        0 => "0 ms".into(),
        1..1_000 => format!("{micros} us"),
        1_000..100_000 => format!("{:.1} ms", micros as f64 / 1e3),
        100_000..1_000_000 => format!("{:.0} ms", micros as f64 / 1e3),
        1_000_000..60_000_000 => format!("{:.2} s", micros as f64 / 1e6),
        60_000_000..3_600_000_000 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!(
            "{}h {:02}m {:02}s",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        ),
    }
}

pub fn percent(part: u64, whole: u64) -> String {
    if whole == 0 {
        return String::new();
    }
    let share = part as f64 * 100.0 / whole as f64;
    match share {
        0.0 => "0%".into(),
        s if s < 0.1 => "<0.1%".into(),
        s if s < 99.95 => format!("{s:.1}%"),
        _ => "100%".into(),
    }
}

/// A span in seconds: `45 s`, `12 min`, `5 h 20 min`, `12 d 4 h`.
pub fn span(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match s {
        0..120 => format!("{s} s"),
        120..7200 => format!("{} min", s / 60),
        7200..172_800 => format!("{} h {} min", s / 3600, s / 60 % 60),
        _ => format!("{} d {} h", s / 86_400, s / 3600 % 24),
    }
}

/// Local date and time for milliseconds UTC.
pub struct Moment {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub millis: i64,
}

pub fn moment(ms: i64, zone: &mut Zone) -> Moment {
    let local = zone.local(ms.div_euclid(1000));
    let (year, month, day) = date(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    Moment {
        year,
        month,
        day,
        hour: s / 3600,
        minute: s / 60 % 60,
        second: s % 60,
        millis: ms.rem_euclid(1000),
    }
}

pub fn date_time(ms: i64, zone: &mut Zone) -> String {
    if ms == NO_TIME || ms == i64::MAX {
        return String::new();
    }
    let m = moment(ms, zone);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        m.year, m.month, m.day, m.hour, m.minute, m.second
    )
}

/// Without the year: it is almost always the same.
pub fn short_time(ms: i64, zone: &mut Zone) -> String {
    date_time(ms, zone).get(5..).unwrap_or_default().to_string()
}

/// Bytes of a log -> what can be shown in one line of a terminal.
pub fn clean(value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value);
    if text.chars().any(|c| c.is_control() || is_invisible(c)) {
        text.chars()
            .filter(|c| !is_invisible(*c))
            .map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                c if c.is_control() => '·',
                c => c,
            })
            .collect()
    } else {
        text.into_owned()
    }
}

/// Characters that change the direction of writing break the neighbour columns.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// An address for reading: `%D1%87` -> `ч`, if it is correct UTF-8.
pub fn url(value: &[u8]) -> String {
    if memchr::memchr(b'%', value).is_some() {
        let mut out = Vec::with_capacity(value.len());
        crate::format::percent_decode(value, &mut out);
        // spaces and control characters stay encoded: otherwise the address is read wrongly
        if std::str::from_utf8(&out).is_ok_and(|t| !t.chars().any(|c| c.is_control() || c == ' ')) {
            return clean(&out);
        }
    }
    clean(value)
}

pub fn width(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.width()
    }
}

/// The beginning of a text not wider than `limit`.
pub fn cut_end(text: &str, limit: usize) -> Cow<'_, str> {
    if width(text) <= limit {
        return Cow::Borrowed(text);
    }
    if limit == 0 {
        return Cow::Borrowed("");
    }
    Cow::Owned(format!("{}…", prefix(text, limit - 1)))
}

/// The beginning and the end of a text: both matter in addresses.
pub fn cut_middle(text: &str, limit: usize) -> Cow<'_, str> {
    if width(text) <= limit {
        return Cow::Borrowed(text);
    }
    if limit < 8 {
        return cut_end(text, limit);
    }
    let tail = (limit - 1) / 3;
    let head = prefix(text, limit - 1 - tail);
    let mut start = text.len();
    let mut used = 0;
    for (at, grapheme) in text.grapheme_indices(true).rev() {
        used += width(grapheme);
        if used > tail {
            break;
        }
        start = at;
    }
    Cow::Owned(format!("{head}…{}", &text[start.max(head.len())..]))
}

fn prefix(text: &str, limit: usize) -> &str {
    let mut used = 0;
    for (at, grapheme) in text.grapheme_indices(true) {
        used += width(grapheme);
        if used > limit {
            return &text[..at];
        }
    }
    text
}

/// Divides a long line into lines of the screen, at spaces if there are any nearby.
pub fn wrap(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let limit = limit.max(1);
    for line in text.lines() {
        let mut rest = line;
        loop {
            // the width of the whole rest is not needed: a line may take megabytes
            let mut head = prefix(rest, limit);
            if head.len() == rest.len() {
                out.push(rest.to_string());
                break;
            }
            if head.is_empty() {
                // a character is wider than the line
                head = rest.graphemes(true).next().unwrap_or(rest);
            }
            let end = head
                .rfind(' ')
                .filter(|at| at * 3 > head.len() * 2)
                .map_or(head.len(), |at| at + 1);
            out.push(rest[..end].to_string());
            rest = &rest[end..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        assert_eq!(number(1_932_183), "1,932,183");
        assert_eq!((number(0), number(999)), ("0".into(), "999".into()));
        assert_eq!(
            (size(0), size(1536), size(5 << 30)),
            ("0 B".into(), "1.5 KB".into(), "5.0 GB".into())
        );
        assert_eq!(
            (duration(850), duration(12_345), duration(1_240_000)),
            ("850 us".into(), "12.3 ms".into(), "1.24 s".into())
        );
        assert_eq!(
            (
                duration(crate::format::meaning::pack(7_507_000_000)),
                count(1, "record"),
                count(0, "record")
            ),
            ("2h 05m 07s".into(), "1 record".into(), "0 records".into())
        );
        assert_eq!(
            (
                percent(0, 5),
                percent(1, 100_000),
                percent(1, 8),
                percent(5, 5)
            ),
            ("0%".into(), "<0.1%".into(), "12.5%".into(), "100%".into())
        );
    }

    /// Cutting never gives a text wider than asked and never cuts a letter.
    #[test]
    fn cutting() {
        for text in [
            "/catalog/items/12345/reviews",
            "/товары/чай/зелёный/листовой",
            "日本語のログファイル",
            "👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦",
            "e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}",
        ] {
            for limit in 0..40 {
                assert!(width(&cut_middle(text, limit)) <= limit, "{text} {limit}");
                assert!(width(&cut_end(text, limit)) <= limit, "{text} {limit}");
                assert_eq!(wrap(text, limit).concat(), text);
            }
        }
        assert_eq!(
            cut_middle("/catalog/items/12345/reviews", 16),
            "/catalog/i…views"
        );
        assert_eq!(url("/%D1%87%D0%B0%D0%B9".as_bytes()), "/чай");
        assert_eq!(clean(b"a\tb\x1b[31mc\xff"), "a b·[31mc\u{fffd}");
    }
}
