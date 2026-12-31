//! What to do with a growing file. Here are only decisions by the facts about it: no file, no pauses, so a test
//! checks all cases.

use std::time::{Duration, Instant};

/// After how long a line without a line feed is considered finished.
pub const SETTLED: Duration = Duration::from_secs(1);

/// The last line of the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tail {
    /// Nothing is unfinished.
    Whole,
    /// Being written: where it ended and since when it has not grown.
    Growing { len: u64, since: Instant },
    /// Unfinished but already shown: this is its beginning.
    Shown { from: u64 },
}

pub struct Facts {
    pub len: u64,
    /// The end of the last whole line and of the last finished record, not before the beginning of what is not
    /// parsed.
    pub line: u64,
    pub record: u64,
    pub now: Instant,
    /// The bytes that were read have become different.
    pub rewritten: bool,
    /// Nothing more will be written here.
    pub last: bool,
    /// There is already another file at this place.
    pub replaced: bool,
}

#[derive(PartialEq, Debug)]
pub enum Step {
    Wait,
    /// Parse this chunk.
    Read {
        from: u64,
        to: u64,
    },
    /// Remove what is shown from this place: now it will come whole.
    Retract {
        from: u64,
    },
    /// Start over. `truncated`: the file is the same but the previous lines are no longer in it.
    Restart {
        truncated: bool,
    },
}

pub struct Follow {
    /// Everything up to this place is parsed.
    pub at: u64,
    pub tail: Tail,
}

impl Follow {
    pub fn new(at: u64) -> Self {
        Follow {
            at,
            tail: Tail::Whole,
        }
    }

    /// Where to look for the end of the line from: a shown line is read once more.
    pub fn start(&self) -> u64 {
        if let Tail::Shown { from } = self.tail {
            from
        } else {
            self.at
        }
    }

    pub fn step(&mut self, facts: &Facts) -> Step {
        if facts.len < self.at || facts.rewritten {
            return Step::Restart { truncated: true };
        }
        if facts.len > self.at {
            match self.tail {
                Tail::Shown { from } if facts.line > from => {
                    (self.at, self.tail) = (from, Tail::Whole);
                    return Step::Retract { from };
                }
                Tail::Shown { .. } => {}
                _ if facts.record > self.at => {
                    self.tail = Tail::Whole;
                    return self.read(facts.record);
                }
                Tail::Growing { len, since }
                    if len == facts.len
                        && facts.now - since < SETTLED
                        && !facts.last
                        && !facts.replaced => {}
                Tail::Whole | Tail::Growing { .. }
                    if facts.last
                        || facts.replaced
                        || matches!(self.tail, Tail::Growing { len, .. } if len == facts.len) =>
                {
                    self.tail = Tail::Shown { from: self.at };
                    return self.read(facts.len);
                }
                _ => {
                    self.tail = Tail::Growing {
                        len: facts.len,
                        since: facts.now,
                    }
                }
            }
        }
        if facts.replaced {
            Step::Restart { truncated: false }
        } else {
            Step::Wait
        }
    }

    fn read(&mut self, to: u64) -> Step {
        let from = std::mem::replace(&mut self.at, to);
        Step::Read { from, to }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Log {
        follow: Follow,
        now: Instant,
    }

    impl Log {
        /// `line` and `record` are counted from the beginning of the file, `after` is seconds since the last time.
        fn step(
            &mut self,
            after: f32,
            len: u64,
            line: u64,
            record: u64,
            change: impl Fn(&mut Facts),
        ) -> Step {
            self.now += Duration::from_secs_f32(after);
            let mut facts = Facts {
                len,
                line,
                record,
                now: self.now,
                rewritten: false,
                last: false,
                replaced: false,
            };
            change(&mut facts);
            self.follow.step(&facts)
        }
    }

    #[test]
    fn every_transition() {
        let mut log = Log {
            follow: Follow::new(0),
            now: Instant::now(),
        };
        let same = |_: &mut Facts| {};
        assert_eq!(
            log.step(0.0, 100, 100, 100, same),
            Step::Read { from: 0, to: 100 }
        );
        assert_eq!(log.step(0.1, 100, 100, 100, same), Step::Wait);
        // half of a line waits, grows, then comes whole
        assert_eq!(log.step(0.1, 120, 100, 100, same), Step::Wait);
        assert_eq!(log.step(0.9, 130, 100, 100, same), Step::Wait);
        assert_eq!(
            log.step(0.9, 150, 150, 150, same),
            Step::Read { from: 100, to: 150 }
        );
        // not finished within a second: shown, and once finished replaced by the whole one
        assert_eq!(log.step(0.1, 170, 150, 150, same), Step::Wait);
        assert_eq!(
            log.step(1.1, 170, 150, 150, same),
            Step::Read { from: 150, to: 170 }
        );
        assert_eq!(log.step(5.0, 170, 150, 150, same), Step::Wait);
        assert_eq!(log.step(0.1, 180, 150, 150, same), Step::Wait);
        assert_eq!(
            log.step(0.1, 190, 190, 190, same),
            Step::Retract { from: 150 }
        );
        assert_eq!(
            log.step(0.0, 190, 190, 190, same),
            Step::Read { from: 150, to: 190 }
        );
        // a record of several lines has not ended yet, though its lines are whole
        assert_eq!(log.step(0.1, 250, 250, 190, same), Step::Wait);
        assert_eq!(
            log.step(1.1, 250, 250, 190, same),
            Step::Read { from: 190, to: 250 }
        );
        assert_eq!(
            log.step(0.1, 260, 260, 190, same),
            Step::Retract { from: 190 }
        );
        assert_eq!(log.step(0.0, 260, 260, 190, same), Step::Wait);
        // the file was replaced: the previous one is read to the end first
        assert_eq!(
            log.step(0.1, 260, 260, 190, |f| f.replaced = true),
            Step::Read { from: 190, to: 260 }
        );
        assert_eq!(
            log.step(0.0, 260, 260, 260, |f| f.replaced = true),
            Step::Restart { truncated: false }
        );
        // truncated; rewritten in place to the same length
        assert_eq!(
            log.step(0.1, 10, 10, 10, same),
            Step::Restart { truncated: true }
        );
        assert_eq!(
            log.step(0.1, 260, 260, 260, |f| f.rewritten = true),
            Step::Restart { truncated: true }
        );
        // the end of the stream: nothing to wait for
        let mut log = Log {
            follow: Follow::new(0),
            now: log.now,
        };
        assert_eq!(
            log.step(0.0, 5, 0, 0, |f| f.last = true),
            Step::Read { from: 0, to: 5 }
        );
        assert_eq!(log.step(0.0, 5, 0, 0, |f| f.last = true), Step::Wait);
    }
}
