//! Text search with letter case ignored and in the way the screen shows it: in the file it may be encoded (`%D1%87`,
//! `\xD1\x87`, `\u0447`, `\"`). All kinds of notation are looked for in one pass. ponytail: Latin letters encoded
//! without need (`%53ELECT`) are not looked for, the list of attacks finds those.

use aho_corasick::{AhoCorasick, MatchKind, Span, packed};

/// Who wrote the value to the log and how it was encoded.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Plain,
    /// The whole address: `/`, `=` and `&` stay.
    Address,
    /// A value inside an address.
    Component,
    /// A value of a form: a space is `+`.
    Form,
    Nginx,
    Json,
    /// PHP: `\/`.
    JsonSlash,
    JsonAscii,
}

impl Way {
    const ALL: [Way; 8] = [
        Way::Plain,
        Way::Address,
        Way::Component,
        Way::Form,
        Way::Nginx,
        Way::Json,
        Way::JsonSlash,
        Way::JsonAscii,
    ];

    fn encode(self, c: char) -> Vec<u8> {
        let text = c.to_string();
        let encoded = match self {
            Way::Plain => false,
            Way::Address => {
                !c.is_ascii()
                    || matches!(
                        c,
                        ' ' | '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}'
                    )
            }
            Way::Component | Way::Form => {
                !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
            }
            Way::Nginx => !c.is_ascii() || matches!(c, '"' | '\\'),
            Way::Json | Way::JsonSlash => {
                matches!(c, '"' | '\\') || c == '/' && self == Way::JsonSlash
            }
            Way::JsonAscii => !c.is_ascii() || matches!(c, '"' | '\\' | '/'),
        };
        match self {
            _ if !encoded => text,
            Way::Form if c == ' ' => "+".into(),
            Way::Plain | Way::Address | Way::Component | Way::Form => {
                text.bytes().map(|b| format!("%{b:02X}")).collect()
            }
            Way::Nginx => text.bytes().map(|b| format!(r"\x{b:02X}")).collect(),
            _ if c.is_ascii() => format!(r"\{c}"),
            _ => c
                .encode_utf16(&mut [0; 2])
                .iter()
                .map(|u| format!(r"\u{u:04X}"))
                .collect(),
        }
        .into_bytes()
    }
}

