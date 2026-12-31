//! Records over time: bars of the chart and the heatmap. They are built from counters by second.

use crate::data::condition::Condition;
use crate::data::stats::{Second, Stats};
use crate::format::time::Zone;
use std::collections::BTreeMap;

const STEPS: [i64; 20] = [
    1,
    2,
    5,
    10,
    30,
    60,
    120,
    300,
    600,
    900,
    1800,
    3600,
    2 * 3600,
    3 * 3600,
    6 * 3600,
    12 * 3600,
    86_400,
    7 * 86_400,
    28 * 86_400,
    364 * 86_400,
];

pub fn step_name(step: i64) -> String {
    match step {
        0..60 => format!("{step} s"),
        60..3600 => format!("{} min", step / 60),
        3600..86_400 => format!("{} h", step / 3600),
        _ => format!("{} d", step / 86_400),
    }
}

#[derive(Default)]
pub struct Series {
    /// Width of a bar and the start of the first one, seconds UTC.
    pub step: i64,
    pub start: i64,
    pub values: Vec<Second>,
    /// How many seconds from the first shown record to the last; 0: there is no time.
    pub span: f64,
    /// Records with a far date (a wrong clock, the year 1970): the scale is not chosen by them.
    pub outside: u64,
}

/// The span where the records are concentrated and how many are left outside. No more than a tenth may be outside,
/// and an empty year must separate it.
fn bounds(stats: &Stats) -> (i64, i64, u64) {
    let (first, last) = (stats.first.div_euclid(1000), stats.last.div_euclid(1000));
    if last - first < 2 * 365 * 86_400 {
        return (first, last, 0);
    }
    let mut found: Vec<(i64, u64)> = stats
        .seconds
        .iter()
        .map(|(second, sum)| (*second, sum.count))
        .collect();
    found.sort_unstable();
    let total: u64 = found.iter().map(|f| f.1).sum();
    let mut part = &found[..];
    let mut outside = 0;
    let far = |pair: &[(i64, u64)]| pair[1].0 - pair[0].0 > 365 * 86_400;
    let sum = |part: &[(i64, u64)]| part.iter().map(|f| f.1).sum::<u64>();
    while let (Some(low), Some(high)) = (
        part.windows(2).position(far),
        part.windows(2).rposition(far),
    ) {
        let (before, after) = (sum(&part[..=low]), sum(&part[high + 1..]));
        if (outside + before) * 10 <= total {
            (part, outside) = (&part[low + 1..], outside + before);
        } else if (outside + after) * 10 <= total {
            (part, outside) = (&part[..=high], outside + after);
        } else {
            break;
        }
    }
    (
        part.first().map_or(first, |f| f.0),
        part.last().map_or(last, |f| f.0),
        outside,
    )
}

/// More bars are neither drawn nor scrolled.
const MOST: i64 = 20_000;

impl Series {
    /// `columns`: how many bars fit. `zoom` shifts the chosen scale finer or coarser.
    pub fn new(stats: &Stats, columns: usize, zoom: i32, zone: &mut Zone) -> Series {
        let Some(whole) = stats.span_seconds() else {
            return Series::default();
        };
        let (first, last, outside) = bounds(stats);
        let span = if outside == 0 {
            whole
        } else {
            ((last - first) as f64).max(1.0)
        };
        let auto = STEPS
            .iter()
            .position(|step| span as i64 / step < columns.max(1) as i64)
            .unwrap_or(STEPS.len() - 1) as i32;
        let least = STEPS
            .iter()
            .position(|step| span as i64 / step < MOST)
            .unwrap_or(STEPS.len() - 1) as i32;
        let step = STEPS[(auto + zoom).clamp(least, STEPS.len() as i32 - 1) as usize];
        // hours and days begin by local time
        let shift = zone.local(first) - first;
        let start = (first + shift).div_euclid(step) * step - shift;
        let mut values = vec![Second::default(); ((last - start) / step + 1) as usize];
        for (&second, sum) in &stats.seconds {
            if let Some(value) = usize::try_from((second - start).div_euclid(step))
                .ok()
                .and_then(|at| values.get_mut(at))
            {
                value.merge(sum);
            }
        }
        Series {
            step,
            start,
            values,
            span,
            outside,
        }
    }

    pub fn range(&self, index: usize) -> Condition {
        let from = self.start + index as i64 * self.step;
        Condition::Time(from * 1000, (from + self.step) * 1000)
    }

