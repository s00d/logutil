//! Time in logs: recognised by its look, not by a string given beforehand. The result: milliseconds since 1970, UTC.

use jiff::{Timestamp, civil, fmt::strtime::BrokenDownTime, tz::TimeZone};
use std::sync::Arc;

const DAY: i64 = 86_400;

/// Days since 1970-01-01 (the algorithm of Howard Hinnant).
pub fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

pub fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        yoe + era * 400 + (month <= 2) as i64,
        month,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

/// The zone of the machine. The offset is remembered for half an hour: changes happen only on its borders.
#[derive(Clone)]
pub struct Zone {
    zone: TimeZone,
    to_utc: (i64, i64),
    to_local: (i64, i64),
}

impl Zone {
    pub fn system() -> Self {
        Self::new(TimeZone::system())
    }

    pub fn new(zone: TimeZone) -> Self {
        Zone {
            zone,
            to_utc: (i64::MIN, 0),
            to_local: (i64::MIN, 0),
        }
    }

    /// Seconds UTC -> seconds by the local clock.
    pub fn local(&mut self, utc: i64) -> i64 {
        let half = utc.div_euclid(1800);
        if self.to_local.0 != half {
            let offset =
                Timestamp::from_second(utc).map_or(0, |t| self.zone.to_offset(t).seconds() as i64);
            self.to_local = (half, offset);
        }
        utc + self.to_local.1
    }

    /// Seconds by the local clock -> seconds UTC.
    pub fn utc(&mut self, local: i64) -> i64 {
        let half = local.div_euclid(1800);
        if self.to_utc.0 != half {
            let (y, m, d) = date(local.div_euclid(DAY));
            let s = local.rem_euclid(DAY);
            let offset = civil::DateTime::new(
                y as i16,
                m as i8,
                d as i8,
                (s / 3600) as i8,
                (s / 60 % 60) as i8,
                (s % 60) as i8,
                0,
            )
            .ok()
            .and_then(|dt| self.zone.to_timestamp(dt).ok())
            .map_or(0, |t| local - t.as_second());
            self.to_utc = (half, offset);
        }
        local - self.to_utc.1
    }
}

#[derive(Clone)]
pub struct Clock {
    zone: Zone,
    /// When the file was changed: the year (syslog) and the day (logs with only a clock) are taken from here.
    modified: i64,
    /// How the time is written in this format, if it is not clear by itself.
    custom: Option<Arc<str>>,
    last: Last,
}

/// The last time that was read: neighbour lines usually have the same one.
#[derive(Clone)]
struct Last {
    /// The text of the time and `AHEAD` characters after it: the parser looks no further.
    text: [u8; 48],
    len: usize,
    /// The line ended here.
    whole: bool,
    answer: (i64, usize),
}

const AHEAD: usize = 8;

impl Default for Last {
    fn default() -> Self {
        Last {
            text: [0; 48],
            len: 0,
            whole: true,
            answer: (0, 0),
        }
    }
}

fn digits(b: &[u8]) -> Option<i64> {
    let mut value = 0i64;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((c - b'0') as i64)?;
    }
    (!b.is_empty()).then_some(value)
}

fn at(b: &[u8], from: usize, len: usize) -> Option<i64> {
    digits(b.get(from..from + len)?)
}

fn month(b: &[u8]) -> Option<i64> {
    let name = [
        b.first()?.to_ascii_lowercase(),
        b.get(1)?.to_ascii_lowercase(),
        b.get(2)?.to_ascii_lowercase(),
    ];
    [
        b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov",
        b"dec",
    ]
    .iter()
    .position(|m| **m == name)
    .map(|m| m as i64 + 1)
}