/// A letter and the same one in the other case. The final sigma, the capital sharp s, the kelvin sign and the long s
/// have no way back.
fn cases(c: char) -> Vec<char> {
    let mut all = vec![c];
    let alone =
        |mut chars: Box<dyn Iterator<Item = char>>| chars.next().filter(|_| chars.next().is_none());
    let other = |c: char| {
        [
            alone(Box::new(c.to_lowercase())),
            alone(Box::new(c.to_uppercase())),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
    };
    let special = match c {
        'σ' | 'Σ' => Some('ς'),
        'ß' => Some('ẞ'),
        'k' | 'K' => Some('\u{212a}'),
        's' | 'S' => Some('ſ'),
        _ => None,
    };
    for c in other(c)
        .into_iter()
        .flat_map(|c| other(c).into_iter().chain([c]))
        .chain(special)
    {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    all
}

/// What is looked for in one kind of notation: all variants of each letter. Latin letters are compared with their
/// case ignored.
type Form = Vec<Vec<Vec<u8>>>;

/// The rarest piece of what is looked for: the place is found by it, the rest is compared around it.
struct Piece {
    bytes: Vec<u8>,
    form: usize,
    /// Which letter and which byte of it the piece begins with.
    letter: usize,
    skip: usize,
}

/// Not every processor can look for several bytes at once; the automaton is slower but works everywhere.
enum Engine {
    Packed(packed::Searcher),
    Automaton(AhoCorasick),
}

pub struct Finder {
    engine: Engine,
    pieces: Vec<Piece>,
    forms: Vec<Form>,
}

/// The fast search looks at this many bytes at once: a longer piece is of no use.
const PIECE: usize = 3;

/// The more often a byte occurs in logs, the larger the number. In scripts other than Latin the first byte of a
/// letter is almost always the same, so only the next ones are useful.
fn frequency(byte: u8) -> usize {
    const COMMON: &[u8] = b" e/taoinsr0123456789-._lcdhupmg\"%=";
    match byte {
        0xc0.. => 36,
        0x80.. => 20,
        _ => COMMON
            .iter()
            .position(|c| *c == byte.to_ascii_lowercase())
            .map_or(0, |at| 40 - at),
    }
}

/// Pieces of three bytes from byte `skip` of the letter `letter`, for all variants of the letters.
fn pieces(form: &Form, letter: usize, skip: usize) -> Vec<(Vec<u8>, usize)> {
    let mut found: Vec<(Vec<u8>, usize)> = form[letter]
        .iter()
        .map(|way| {
            (
                way[skip.min(way.len() - 1)..].to_vec(),
                skip.min(way.len() - 1),
            )
        })
        .collect();
    for ways in &form[letter + 1..] {
        if found.iter().all(|(bytes, _)| bytes.len() >= PIECE) {
            break;
        }
        found = found
            .iter()
            .flat_map(|(bytes, skip)| {
                ways.iter()
                    .map(move |way| ([&bytes[..], way].concat(), *skip))
            })
            .collect();
    }
    let mut all: Vec<(Vec<u8>, usize)> = Vec::new();
    for (mut bytes, skip) in found {
        bytes.truncate(PIECE);
        // all combinations of the case
        for bits in 0..1usize << bytes.len() {
            let cased = bytes
                .iter()
                .enumerate()
                .map(|(at, b)| {
                    if bits >> at & 1 == 1 {
                        b.to_ascii_uppercase()
                    } else {
                        b.to_ascii_lowercase()
                    }
                })
                .collect();
            if !all.contains(&(Vec::clone(&cased), skip)) {
                all.push((cased, skip));
            }
        }
    }
    all
}

impl Finder {
    /// `None`: there is nothing to look for.
    pub fn new(text: &str) -> Option<Self> {
        Self::build(text, true)
    }

    fn build(text: &str, fast: bool) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let mut forms: Vec<Form> = Vec::new();
        for way in Way::ALL {
            let form = text
                .chars()
                .map(|c| cases(c).into_iter().map(|c| way.encode(c)).collect())
                .collect();
            if !forms.contains(&form) {
                forms.push(form);
            }
        }
        let mut all = Vec::new();
        for (number, form) in forms.iter().enumerate() {
            let cost = |found: &Vec<(Vec<u8>, usize)>| {
                found
                    .iter()
                    .map(|(bytes, _)| {
                        bytes.iter().map(|b| frequency(*b)).sum::<usize>()
                            + (PIECE - bytes.len()) * 50
                    })
                    .max()
            };
            let starts = (0..form.len().min(64))
                .flat_map(|letter| (0..form[letter][0].len()).map(move |skip| (letter, skip)));
            let (letter, best) = starts
                .map(|(letter, skip)| (letter, pieces(form, letter, skip)))
                .min_by_key(|(_, found)| cost(found))?;
            all.extend(best.into_iter().map(|(bytes, skip)| Piece {
                bytes,
                form: number,
                letter,
                skip,
            }));
        }
        let packed = packed::Config::new()
            .builder()
            .extend(all.iter().map(|p| &p.bytes))
            .build()
            .filter(|_| fast);
        let engine = match packed {
            Some(searcher) => Engine::Packed(searcher),
            None => Engine::Automaton(
                AhoCorasick::builder()
                    .match_kind(MatchKind::LeftmostFirst)
                    .build(all.iter().map(|p| &p.bytes))
                    .ok()?,
            ),
        };
        Some(Finder {
            engine,
            pieces: all,
            forms,
        })
    }

    /// The first match that begins not before `from`: its start and end.
    pub fn find_at(&self, text: &[u8], from: usize) -> Option<(usize, usize)> {
        let mut at = from;
        while at < text.len() {
            let hit = match &self.engine {
                Engine::Packed(searcher) => searcher.find_in(text, Span::from(at..text.len()))?,
                Engine::Automaton(automaton) => {
                    automaton.find(aho_corasick::Input::new(text).span(at..text.len()))?
                }
            };
            let rest = &text[hit.start()..];
            // several kinds of notation may share the same piece
            let found = self
                .pieces
                .iter()
                .filter(|p| rest.starts_with(&p.bytes))
                .filter_map(|p| self.around(p, text, hit.start()))
                .filter(|(start, _)| *start >= from)
                .min();
            if found.is_some() {
                return found;
            }
            at = hit.start() + 1;
        }
        None
    }

    /// Compares the letters before the piece and after it.
    fn around(&self, piece: &Piece, text: &[u8], hit: usize) -> Option<(usize, usize)> {
        let form = &self.forms[piece.form];
        let mut end = hit.checked_sub(piece.skip)?;
        let mut start = end;
        for ways in &form[piece.letter..] {
            end += ways
                .iter()
                .find(|way| {
                    text.get(end..end + way.len())
                        .is_some_and(|t| t.eq_ignore_ascii_case(way))
                })?
                .len();
        }
        for ways in form[..piece.letter].iter().rev() {
            start -= ways
                .iter()
                .find(|way| {
                    start >= way.len() && text[start - way.len()..start].eq_ignore_ascii_case(way)
                })?
                .len();
        }
        Some((start, end))
    }

    pub fn is_match(&self, text: &[u8]) -> bool {
        self.find_at(text, 0).is_some()
    }

    /// All matches without overlaps.
    pub fn all<'a>(&'a self, text: &'a [u8]) -> impl Iterator<Item = (usize, usize)> + 'a {
        let mut at = 0;
        std::iter::from_fn(move || {
            let found = self.find_at(text, at)?;
            at = found.1;
            Some(found)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fast search and the automaton: both must find the same.
    fn both(needle: &str) -> [Finder; 2] {
        [true, false].map(|fast| Finder::build(needle, fast).unwrap())
    }

    /// All scripts and all ways to encode them.
    #[test]
    fn every_language_and_encoding() {
        let percent = |t: &str| {
            t.bytes()
                .map(|b| {
                    if b.is_ascii() {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02x}")
                    }
                })
                .collect::<String>()
        };
        let slash = |t: &str| {
            t.bytes()
                .map(|b| {
                    if b.is_ascii() {
                        (b as char).to_string()
                    } else {
                        format!("\\x{b:02X}")
                    }
                })
                .collect::<String>()
        };
        let json = |t: &str| {
            t.encode_utf16()
                .map(|u| {
                    if u < 128 {
                        (u as u8 as char).to_string()
                    } else {
                        format!("\\u{u:04x}")
                    }
                })
                .collect::<String>()
        };
        for (needle, texts) in [
            ("чай", &["ЧАЙ", "чай", "Чай"][..]),
            ("ΟΔΟΣ", &["οδος", "οδοσ", "ΟΔΟΣ"]),
            ("straße", &["STRAẞE", "straße"]),
            ("ısı", &["ısı"]),
            ("中文日志", &["中文日志"]),
            ("ログ", &["ログ"]),
            ("سجل", &["سجل"]),
            ("יומן", &["יומן"]),
            ("हिन्दी", &["हिन्दी"]),
            ("ภาษาไทย", &["ภาษาไทย"]),
            ("👨‍👩‍👧", &["👨‍👩‍👧"]),
            ("kelvin", &["Kelvin", "\u{212a}elvin"]),
        ] {
            for finder in both(needle) {
                for text in texts {
                    for shown in [text.to_string(), percent(text), slash(text), json(text)] {
                        let line = format!("GET /x?q={shown}&z");
                        assert_eq!(
                            finder.all(line.as_bytes()).collect::<Vec<_>>(),
                            [(9, 9 + shown.len())],
                            "{needle} {shown}"
                        );
                    }
                }
            }
        }
        // simple case folding: ß is not SS, and the Turkish ı and İ are not i
        assert!(!Finder::new("straße").unwrap().is_match(b"STRASSE"));
        assert!(!Finder::new("i").unwrap().is_match("ıİ".as_bytes()));
        for (needle, text) in [
            ("a b", "a%20b"),
            ("a b", "a+b"),
            ("/x/y", r"\/x\/y"),
            ("/x", "%2Fx"),
            (r#""k""#, r#"\"k\""#),
            (r#"{"k""#, r"{\x22k\x22"),
            ("a.b", "a.b"),
        ] {
            assert!(
                both(needle).iter().all(|f| f.is_match(text.as_bytes())),
                "{needle} {text}"
            );
        }
        assert!(!Finder::new("a.b").unwrap().is_match(b"axb") && Finder::new("").is_none());
    }

    /// Edges: one character, a needle longer than the line, a broken letter nearby, overlaps.
    #[test]
    fn edges() {
        for (needle, text, want) in [
            ("a", &b"aAbA"[..], &[(0, 1), (1, 2), (3, 4)][..]),
            ("aa", b"aaaaa", &[(0, 2), (2, 4)]),
            ("longer than the line", b"longer than", &[]),
            ("ч", b"\xd1\xd1\x87\xd1", &[(1, 3)]),
            ("ab", b"a", &[]),
            ("ab", b"\nab", &[(1, 3)]),
            (" ", b"a%20b+c d", &[(1, 4), (5, 6), (7, 8)]),
            ("%d1", b"x%D1%d1", &[(1, 4), (4, 7)]),
        ] {
            for finder in both(needle) {
                assert_eq!(finder.all(text).collect::<Vec<_>>(), want, "{needle}");
            }
        }
        assert_eq!(
            Finder::new("ab").unwrap().find_at(b"ab ab", 1),
            Some((3, 5))
        );
    }
}
