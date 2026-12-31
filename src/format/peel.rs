//! Envelopes that Docker, Kubernetes and syslog put on other programs' lines.

use super::meaning::{Level, NO_TIME, level, number};
use super::time::Clock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wrap {
    /// `{"log":"...\n","stream":"stdout","time":"..."}`
    DockerJson,
    /// `docker logs -t`: a time with nine digits and a space.
    DockerTime,
    /// `web-1  | ...`
    Compose,
    /// containerd: `<time> stdout F ...`
    Kubernetes,
    /// RFC 3164, RFC 5424, logs of rsyslog and journalctl, the Heroku router.
    Syslog,
}

pub struct Outer<'a> {
    pub text: &'a [u8],
    pub time: i64,
    pub source: &'a [u8],
    pub level: Level,
    /// The rest of what is written on the envelope: output stream, machine, process number.
    pub more: [(&'static str, &'a [u8]); 4],
}

const NOTHING: [(&str, &[u8]); 4] = [("", b""); 4];

const LOG: &[u8] = b"{\"log\":\"";
const TAIL: &[u8] = b"\",\"";

fn word(line: &[u8]) -> &[u8] {
    &line[..memchr::memchr(b' ', line).unwrap_or(line.len())]
}

impl Wrap {
    pub const ALL: [Wrap; 5] = [
        Wrap::DockerJson,
        Wrap::Kubernetes,
        Wrap::DockerTime,
        Wrap::Compose,
        Wrap::Syslog,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Wrap::DockerJson | Wrap::DockerTime => "docker",
            Wrap::Compose => "compose",
            Wrap::Kubernetes => "kubernetes",
            Wrap::Syslog => "syslog",
        }
    }

    pub fn open<'a>(
        self,
        line: &'a [u8],
        buffer: &'a mut Vec<u8>,
        clock: &mut Clock,
    ) -> Option<Outer<'a>> {
        let plain = |text, time, source, more: [(&'static str, &'a [u8]); 2]| {
            Some(Outer {
                text,
                time,
                source,
                level: Level::None,
                more: [more[0], more[1], ("", b""), ("", b"")],
            })
        };
        let none = [("", &b""[..]); 2];
        match self {
            Wrap::DockerJson => {
                let end = docker_end(line, 0)?;
                let tail = &line[end..];
                let from = memchr::memmem::find(tail, b"\"time\":\"")? + 8;
                let to = from + memchr::memchr(b'"', &tail[from..])?;
                buffer.clear();
                buffer.extend_from_slice(&super::unescape(&line[LOG.len()..end]));
                while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                    buffer.pop();
                }
                // the other fields are ordinary JSON, see `Reader::fields`
                plain(buffer, clock.parse_at(&tail[from..to])?.0, b"", none)
            }
            Wrap::DockerTime => {
                let stamp = nanos(line)?;
                plain(
                    line.get(stamp.len() + 1..).unwrap_or_default(),
                    clock.parse_at(stamp)?.0,
                    b"",
                    [("time", stamp), ("", b"")],
                )
            }
            Wrap::Kubernetes => {
                let stamp = word(line);
                if stamp.get(10) != Some(&b'T') {
                    return None;
                }
                let rest = line.get(stamp.len() + 1..)?;
                if !(rest.starts_with(b"stdout ") || rest.starts_with(b"stderr "))
                    || !matches!(rest.get(7), Some(b'F' | b'P'))
                    || !matches!(rest.get(8), Some(b' ') | None)
                {
                    return None;
                }
                plain(
                    rest.get(9..).unwrap_or_default(),
                    clock.parse_at(stamp)?.0,
                    b"",
                    [("time", stamp), ("stream", &rest[..6])],
                )
            }
            Wrap::Compose => {
                let bar = memchr::memchr(b'|', &line[..line.len().min(80)])?;
                let name = line[..bar].trim_ascii_end();
                if name.len() == bar
                    || !name.iter().any(u8::is_ascii_alphabetic)
                    || !name
                        .iter()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
                {
                    return None;
                }
                plain(
                    line.get(bar + 2..).unwrap_or_default(),
                    NO_TIME,
                    name,
                    [("container", name), ("", b"")],
                )
            }
            Wrap::Syslog => syslog(line, clock),
        }
    }

    /// Whether this envelope cuts long lines into pieces.
    pub fn cuts(self) -> bool {
        matches!(self, Wrap::DockerJson | Wrap::Kubernetes)
    }

    /// Docker cuts long lines by 16 KB: all pieces but the last have no line feed.
    pub fn is_partial(self, line: &[u8]) -> bool {
        match self {
            Wrap::DockerJson => {
                docker_end(line, 0).is_some_and(|end| !line[..end].ends_with(b"\\n"))
            }
            Wrap::Kubernetes => {
                let rest = line.get(word(line).len() + 1..).unwrap_or_default();
                rest.get(7) == Some(&b'P') && rest.get(8) == Some(&b' ')
            }
            _ => false,
        }
    }

    /// Adds the next piece of a record to this one. `from` is the answer of the previous call (0 at first): what was
    /// read is not looked at again.
    pub fn join(self, whole: &mut Vec<u8>, line: &[u8], from: usize) -> usize {
        match self {
            Wrap::DockerJson => {
                let (Some(end), Some(_)) = (docker_end(whole, from), docker_end(line, 0)) else {
                    return from;
                };
                whole.truncate(end);
                whole.extend_from_slice(&line[LOG.len()..]);
                end
            }
            _ => {
                whole.extend_from_slice(line.get(word(line).len() + 10..).unwrap_or_default());
                0
            }
        }
    }
}

