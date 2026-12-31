//! A chunk of the file -> records with their own numbers of strings and their own counters. Runs in worker threads.

use super::names::Names;
use super::row::{Column, Kind, Row};
use super::stats::Stats;
use crate::checks::Checks;
use crate::format::meaning::{Record, method_id};
use crate::format::{Parsed, Reader, Scratch, line_at, split::pairs, split_target, time::Clock};
use std::sync::Arc;

#[derive(Default)]
pub struct Batch {
    /// Lines at the very beginning that may continue a record of the previous batch.
    pub orphans: Vec<Row>,
    pub rows: Vec<Row>,
    pub names: Names,
    pub stats: Stats,
    /// How many bytes of the file are read here.
    pub bytes: u64,
}

pub struct Parser {
    reader: Arc<Reader>,
    checks: Arc<Checks>,
    clock: Clock,
    scratch: Scratch,
    decoded: Vec<u8>,
    template: Vec<u8>,
}

impl Parser {
    pub fn new(reader: Arc<Reader>, checks: Arc<Checks>, clock: Clock) -> Self {
        Parser {
            reader,
            checks,
            clock,
            scratch: Scratch::default(),
            decoded: Vec::new(),
            template: Vec::new(),
        }
    }

    /// `data` is whole lines, `base` is the offset of the first one.
    pub fn parse(&mut self, data: &[u8], base: u64) -> Batch {
        let mut batch = Batch {
            bytes: data.len() as u64,
            ..Batch::default()
        };
        let mut known = Known::default();
        let mut at = 0;
        let long = self.reader.is_long();
        // at the beginning of the file, while there has been no record with a time
        let mut early = base == 0;
        while at < data.len() {
            let from = at;
            let (line, next) = line_at(data, at);
            let mut to = from + line.len();
            at = next;
            if long {
                (to, at) = self.reader.whole(data, from, &mut self.clock);
            }
            let (offset, len) = (base + from as u64, to - from);
            let line = &data[from..to];
            let whole = if long {
                self.reader.logical(line)
            } else {
                line.into()
            };
            // BOM is found only at the beginning of a file
            let line = whole.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&whole);
            match self.reader.read(line, &mut self.scratch, &mut self.clock) {
                // `INFO: ...` among records with a time is the second line of such a record
                Parsed::Record(record) if early || Some(record.format) != self.reader.starting => {
                    early &= Some(record.format) == self.reader.starting;
                    let mut row = Row::new(offset, len, Kind::Message);
                    known.fill(
                        &mut row,
                        &record,
                        &mut batch.names,
                        &self.checks,
                        &mut self.decoded,
                        &mut self.template,
                    );
                    batch.rows.push(row);
                }
                Parsed::Service => {}
                _ => match batch.rows.last_mut() {
                    None => batch.orphans.push(Row::new(offset, len, Kind::Unparsed)),
                    Some(last) => {
                        if !last.extend(offset + len as u64) {
                            batch.rows.push(Row::new(offset, len, Kind::Unparsed));
                        }
                    }
                },
            }
        }
        batch.stats.count((0..).zip(&batch.rows));
        batch
    }
}

/// What is already known about the addresses and agents of this batch.
#[derive(Default)]
struct Known {
    urls: Vec<u16>,
    /// The bot and the signs of an attack.
    agents: Vec<(u16, u16)>,
}