fn valid(month: i64, day: i64) -> bool {
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Fractions of a second from `at`: milliseconds and where the digits ended.
fn fraction(b: &[u8], mut at: usize) -> (i64, usize) {
    let (mut ms, mut scale) = (0, 100);
    while let Some(c) = b.get(at).filter(|c| c.is_ascii_digit()) {
        ms += (c - b'0') as i64 * scale;
        scale /= 10;
        at += 1;
    }
    (ms, at)
}

/// `H:MM:SS` or `HH:MM:SS` with fractions of a second and AM/PM: milliseconds since midnight and how many bytes were
/// read.
fn time_of_day(b: &[u8]) -> Option<(i64, usize)> {
    let h = if b.get(1) == Some(&b':') { 1 } else { 2 };
    if b.get(h) != Some(&b':') || b.get(h + 3) != Some(&b':') {
        return None;
    }
    let (mut hour, minute, second) = (at(b, 0, h)?, at(b, h + 1, 2)?, at(b, h + 4, 2)?);
    let mut end = h + 6;
    if hour > 24 || minute > 59 || second > 60 || b.get(end).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut ms = 0;
    if matches!(b.get(end), Some(b'.' | b',')) && b.get(end + 1).is_some_and(|c| c.is_ascii_digit())
    {
        (ms, end) = fraction(b, end + 1);
    }
    if let (Some(b' '), Some(half @ (b'A' | b'P' | b'a' | b'p')), Some(b'M' | b'm')) =
        (b.get(end), b.get(end + 1), b.get(end + 2))
    {
        hour = hour % 12
            + if half.eq_ignore_ascii_case(&b'P') {
                12
            } else {
                0
            };
        end += 3;
    }
    Some(((hour * 3600 + minute * 60 + second) * 1000 + ms, end))
}

/// The zone right after the time: `Z`, `+0300`, ` +03:00`, ` UTC`. Returns the offset in seconds (if known) and the
/// length.
fn offset(b: &[u8]) -> (Option<i64>, usize) {
    let space = (b.first() == Some(&b' ')) as usize;
    let z = &b[space..];
    match z.first() {
        Some(b'Z') if !z.get(1).is_some_and(|c| c.is_ascii_alphanumeric()) => (Some(0), space + 1),
        Some(sign @ (b'+' | b'-')) => {
            let Some(hours) = at(z, 1, 2) else {
                return (None, 0);
            };
            let (minutes, len) = if z.get(3) == Some(&b':') {
                (at(z, 4, 2), 6)
            } else {
                (at(z, 3, 2), 5)
            };
            let (minutes, len) = minutes.map_or((0, 3), |m| (m, len));
            if z.get(len).is_some_and(|c| c.is_ascii_alphanumeric()) || hours > 15 {
                return (None, 0);
            }
            let seconds = hours * 3600 + minutes * 60;
            (
                Some(if *sign == b'-' { -seconds } else { seconds }),
                space + len,
            )
        }
        Some(b'U' | b'G') if z.starts_with(b"UTC") || z.starts_with(b"GMT") => (Some(0), space + 3),
        _ => (None, 0),
    }
}

impl Clock {
    pub fn new(zone: Zone, modified_ms: i64) -> Self {
        Clock {
            zone,
            modified: modified_ms.div_euclid(1000),
            custom: None,
            last: Last::default(),
        }
    }

    /// From here on the time is read as it is written in this format.
    pub fn follow(&mut self, format: Option<&Arc<str>>) {
        if self.custom.as_ref() != format {
            self.custom = format.cloned();
            self.last = Last::default();
        }
    }

    /// A field that is a time as a whole.
    pub fn parse(&mut self, b: &[u8]) -> Option<i64> {
        self.measure(b).map(|(time, _)| time)
    }

    /// The time at the beginning of a text and its length, whatever way it is written.
    pub fn measure(&mut self, b: &[u8]) -> Option<(i64, usize)> {
        if self.custom.is_some() {
            return self.parse_custom(b);
        }
        let last = &self.last;
        if last.len > 0
            && b.starts_with(&last.text[..last.len])
            && (!last.whole || b.len() == last.len)
        {
            return Some(last.answer);
        }
        let answer = self.parse_at(b)?;
        let len = b.len().min(answer.1 + AHEAD);
        if let Some(text) = self.last.text.get_mut(..len) {
            text.copy_from_slice(&b[..len]);
            (self.last.len, self.last.whole, self.last.answer) = (len, len == b.len(), answer);
        }
        Some(answer)
    }

    fn parse_custom(&mut self, b: &[u8]) -> Option<(i64, usize)> {
        // anything may follow, the time is not spoilt by it
        let text = std::str::from_utf8(b)
            .unwrap_or_else(|e| std::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or_default());
        let (parts, len) = BrokenDownTime::parse_prefix(self.custom.as_deref()?, text).ok()?;
        if let Ok(time) = parts.to_timestamp() {
            return Some((time.as_millisecond(), len));
        }
        let dt = parts.to_datetime().ok()?;
        let local = days(dt.year() as i64, dt.month() as i64, dt.day() as i64) * DAY
            + dt.hour() as i64 * 3600
            + dt.minute() as i64 * 60
            + dt.second() as i64;
        Some((self.zone.utc(local) * 1000 + dt.millisecond() as i64, len))
    }

    /// The day and the clock from different fields (W3C, IIS).
    pub fn join(&mut self, day: &[u8], clock: &[u8], utc: bool) -> Option<i64> {
        let (day, _) = self.day(day)?;
        let (ms, _) = time_of_day(clock)?;
        let local = day * DAY + ms.div_euclid(1000);
        Some(if utc { local } else { self.zone.utc(local) } * 1000 + ms % 1000)
    }

    fn finish(&mut self, day: i64, ms: i64, b: &[u8], end: usize) -> (i64, usize) {
        let local = day * DAY + ms / 1000;
        let (zone, len) = offset(&b[end.min(b.len())..]);
        let utc = match zone {
            Some(seconds) => local - seconds,
            None => self.zone.utc(local),
        };
        (utc * 1000 + ms % 1000, end + len)
    }

    /// The date at the beginning of `b`: the number of the day and the length.
    fn day(&self, b: &[u8]) -> Option<(i64, usize)> {
        match (b.get(2)?, b.get(4)?) {
            // 31/Dec/2026, 31-Dec-2026, 31 Dec 2026
            (b'/' | b'-' | b' ', _) if b.get(3)?.is_ascii_alphabetic() && b.get(6) == b.get(2) => {
                let (d, m, y) = (at(b, 0, 2)?, month(&b[3..])?, at(b, 7, 4)?);
                valid(m, d).then(|| (days(y, m, d), 11))
            }
            // 2026-12-31, 2026/12/31, 2026.12.31
            (_, b'-' | b'/' | b'.') if b.get(7) == b.get(4) => {
                let (y, m, d) = (at(b, 0, 4)?, at(b, 5, 2)?, at(b, 8, 2)?);
                (valid(m, d) && y > 1900).then(|| (days(y, m, d), 10))
            }
            // 12/31/2026, 1/2/2026: the month goes first, if that is possible
            _ => {
                let mut at = 0;
                let mut next = |stop: Option<u8>| {
                    let from = at;
                    while b.get(at).is_some_and(|c| c.is_ascii_digit()) {
                        at += 1;
                    }
                    let value = digits(&b[from..at]);
                    if let Some(stop) = stop {
                        if b.get(at) != Some(&stop) {
                            return None;
                        }
                        at += 1;
                    }
                    value.filter(|_| at - from <= 5)
                };
                let (a, c, y) = (next(Some(b'/'))?, next(Some(b'/'))?, next(None)?);
                let (m, d) = if a > 12 { (c, a) } else { (a, c) };
                (valid(m, d) && (1970..2200).contains(&y)).then(|| (days(y, m, d), at))
            }
        }
    }

    /// The time at the very beginning of `b`: the value and how many bytes it takes.
    pub fn parse_at(&mut self, b: &[u8]) -> Option<(i64, usize)> {
        let first = *b.first()?;
        if first.is_ascii_alphabetic() {
            return self.named(b);
        }
        if !first.is_ascii_digit() {
            return None;
        }
        if let Some((day, mut end)) = self.day(b) {
            match b.get(end) {
                Some(b' ' | b'T' | b't' | b':' | b'_') => end += 1,
                Some(b',') if b.get(end + 1) == Some(&b' ') => end += 2,
                _ => return None,
            }
            // gin: `2026/12/31 - 05:06:40`
            if b[end..].starts_with(b"- ") {
                end += 2;
            }
            while b.get(end) == Some(&b' ') {
                end += 1;
            }
            let (ms, len) = time_of_day(&b[end..])?;
            return Some(self.finish(day, ms, b, end + len));
        }
        if let Some((ms, len)) = time_of_day(b) {
            let day = self.zone.local(self.modified).div_euclid(DAY);
            return Some(self.finish(day, ms, b, len));
        }
        // the old general log of MySQL: `261231  5:06:32`
        if b.get(6) == Some(&b' ') && b[..6].iter().all(u8::is_ascii_digit) {
            let (y, m, d) = (at(b, 0, 2)?, at(b, 2, 2)?, at(b, 4, 2)?);
            let start = if b.get(7) == Some(&b' ') { 8 } else { 7 };
            let (ms, len) = time_of_day(&b[start..])?;
            return valid(m, d).then(|| self.finish(days(2000 + y, m, d), ms, b, start + len));
        }
        epoch(b)
    }

    /// `Dec 31 05:06:38`, `Thu Dec 31 05:07:14.963289 2026`, `Thu 2026-12-31 05:06:38 UTC`.
    fn named(&mut self, b: &[u8]) -> Option<(i64, usize)> {
        let mut start = 0;
        let mut m = month(b);
        if m.is_none() || b.get(3) != Some(&b' ') {
            let weekday = [b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat", b"Sun"]
                .iter()
                .any(|d| b.starts_with(*d));
            if !weekday {
                return None;
            }
            start = 3 + b[3..]
                .iter()
                .take_while(|c| matches!(c, b' ' | b','))
                .count();
            if b.get(start)?.is_ascii_digit() {
                return self
                    .parse_at(&b[start..])
                    .map(|(time, len)| (time, start + len));
            }
            m = month(&b[start..]);
        }
        let m = m?;
        let mut end = start + 4;
        if b.get(end) == Some(&b' ') {
            end += 1;
        }
        let width = if b.get(end + 1) == Some(&b' ') { 1 } else { 2 };
        let d = at(b, end, width)?;
        end += width + 1;
        let year_first = at(b, end, 4).filter(|_| b.get(end + 4) == Some(&b' '));
        if year_first.is_some() {
            end += 5;
        }
        let (ms, len) = time_of_day(b.get(end..)?)?;
        end += len;
        if !valid(m, d) {
            return None;
        }
        let year_last = at(b, end + 1, 4).filter(|y| {
            b.get(end) == Some(&b' ')
                && (1970..2200).contains(y)
                && !b.get(end + 5).is_some_and(|c| c.is_ascii_alphanumeric())
        });
        if let Some(year) = year_first.or(year_last) {
            let end = if year_first.is_none() { end + 5 } else { end };
            return Some(self.finish(days(year, m, d), ms, b, end));
        }
        Some(self.nearest(m, d, ms, b, end))
    }

    /// There is no year in the record: the nearest one with which it is not later than the change of the file.
    fn nearest(&mut self, m: i64, d: i64, ms: i64, b: &[u8], end: usize) -> (i64, usize) {
        let (year, ..) = date(self.zone.local(self.modified).div_euclid(DAY));
        let this = self.finish(days(year, m, d), ms, b, end);
        if this.0 / 1000 > self.modified + DAY {
            self.finish(days(year - 1, m, d), ms, b, end)
        } else {
            this
        }
    }

    /// The date of klog after the letter of the level: `1231 05:15:13.238000`.
    pub fn klog(&mut self, b: &[u8]) -> Option<(i64, usize)> {
        let (m, d) = (at(b, 0, 2)?, at(b, 2, 2)?);
        if b.get(4) != Some(&b' ') || !valid(m, d) {
            return None;
        }
        let (ms, len) = time_of_day(&b[5..])?;
        Some(self.nearest(m, d, ms, b, 5 + len))
    }
}

/// Seconds, milli-, micro- or nanoseconds since 1970: told apart by the number of digits.
fn epoch(b: &[u8]) -> Option<(i64, usize)> {
    let len = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if b.get(len)
        .is_some_and(|c| c.is_ascii_alphabetic() && !matches!(c, b'e' | b'E'))
    {
        return None;
    }
    let value = if len <= 19 {
        digits(&b[..len])?
    } else {
        return None;
    };
    match len {
        10 if b.get(len) == Some(&b'.') => {
            let (ms, end) = fraction(b, len + 1);
            Some((value * 1000 + ms, end))
        }
        10 => Some((value * 1000, len)),
        13 => Some((value, len)),
        16 => Some((value / 1000, len)),
        19 => Some((value / 1_000_000, len)),
        // 1.7987e9 and the like
        1 if b.get(1) == Some(&b'.') => {
            let seconds: f64 = std::str::from_utf8(b).ok()?.parse().ok()?;
            (seconds > 1e9 && seconds < 1e10).then_some(((seconds * 1000.0) as i64, b.len()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All ways to write one and the same moment give one number.
    #[test]
    fn one_moment_many_shapes() {
        let modified = days(2027, 1, 2) * DAY * 1000;
        let mut clock = Clock::new(Zone::new(TimeZone::UTC), modified);
        let expected = (days(2026, 12, 31) * DAY + 5 * 3600 + 6 * 60 + 7) * 1000;
        for text in [
            "31/Dec/2026:05:06:07 +0000",
            "31/Dec/2026:08:06:07 +0300",
            "30/Dec/2026:21:06:07 -0800",
            "31/Dec/2026:10:51:07 +0545",
            "31/Dec/2026 05:06:07",
            "2026-12-31T05:06:07Z",
            "2026-12-31T05:06:07.000000000Z",
            "2026-12-31 05:06:07,000",
            "2026/12/31 05:06:07",
            "2026/12/31 - 05:06:07",
            "2026.12.31 05:06:07.000000",
            "2026-12-31T08:06:07+03:00",
            "2026-12-31 08:06:07.000 +0300",
            "2026-12-31 05:06:07.000 UTC",
            "31-Dec-2026 05:06:07.000",
            "31 Dec 2026 05:06:07.000",
            "Dec 31 05:06:07",
            "Thu Dec 31 05:06:07.000000 2026",
            "Thu 2026-12-31 05:06:07 UTC",
            "12/31/2026, 5:06:07 AM",
            "261231  5:06:07",
            "1798693567",
            "1798693567.000",
            "1798693567000",
            "1798693567000000",
            "1798693567000000000",
            "Thu, 31 Dec 2026 05:06:07 GMT",
        ] {
            assert_eq!(clock.parse(text.as_bytes()), Some(expected), "{text}");
        }
        assert_eq!(
            clock.klog(b"1231 05:06:07.000000").map(|t| t.0),
            Some(expected)
        );
        for text in [
            "",
            "31",
            "2026-13-31 05:06:07",
            "10.77.1.1",
            "hello",
            "404",
            "2026-12-31",
            "99:99:99",
            "1.5",
            "Decade",
        ] {
            assert_eq!(clock.parse(text.as_bytes()), None, "{text}");
        }
    }

    #[test]
    fn zone_with_summer_time() {
        let mut zone = Zone::new(TimeZone::get("Europe/Berlin").unwrap());
        for utc in [days(2026, 1, 15) * DAY, days(2026, 7, 15) * DAY] {
            let local = zone.local(utc);
            assert_eq!(zone.utc(local), utc);
        }
        assert_eq!(
            zone.local(days(2026, 7, 15) * DAY) - days(2026, 7, 15) * DAY,
            7200
        );
    }

    #[test]
    fn custom_format() {
        let mut clock = Clock::new(Zone::new(TimeZone::UTC), 0);
        clock.follow(Some(&"%d.%m.%Y %H-%M-%S".into()));
        assert_eq!(clock.parse(b"31.12.2026 05-06-07"), Some(1_798_693_567_000));
    }
}
