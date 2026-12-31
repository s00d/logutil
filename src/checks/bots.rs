//! Боты по User-Agent: известные по списку, остальные под тем именем, которым назвались сами.

use super::automaton;
use crate::config::Bot;
use aho_corasick::AhoCorasick;

/// Вид, который делает клиента подозрительным.
pub const SCANNER: &str = "Scanner";
/// Вид бота, которого нет в списке.
const OTHER: &str = "Other";
/// Бот есть, а имени у него нет.
const UNNAMED: &[u8] = b"Unnamed bot";
/// Так боты называют себя сами или дают адрес для связи.
const WORDS: [&[u8]; 7] = [
    b"bot", b"crawl", b"spider", b"scan", b"fetch", b"monitor", b"preview",
];
const CONTACT: &[u8] = b"+http";
/// Длиннее имён не бывает, а чужой текст может быть любым.
const LONGEST: usize = 40;

pub struct Bots {
    /// Имя и вид; верхние важнее.
    list: Vec<(String, String)>,
    words: AhoCorasick,
    /// Какому боту принадлежит слово; за последним стоят слова, по которым узнаётся незнакомый.
    owner: Vec<u16>,
}

impl Bots {
    pub fn new(bots: &[(String, Bot)]) -> Self {
        let mut owner: Vec<u16> = bots
            .iter()
            .enumerate()
            .flat_map(|(at, (_, bot))| std::iter::repeat_n(at as u16, bot.words().len()))
            .collect();
        owner.extend([bots.len() as u16; WORDS.len() + 1]);
        let words = bots
            .iter()
            .flat_map(|(_, bot)| bot.words())
            .map(|word| word.as_bytes())
            .chain(WORDS)
            .chain([CONTACT]);
        Bots {
            list: bots
                .iter()
                .map(|(kind, bot)| (bot.name().to_string(), kind.clone()))
                .collect(),
            words: automaton(words),
            owner,
        }
    }

    /// `None`: обычный браузер или неизвестно кто.
    pub fn name<'a>(&'a self, agent: &'a [u8]) -> Option<&'a [u8]> {
        let known = self
            .words
            .find_overlapping_iter(agent)
            .map(|m| self.owner[m.pattern().as_usize()])
            .min()?;
        self.list
            .get(known as usize)
            .map(|(name, _)| name.as_bytes())
            .or_else(|| own_name(agent))
    }

    pub fn kind(&self, name: &[u8]) -> &str {
        self.list
            .iter()
            .find(|(known, _)| known.as_bytes() == name)
            .map_or(OTHER, |(_, kind)| kind)
    }

    pub fn scanners(&self, line: &[u8]) -> impl Iterator<Item = (usize, usize)> {
        self.words
            .find_overlapping_iter(line)
            .filter(|m| {
                self.list
                    .get(self.owner[m.pattern().as_usize()] as usize)
                    .is_some_and(|(_, kind)| kind.eq_ignore_ascii_case(SCANNER))
            })
            .map(|m| (m.start(), m.end()))
    }
}

/// Имя, в котором есть слово вроде bot, или программа, которая оставила адрес для жалоб: `NAME/1.0 (+https://...)`.
fn own_name(agent: &[u8]) -> Option<&[u8]> {
    let has = |text: &[u8], word: &[u8]| super::find(text, word).is_some();
    let mut product: Option<&[u8]> = None;
    let mut contact = false;
    // части: `Mozilla/5.0`, `(compatible; Name/1.0; +https://...)`
    for part in agent.split_inclusive(|c| *c == b'(' || *c == b')') {
        // у телефона в скобках модель, и называться она может как угодно
        if has(part, b"android") && !has(part, b"compatible") {
            continue;
        }
        for piece in part
            .split(|c| matches!(c, b';' | b'(' | b')' | b','))
            .map(<[u8]>::trim_ascii)
        {
            if has(piece, b"://") || piece.starts_with(b"www.") || piece.contains(&b'@') {
                contact |= piece.starts_with(b"+");
                continue;
            }
            for word in piece.split(|c| *c == b' ').filter(|w| !w.is_empty()) {
                let name = word.split(|c| *c == b'/').next().unwrap_or(word);
                if WORDS.iter().any(|w| name.len() >= w.len() && has(name, w)) {
                    // просто `Bot`: имя стоит перед ним
                    let generic = WORDS
                        .iter()
                        .any(|w| name.len() <= w.len() + 3 && has(name, w));
                    let end = name.as_ptr() as usize - piece.as_ptr() as usize + name.len();
                    let name = if generic && end > name.len() {
                        &piece[..end]
                    } else {
                        name
                    };
                    return Some(short(name));
                }
            }
            if let Some(slash) = memchr::memchr(b'/', piece).filter(|_| !contact) {
                product = Some(
                    piece[..slash]
                        .rsplit(|c| *c == b' ')
                        .next()
                        .unwrap_or_default(),
                );
            }
        }
    }
    const BROWSERS: [&[u8]; 7] = [
        b"Mozilla",
        b"AppleWebKit",
        b"Chrome",
        b"Safari",
        b"Gecko",
        b"Firefox",
        b"Version",
    ];
    contact.then(|| {
        product
            .filter(|p| !p.is_empty() && !BROWSERS.contains(p))
            .map_or(UNNAMED, short)
    })
}

fn short(name: &[u8]) -> &[u8] {
    let name = name.trim_ascii();
    let end = (0..=name.len().min(LONGEST))
        .rev()
        .find(|at| name.get(*at).is_none_or(|c| c & 0xc0 != 0x80))
        .unwrap_or(0);
    &name[..end]
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn known_and_own_names() {
        let checks = Config::built_in().checks;
        let who = |agent: &str| {
            checks
                .bots
                .name(agent.as_bytes())
                .map_or(String::new(), |name| {
                    format!(
                        "{}, {}",
                        String::from_utf8_lossy(name),
                        checks.bots.kind(name)
                    )
                })
        };
        for (agent, want) in [
            (
                "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
                "Googlebot, Search",
            ),
            (
                "Mozilla/5.0 (compatible; YandexBot/3.0; +http://yandex.com/bots)",
                "YandexBot, Search",
            ),
            (
                "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; GPTBot/1.2; +https://openai.com/gptbot)",
                "GPTBot, AI",
            ),
            ("sqlmap/1.8#stable (https://sqlmap.org)", "sqlmap, Scanner"),
            ("curl/8.4.0", "curl, Script"),
            ("Mozilla/5.0 (compatible; SomeBot/1.0)", "SomeBot, Other"),
            (
                "Mozilla/5.0 (Linux; Android 7.0;) AppleWebKit/537.36 Mobile Safari/537.36 (compatible; MyShopCrawler; +https://shop.example/bot)",
                "MyShopCrawler, Other",
            ),
            ("Acme Price Bot 2.0", "Acme Price Bot, Other"),
            (
                "Mozilla/5.0 (compatible; Whoever/1.0; +https://whoever.example)",
                "Whoever, Other",
            ),
            ("Whoever/1.0 (+https://whoever.example)", "Whoever, Other"),
            (
                "Mozilla/5.0 (+https://whoever.example)",
                "Unnamed bot, Other",
            ),
            (
                "Mozilla/5.0 (Linux; Android 9; CUBOT X19) AppleWebKit/537.36 Chrome/120 Mobile Safari/537.36",
                "",
            ),
            (
                "Dalvik/2.1.0 (Linux; U; Android 9; CUBOT_X19 Build/PPR1)",
                "",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36",
                "",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1",
                "",
            ),
        ] {
            assert_eq!(who(agent), want, "{agent}");
        }
    }
}