impl Known {
    fn fill(
        &mut self,
        row: &mut Row,
        record: &Record,
        names: &mut Names,
        checks: &Checks,
        decoded: &mut Vec<u8>,
        template: &mut Vec<u8>,
    ) {
        row.time = record.time;
        row.size = record.size;
        row.duration = record.duration;
        row.status = record.status;
        row.host = names[Column::Host].intern(&record.host);
        if !record.agent.is_empty() {
            row.agent = names[Column::Agent].intern(&record.agent);
            let id = row.agent as usize;
            if id > self.agents.len() {
                let (bot, flags) = checks.agent(&record.agent, decoded);
                self.agents
                    .push((bot.map_or(0, |bot| names.bot(bot) as u16), flags));
            }
            (row.bot, row.flags) = self.agents[id - 1];
        }
        if record.is_request() {
            row.kind = Kind::Request;
            row.who = names[Column::Client].intern(&record.client);
            row.verb = method_id(&record.method);
            if record.bad_request {
                row.what = names[Column::Url].intern(BAD_REQUEST);
                self.urls.resize(self.urls.len().max(row.what as usize), 0);
                return;
            }
            let (path, query) = split_target(&record.target);
            row.what = names[Column::Url].intern(path);
            let id = row.what as usize;
            if id > self.urls.len() {
                self.urls
                    .push(checks.attacks.target(path, decoded) | checks.attacks.login(path));
            }
            row.flags |= self.urls[id - 1];
            // a sign may also lie across the path and the query
            if !record.query.is_empty() {
                row.flags |= checks
                    .attacks
                    .target(&[path, &record.query].join(&b'?'), decoded);
            } else if !query.is_empty() {
                row.flags |= checks.attacks.target(&record.target, decoded);
            }
        } else {
            row.verb = record.level as u8;
            // the client's address matters more than the name of the module only where there is no module
            row.who = names[Column::Source].intern(if record.source.is_empty() {
                &record.client
            } else {
                &record.source
            });
            collapse(without_pairs(&record.message), template);
            row.what = names[Column::Template].intern(template);
        }
    }
}

pub const BAD_REQUEST: &[u8] = b"(bad request)";

/// The message without its tail `key=value key=value`: data must not make equal events different.
fn without_pairs(message: &[u8]) -> &[u8] {
    let message = &message[..message.len().min(TEMPLATE * 2)];
    for equals in memchr::memchr_iter(b'=', message).take(3) {
        let start = memchr::memrchr(b' ', &message[..equals]).map_or(0, |at| at + 1);
        if start > 0 && start < equals && pairs::is_pairs(&message[start..]) {
            return message[..start].trim_ascii_end();
        }
    }
    message
}

/// Longer messages are not told apart any more.
const TEMPLATE: usize = 200;

/// The template of a message: numbers, identifiers and quoted values are replaced so that equal events add up.
pub fn collapse(message: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let message = &message[..memchr::memchr(b'\n', message).unwrap_or(message.len())];
    let message = &message[..message.len().min(TEMPLATE * 2)];
    let mut at = 0;
    while at < message.len() && out.len() < TEMPLATE {
        let c = message[at];
        if matches!(c, b'"' | b'\'')
            && (at == 0 || !message[at - 1].is_ascii_alphanumeric())
            && let Some(len) = memchr::memchr(c, &message[at + 1..])
            && len > 0
        {
            out.extend_from_slice(&[c, b'*', c]);
            at += len + 2;
        } else if c.is_ascii_alphanumeric() {
            let len = message[at..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric())
                .count();
            let word = &message[at..at + len];
            let digits = word.iter().any(u8::is_ascii_digit);
            let hex = len >= 8 && digits && word.iter().all(u8::is_ascii_hexdigit);
            if hex || word[0].is_ascii_digit() {
                // `10.0.0.1:80`, `2026-12-31` and `1,234` are one number
                if !matches!(out[..], [.., b'#', b'.' | b':' | b'-' | b',']) {
                    out.push(b'#');
                } else {
                    out.pop();
                }
            } else if digits {
                let mut previous = 0;
                for &c in word {
                    let c = if c.is_ascii_digit() { b'#' } else { c };
                    if c != b'#' || previous != b'#' {
                        out.push(c);
                    }
                    previous = c;
                }
            } else {
                out.extend_from_slice(word);
            }
            at += len;
        } else {
            out.push(c);
            at += 1;
        }
    }
    while out.last().is_some_and(u8::is_ascii_whitespace) {
        out.pop();
    }
    // do not cut a letter in half
    while std::str::from_utf8(out).is_err_and(|e| e.error_len().is_none()) {
        out.pop();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn templates() {
        let mut out = Vec::new();
        for (message, want) in [
            ("order 17 created in 5ms", "order # created in #"),
            ("connect to 10.0.0.1:5432 failed", "connect to # failed"),
            ("user \"анна\" not found", "user \"*\" not found"),
            ("can't open file 'a b'", "can't open file '*'"),
            ("request 4f9d130c5fe12c6c done", "request # done"),
            ("connected to db host=a.b port=1", "connected to db"),
            ("utf8 is ok", "utf# is ok"),
        ] {
            super::collapse(super::without_pairs(message.as_bytes()), &mut out);
            assert_eq!(String::from_utf8_lossy(&out), want);
        }
    }
}
