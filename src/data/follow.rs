//! Что делать с растущим файлом. Здесь только решения по фактам о нём: ни файла, ни пауз, поэтому все случаи
//! проверяются тестом.

use std::time::{Duration, Instant};

/// Через сколько строка без перевода считается законченной.
pub const SETTLED: Duration = Duration::from_secs(1);

/// Последняя строка файла.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tail {
    /// Недописанного нет.
    Whole,
    /// Дописывается: где кончалась и с какого времени не растёт.
    Growing { len: u64, since: Instant },
    /// Не дописана, но уже показана: вот её начало.
    Shown { from: u64 },
}

pub struct Facts {
    pub len: u64,
    /// Конец последней целой строки и последней законченной записи, не раньше начала неразобранного.
    pub line: u64,
    pub record: u64,
    pub now: Instant,
    /// Прочитанные байты стали другими.
    pub rewritten: bool,
    /// Больше сюда ничего не допишут.
    pub last: bool,
    /// На месте файла уже другой.
    pub replaced: bool,
}

#[derive(PartialEq, Debug)]
pub enum Step {
    Wait,
    /// Разобрать этот кусок.
    Read {
        from: u64,
        to: u64,
    },
    /// Убрать показанное с этого места: сейчас оно придёт целиком.
    Retract {
        from: u64,
    },
    /// Начать сначала. `truncated`: файл тот же, но прежних строк в нём нет.
    Restart {
        truncated: bool,
    },
}

pub struct Follow {
    /// До этого места всё разобрано.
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

    /// Откуда искать конец строки: показанная строка читается ещё раз.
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
        /// `line` и `record` считаются от начала файла, `after` это секунды с прошлого раза.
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
        // половина строки ждёт, растёт, потом приходит целиком
        assert_eq!(log.step(0.1, 120, 100, 100, same), Step::Wait);
        assert_eq!(log.step(0.9, 130, 100, 100, same), Step::Wait);
        assert_eq!(
            log.step(0.9, 150, 150, 150, same),
            Step::Read { from: 100, to: 150 }
        );
        // не дописана за секунду: показана, а когда дописали, заменена целой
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
        // запись из нескольких строк ещё не закончилась, хотя строки целые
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
        // файл заменили: прежний сначала дочитывается
        assert_eq!(
            log.step(0.1, 260, 260, 190, |f| f.replaced = true),
            Step::Read { from: 190, to: 260 }
        );
        assert_eq!(
            log.step(0.0, 260, 260, 260, |f| f.replaced = true),
            Step::Restart { truncated: false }
        );
        // усечён; переписан на месте до той же длины
        assert_eq!(
            log.step(0.1, 10, 10, 10, same),
            Step::Restart { truncated: true }
        );
        assert_eq!(
            log.step(0.1, 260, 260, 260, |f| f.rewritten = true),
            Step::Restart { truncated: true }
        );
        // конец потока: ждать нечего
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
