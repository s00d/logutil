//! Blocks of separate numbers: a summary of a group of records and the response time.

use super::series::Series;
use super::table::{Cell, Tone};
use crate::data::row::Column;
use crate::data::stats::Stats;
use crate::format::meaning::{LEVELS, NO_TIME};
use crate::format::time::Zone;
use crate::text::{count, date_time, duration, number, percent, short_time, size};

/// The log in one line: the header on the screen and the title when printing.
pub fn head(stats: &Stats, messages: bool) -> Vec<Cell> {
    let mut facts = vec![Cell::new(
        if messages {
            count(stats.records(), "record")
        } else {
            count(stats.requests, "request")
        },
        Tone::Accent,
    )];
    if stats.unparsed > 0 {
        facts.push(Cell::new(
            format!("{} unrecognised", number(stats.unparsed)),
            Tone::Warn,
        ));
    }
    if stats.with_status > 0 || messages {
        facts.push(Cell::new(
            format!("{} errors", percent(stats.errors(), stats.records().max(1))),
            Tone::errors(stats.errors(), stats.records()),
        ));
    }
    let named: &[(Column, &str)] = if messages {
        &[(Column::Source, "source")]
    } else {
        &[(Column::Client, "client"), (Column::Url, "URL")]
    };
    facts.extend(
        named
            .iter()
            .map(|(column, name)| Cell::new(count(stats[*column].unique(), name), Tone::Text)),
    );
    facts
}

/// Three lines about a group of records: how many, when, with what outcome.
pub fn summary(stats: &Stats, zone: &mut Zone) -> Vec<Vec<Cell>> {
    let whole = stats.records();
    if whole == 0 {
        return Vec::new();
    }
    let messages = stats.messages > stats.requests;
    let cell = |text: String, tone| Cell::new(text, tone);
    let mut lines = vec![vec![cell(
        count(whole, if messages { "record" } else { "request" }),
        Tone::Accent,
    )]];
    if stats.with_status > 0 || messages {
        let errors = stats.errors();
        lines[0].push(cell(
            format!("{} errors", percent(errors, whole)),
            Tone::errors(errors, whole),
        ));
    }
    if stats.sizes > 0 {
        lines[0].push(cell(format!("{} sent", size(stats.bytes)), Tone::Text));
    }
    if let Some(average) = stats.durations.average() {
        lines[0].push(cell(format!("{} average", duration(average)), Tone::Text));
    }
    if stats.last != NO_TIME {
        lines.push(vec![cell(
            format!(
                "from {} to {}",
                date_time(stats.first, zone),
                short_time(stats.last, zone)
            ),
            Tone::Text,
        )]);
    }
    let mut codes: Vec<(u64, u16)> = (100..1000u16)
        .map(|code| (stats.statuses[code as usize], code))
        .filter(|(count, _)| *count > 0)
        .collect();
    codes.sort_unstable_by_key(|(count, code)| (std::cmp::Reverse(*count), *code));
    let codes = codes
        .into_iter()
        .take(8)
        .map(|(count, code)| cell(format!("{code} ×{}", number(count)), Tone::status(code)));
    let levels = LEVELS
        .iter()
        .zip(stats.levels)
        .enumerate()
        .skip(1)
        .rev()
        .filter(|(_, (_, count))| *count > 0);
    lines.push(
        codes
            .chain(levels.map(|(level, ((_, name), count))| {
                cell(
                    format!("{name} ×{}", number(count)),
                    Tone::level(level as u8),
                )
            }))
            .collect(),
    );
    lines
}

/// Response time and load: a name and a value. What the log does not have is named, not shown as zero.
pub fn numbers(stats: &Stats, series: &Series) -> Vec<(&'static str, Cell)> {
    let times = &stats.durations;
    let known = |value: Option<u32>, tone| Cell::new(value.map_or("—".to_string(), duration), tone);
    let extreme = |value: u32| (times.count > 0).then_some(value);
    let rate = (series.span > 0.0)
        .then(|| (stats.records() - series.outside.min(stats.records())) as f64 / series.span);
    let rate = rate.map_or("—".into(), |rate| {
        if rate < 10.0 {
            format!("{rate:.2}/s")
        } else {
            format!("{}/s", number(rate.round() as u64))
        }
    });
    vec![
        ("Average", known(times.average(), Tone::Text)),
        ("Median", known(times.percentile(0.5), Tone::Text)),
        ("p90", known(times.percentile(0.9), Tone::Text)),
        ("p95", known(times.percentile(0.95), Tone::Text)),
        ("p99", known(times.percentile(0.99), Tone::Warn)),
        ("Slowest", known(extreme(times.max), Tone::Bad)),
        ("Fastest", known(extreme(times.min), Tone::Text)),
        (
            "Over 1 s",
            Cell::new(
                if times.count > 0 {
                    number(times.slow)
                } else {
                    "—".into()
                },
                if times.slow > 0 {
                    Tone::Warn
                } else {
                    Tone::Text
                },
            ),
        ),
        (
            if stats.messages > stats.requests {
                "Records"
            } else {
                "Requests"
            },
            Cell::new(rate, Tone::Text),
        ),
        (
            "Traffic",
            Cell::new(
                if stats.sizes > 0 {
                    size(stats.bytes)
                } else {
                    "—".into()
                },
                Tone::Text,
            ),
        ),
    ]
}