/// Where the value of `log` ends; before `from` its end is certainly not there.
fn docker_end(line: &[u8], from: usize) -> Option<usize> {
    let from = from.max(LOG.len());
    if !line.starts_with(LOG) {
        return None;
    }
    memchr::memmem::find_iter(&line[from..], TAIL)
        .map(|at| from + at)
        .find(|&at| {
            line[LOG.len()..at]
                .iter()
                .rev()
                .take_while(|c| **c == b'\\')
                .count()
                % 2
                == 0
        })
}

fn nanos(line: &[u8]) -> Option<&[u8]> {
    let stamp = word(line);
    (stamp.get(10) == Some(&b'T')
        && stamp.get(19) == Some(&b'.')
        && stamp.len() >= 30
        && stamp[20..29].iter().all(u8::is_ascii_digit))
    .then_some(stamp)
}

/// The severity from `<number>`: the lower three bits.
fn severity(priority: u64) -> Level {
    match priority & 7 {
        0..=2 => Level::Fatal,
        3 => Level::Error,
        4 => Level::Warn,
        5 => Level::Notice,
        6 => Level::Info,
        _ => Level::Debug,
    }
}

fn syslog<'a>(line: &'a [u8], clock: &mut Clock) -> Option<Outer<'a>> {
    let mut rest = line;
    let mut level = Level::None;
    if line.first() == Some(&b'<') {
        let end = memchr::memchr(b'>', &line[..line.len().min(5)])?;
        level = severity(number(&line[1..end])?);
        rest = &line[end + 1..];
        if let Some(modern) = rest.strip_prefix(b"1 ") {
            return rfc5424(modern, level, clock);
        }
    }
    let first = *rest.first()?;
    if !(first.is_ascii_alphabetic() || rest.get(10) == Some(&b'T')) {
        return None;
    }
    let started = rest;
    let Some((time, len)) = clock.parse_at(rest) else {
        // systemd: only the severity and the text
        return (level != Level::None).then_some(Outer {
            text: rest,
            time: NO_TIME,
            source: b"",
            level,
            more: NOTHING,
        });
    };
    let rest = rest.get(len..)?.strip_prefix(b" ")?;
    let first = word(rest);
    // without the name of the machine: `app[router]:`, `dnsmasq[7]:`
    let (host, tag, text) = if first.ends_with(b"]:") && first[0] != b'[' {
        (&first[..0], first, &rest[first.len()..])
    } else {
        let host = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b':');
        if first.is_empty()
            || !first.iter().all(host)
            || first.ends_with(b":")
            || self::level(first).is_some()
        {
            return None;
        }
        let rest = rest.get(first.len() + 1..)?;
        let tag = word(rest);
        // `CRON[12]:`, `kernel:`, an empty name `:`; the body may follow at once
        if !tag.ends_with(b":") || tag.len() > 80 || tag[0] == b'[' {
            return None;
        }
        (first, tag, &rest[tag.len()..])
    };
    let name = &tag[..tag.len() - 1];
    let (name, pid) = name.split_at(memchr::memchr(b'[', name).unwrap_or(name.len()));
    let pid = pid
        .strip_prefix(b"[")
        .and_then(|p| p.strip_suffix(b"]"))
        .unwrap_or_default();
    let more = [
        ("time", &started[..len]),
        ("hostname", host),
        ("program", name),
        ("pid", pid),
    ];
    Some(Outer {
        text: text.strip_prefix(b" ").unwrap_or(text),
        time,
        source: name,
        level,
        more,
    })
}

