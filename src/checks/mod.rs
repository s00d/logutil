//! Кто пришёл и чего хочет: боты и признаки атак. Сами списки в `config/bots.toml` и `config/attacks.toml`.

pub mod attacks;
pub mod bots;

use crate::data::row::SCANNER;
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use attacks::Attacks;
use bots::Bots;

/// Место слова в тексте без учёта регистра.
fn find(text: &[u8], word: &[u8]) -> Option<usize> {
    text.windows(word.len())
        .position(|w| w.eq_ignore_ascii_case(word))
}

pub struct Checks {
    pub bots: Bots,
    pub attacks: Attacks,
}

impl Checks {
    /// Имя бота и признаки атаки в User-Agent. Каждый агент проверяется один раз на пачку, а не на каждую строку.
    pub fn agent<'a>(&'a self, agent: &'a [u8], buffer: &mut Vec<u8>) -> (Option<&'a [u8]>, u16) {
        let bot = self.bots.name(agent);
        let scanner =
            bot.is_some_and(|name| self.bots.kind(name).eq_ignore_ascii_case(bots::SCANNER));
        (
            bot,
            self.attacks.target(agent, buffer) | if scanner { SCANNER } else { 0 },
        )
    }

    /// Где в строке журнала признаки атак и сканеров, для подсветки.
    pub fn evidence(&self, line: &[u8]) -> Vec<(usize, usize)> {
        let mut found: Vec<_> = self
            .attacks
            .found(line)
            .map(|(from, to, _)| (from, to))
            .chain(self.bots.scanners(line))
            .collect();
        found.sort_unstable();
        found
    }
}

/// `kind`: полная таблица строится на полмиллисекунды дольше, зато ищет вдвое быстрее.
fn automaton<W: AsRef<[u8]>>(words: impl IntoIterator<Item = W>) -> AhoCorasick {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .kind(Some(AhoCorasickKind::DFA))
        .build(words)
        .expect("слова короткие")
}
