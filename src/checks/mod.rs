//! Who came and what they want: bots and signs of attacks. The lists are in `config/bots.toml` and
//! `config/attacks.toml`.

pub mod attacks;
pub mod bots;

use crate::data::row::SCANNER;
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use attacks::Attacks;
use bots::Bots;

/// The place of a word in a text, letter case ignored.
fn find(text: &[u8], word: &[u8]) -> Option<usize> {
    text.windows(word.len())
        .position(|w| w.eq_ignore_ascii_case(word))
}

pub struct Checks {
    pub bots: Bots,
    pub attacks: Attacks,
}

impl Checks {
    /// The name of the bot and signs of an attack in User-Agent. Each agent is checked once per batch, not for every
    /// line.
    pub fn agent<'a>(&'a self, agent: &'a [u8], buffer: &mut Vec<u8>) -> (Option<&'a [u8]>, u16) {
        let bot = self.bots.name(agent);
        let scanner =
            bot.is_some_and(|name| self.bots.kind(name).eq_ignore_ascii_case(bots::SCANNER));
        (
            bot,
            self.attacks.target(agent, buffer) | if scanner { SCANNER } else { 0 },
        )
    }

    /// Where the signs of attacks and scanners are in a line of the log, for highlighting.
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

/// `kind`: the full table takes half a millisecond longer to build but searches twice as fast.
fn automaton<W: AsRef<[u8]>>(words: impl IntoIterator<Item = W>) -> AhoCorasick {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .kind(Some(AhoCorasickKind::DFA))
        .build(words)
        .expect("the words are short")
}