/// `<pri>1 time machine program pid msgid [data] text`
fn rfc5424<'a>(line: &'a [u8], level: Level, clock: &mut Clock) -> Option<Outer<'a>> {
    let mut at = 0;
    let mut parts = [&line[..0]; 5];
    for part in &mut parts {
        let value = word(line.get(at..)?);
        at += value.len() + 1;
        *part = value;
    }
    let mut rest = line.get(at..)?;
    let (from, whole) = (at, line);
    if rest.first() == Some(&b'[') {
        // structured data: `[id a="b\"]"][id2 ...]`
        let (mut quoted, mut end) = (false, 0);
        while let Some(&c) = rest.get(end) {
            match c {
                b'\\' if quoted => end += 1,
                b'"' => quoted = !quoted,
                b']' if !quoted && rest.get(end + 1) != Some(&b'[') => break,
                _ => {}
            }
            end += 1;
        }
        rest = rest.get(end + 1..).unwrap_or_default();
    } else {
        rest = rest.strip_prefix(b"-")?;
    }
    let data = &whole[from..whole.len() - rest.len()];
    let rest = rest.strip_prefix(b" ").unwrap_or(rest);
    // rsyslog leaves the space that stood after the name of the program
    let rest = rest.strip_prefix(b" ").unwrap_or(rest);
    let rest = rest.strip_prefix(b"\xef\xbb\xbf").unwrap_or(rest);
    let source = if parts[2] == b"-" {
        &parts[2][..0]
    } else {
        parts[2]
    };
    Some(Outer {
        text: rest,
        time: clock.parse_at(parts[0]).map_or(NO_TIME, |t| t.0),
        source,
        level,
        more: [
            ("hostname", parts[1]),
            ("pid", parts[3]),
            ("msgid", parts[4]),
            ("data", data),
        ],
    })
}

/// Removes control sequences `ESC [ ... letter`.
pub fn strip_ansi<'a>(line: &[u8], buffer: &'a mut Vec<u8>) -> &'a [u8] {
    buffer.clear();
    let mut at = 0;
    while let Some(esc) = memchr::memchr(0x1b, &line[at..]) {
        buffer.extend_from_slice(&line[at..at + esc]);
        at += esc + 1;
        if line.get(at) == Some(&b'[') {
            at += 1
                + line[at + 1..]
                    .iter()
                    .take_while(|c| !c.is_ascii_alphabetic())
                    .count()
                + 1;
        }
        at = at.min(line.len());
    }
    buffer.extend_from_slice(&line[at..]);
    buffer
}

#[cfg(test)]
mod tests {
    use super::super::time::Zone;
    use super::*;

    fn open(wrap: Wrap, line: &str) -> Option<(String, bool, String)> {
        let mut clock = Clock::new(Zone::new(jiff::tz::TimeZone::UTC), 1_798_693_600_000);
        let mut buffer = Vec::new();
        let outer = wrap.open(line.as_bytes(), &mut buffer, &mut clock)?;
        Some((
            String::from_utf8_lossy(outer.text).into(),
            outer.time != NO_TIME,
            String::from_utf8_lossy(outer.source).into(),
        ))
    }

    #[test]
    fn envelopes() {
        let text = "say \"hi\"";
        for (wrap, line, source) in [
            (
                Wrap::DockerJson,
                r#"{"log":"say \"hi\"\n","stream":"stdout","time":"2026-12-31T05:06:39.479853677Z"}"#,
                "",
            ),
            (
                Wrap::DockerTime,
                r#"2026-12-31T05:06:39.479853677Z say "hi""#,
                "",
            ),
            (
                Wrap::Kubernetes,
                r#"2026-12-31T05:06:39.479853677Z stderr F say "hi""#,
                "",
            ),
            (
                Wrap::Syslog,
                r#"<13>Dec 31 05:06:38 web01 cron[7]: say "hi""#,
                "cron",
            ),
            (
                Wrap::Syslog,
                r#"2026-12-31T05:06:38.104756+00:00 web01 nginx: say "hi""#,
                "nginx",
            ),
            (
                Wrap::Syslog,
                r#"<165>1 2026-12-31T05:06:38.1Z web01 app 7 ID1 [a@1 k="v \"]\" "][b c="d"] say "hi""#,
                "app",
            ),
            (
                Wrap::Syslog,
                r#"2026-12-31T05:06:38+00:00 heroku[router]: say "hi""#,
                "heroku",
            ),
        ] {
            assert_eq!(
                open(wrap, line),
                Some((text.into(), true, source.into())),
                "{line}"
            );
        }
        assert_eq!(
            open(Wrap::Compose, "web-1  | say \"hi\""),
            Some((text.into(), false, "web-1".into()))
        );
        for line in [
            "2026-12-31T05:06:38Z ERROR shop: failed",
            "2026-12-31T05:06:38Z INFO shop",
            "Dec 31 05:06:38 plain words here",
            "hello",
        ] {
            assert_eq!(open(Wrap::Syslog, line), None, "{line}");
        }
    }
}