    pub fn index(&self, ms: i64) -> usize {
        ((ms.div_euclid(1000) - self.start) / self.step.max(1)).max(0) as usize
    }

    pub fn max(&self) -> u64 {
        self.values.iter().map(|v| v.count).max().unwrap_or(0)
    }

    pub fn min(&self) -> u64 {
        self.values.iter().map(|v| v.count).min().unwrap_or(0)
    }

    pub fn average(&self) -> f64 {
        self.values.iter().map(|v| v.count).sum::<u64>() as f64 / self.values.len().max(1) as f64
    }
}

/// Counters by local hours, days and weeks. Days and weeks without records are there too.
#[derive(Default)]
pub struct Heat {
    /// The local number of the day and its hours, from new to old.
    pub days: Vec<(i64, [Second; 24])>,
    /// Monday of the week.
    pub weeks: Vec<(i64, Second)>,
}

impl Heat {
    pub fn new(stats: &Stats, zone: &mut Zone) -> Heat {
        let mut days: BTreeMap<i64, [Second; 24]> = BTreeMap::new();
        for (&second, sum) in &stats.seconds {
            let local = zone.local(second);
            days.entry(local.div_euclid(86_400)).or_default()
                [(local.rem_euclid(86_400) / 3600) as usize]
                .merge(sum);
        }
        let (Some((&first, _)), Some((&last, _))) = (days.first_key_value(), days.last_key_value())
        else {
            return Heat::default();
        };
        // records with a wrong year must not produce a million empty days
        if last - first < 4000 {
            (first..=last).for_each(|day| {
                days.entry(day).or_default();
            });
        }
        let mut weeks: BTreeMap<i64, Second> = BTreeMap::new();
        for (day, hours) in &days {
            weeks.entry(monday(*day)).or_default().merge(&total(hours));
        }
        Heat {
            days: days.into_iter().rev().collect(),
            weeks: weeks.into_iter().rev().collect(),
        }
    }
}

pub fn total(hours: &[Second; 24]) -> Second {
    hours.iter().fold(Second::default(), |mut sum, hour| {
        sum.merge(hour);
        sum
    })
}

/// 1970-01-01 was a Thursday.
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

pub fn monday(day: i64) -> i64 {
    day - weekday(day) as i64
}

/// Year and number of the week by ISO: a week belongs to the year of its Thursday.
pub fn iso_week(monday: i64) -> (i64, i64) {
    use crate::format::time::{date, days};
    let (year, ..) = date(monday + 3);
    (year, (monday + 3 - days(year, 1, 1)) / 7 + 1)
}

pub fn day_name(day: i64) -> String {
    let (y, m, d) = crate::format::time::date(day);
    format!(
        "{y:04}-{m:02}-{d:02} {}",
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][weekday(day)]
    )
}

/// Local days and hours -> a span of time.
pub fn local_range(from: i64, to: i64, zone: &mut Zone) -> Condition {
    Condition::Time(zone.utc(from) * 1000, zone.utc(to) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::row::{Kind, Row};
    use crate::format::time::days;

    /// One record from 1970 does not stretch the chart over half a century.
    #[test]
    fn far_dates_do_not_stretch() {
        let mut stats = Stats::default();
        let start = days(2026, 12, 31) * 86_400_000;
        let times = (0..100)
            .map(|i| start + i * 1000)
            .chain([0, days(2099, 1, 1) * 86_400_000]);
        for (index, time) in times.enumerate() {
            let row = Row {
                time,
                ..Row::new(0, 0, Kind::Message)
            };
            stats.count([(index as u32, &row)]);
        }
        let series = Series::new(&stats, 120, 0, &mut Zone::new(jiff::tz::TimeZone::UTC));
        assert_eq!(
            (
                series.step,
                series.start * 1000,
                series.outside,
                series.values.iter().map(|v| v.count).sum::<u64>()
            ),
            (1, start, 2, 100)
        );
    }

    #[test]
    fn iso_weeks() {
        for ((y, m, d), want) in [
            ((2025, 12, 31), (2026, 1)),
            ((2026, 12, 31), (2026, 53)),
            ((2027, 1, 3), (2026, 53)),
            ((2027, 1, 4), (2027, 1)),
            ((2026, 3, 1), (2026, 9)),
            ((2026, 3, 2), (2026, 10)),
        ] {
            assert_eq!(iso_week(monday(days(y, m, d))), want, "{y}-{m}-{d}");
        }
        assert_eq!(weekday(days(2026, 12, 31)), 3);
    }
}
