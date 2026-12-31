//! Signs of attacks. They are looked for in the decoded address of the request and in User-Agent, not in the whole
//! line: every ordinary browser has `;` and `'` there.

use super::automaton;
use crate::config::Logins;
use crate::data::keys::{Key, Keys};
use crate::data::row::{FORM, LOGIN, SCANNER};
use crate::format::percent_decode;
use aho_corasick::AhoCorasick;
use indexmap::IndexMap;

/// `Row::flags` has no room for more kinds of attacks.
pub const MOST: usize = SCANNER.trailing_zeros() as usize;
/// More login attempts than this is guessing a password.
pub const BRUTE_FORCE: u32 = 10;

pub struct Attacks {
    kinds: Vec<String>,
    signs: AhoCorasick,
    /// The kind of each sign and its parts before and after `*`: the long one is looked for, the other must be in the
    /// same path.
    kind: Vec<(u8, Option<(String, String)>)>,
    logins: Logins,
}

impl Attacks {
    pub fn new(sections: &IndexMap<String, Vec<String>>, logins: Logins) -> Self {
        let (mut words, mut kind) = (Vec::new(), Vec::new());
        for (number, sign) in (0..)
            .zip(sections.values())
            .flat_map(|(number, signs)| signs.iter().map(move |sign| (number, sign)))
        {
            // in an SQL comment, `/**/` and `/*!`, the asterisk means itself
            let any = sign
                .match_indices('*')
                .map(|(at, _)| (&sign[..at], &sign[at + 1..]))
                .find(|(start, tail)| {
                    !start.is_empty()
                        && !tail.is_empty()
                        && !start.ends_with('*')
                        && !tail.starts_with(['*', '!'])
                });
            words.push(any.map_or(sign.as_str(), |(start, tail)| {
                if tail.len() > start.len() {
                    tail
                } else {
                    start
                }
            }));
            kind.push((
                number,
                any.map(|(start, tail)| (start.to_string(), tail.to_string())),
            ));
        }
        Attacks {
            kinds: sections.keys().cloned().collect(),
            signs: automaton(words),
            kind,
            logins,
        }
    }

    /// Bit and name of each kind.
    pub fn kinds(&self) -> impl Iterator<Item = (u16, &str)> {
        self.kinds
            .iter()
            .enumerate()
            .map(|(bit, name)| (1 << bit, name.as_str()))
            .chain([(SCANNER, "Scanner"), (LOGIN, "Login pages")])
    }

    /// `buffer` is working memory for decoding.
    pub fn target(&self, target: &[u8], buffer: &mut Vec<u8>) -> u16 {
        let mut flags = self.find(target);
        if memchr::memchr2(b'%', b'+', target).is_some() {
            buffer.clear();
            percent_decode(target, buffer);
            buffer
                .iter_mut()
                .filter(|c| **c == b'+')
                .for_each(|c| *c = b' ');
            flags |= self.find(buffer);
            // double encoding
            if memchr::memchr(b'%', buffer).is_some() {
                let mut twice = Vec::with_capacity(buffer.len());
                percent_decode(buffer, &mut twice);
                flags |= self.find(&twice);
            }
        }
        flags
    }

    fn find(&self, text: &[u8]) -> u16 {
        self.found(text)
            .fold(0, |flags, (_, _, kind)| flags | 1 << kind)
    }

    /// Start, end and kind of each sign.
    pub fn found(&self, text: &[u8]) -> impl Iterator<Item = (usize, usize, u8)> {
        let find = |part: &str, from: usize, to: usize| {
            super::find(&text[from..to], part.as_bytes()).map(|at| from + at)
        };
        self.signs.find_overlapping_iter(text).filter_map(move |m| {
            let (kind, parts) = &self.kind[m.pattern().as_usize()];
            let Some((start, tail)) = parts else {
                return Some((m.start(), m.end(), *kind));
            };
            let from = find(start, 0, text.len())?;
            let after = from + start.len();
            let path =
                memchr::memchr2(b'?', b'#', &text[after..]).map_or(text.len(), |len| after + len);
            Some((from, find(tail, after, path)? + tail.len(), *kind))
        })
    }

    /// `LOGIN` if this is a login page or what lies behind it: `/login`, `/admin/users`, but not `/authors`.
    pub fn login(&self, path: &[u8]) -> u16 {
        let (mut form, mut inside, mut except) = (false, false, false);
        for at in memchr::memchr_iter(b'/', path) {
            let part = &path[at..];
            // all words begin with a slash: the second letter rejects almost everything
            let any = |words: &[String]| {
                words.iter().any(|word| {
                    part.get(1) == word.as_bytes().get(1)
                        && part.starts_with(word.as_bytes())
                        && !part.get(word.len()).is_some_and(u8::is_ascii_alphanumeric)
                })
            };
            form |= any(&self.logins.form);
            inside |= any(&self.logins.inside);
            except |= any(&self.logins.except);
        }
        if form && !except {
            LOGIN | FORM
        } else if form || inside {
            LOGIN
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Threat {
    Low,
    Medium,
    High,
}

pub struct Suspect {
    pub client: u32,
    pub threat: Threat,
    /// Why the client got into the list, the most important first.
    pub reasons: Vec<String>,
}

impl Attacks {
    /// A client is suspicious if there are signs of attacks, password guessing or a large share of 4xx/5xx errors.
    pub fn suspect(&self, client: u32, key: &Key) -> Option<Suspect> {
        let mut reasons = Vec::new();
        let mut kinds = 0;
        for (bit, name) in self.kinds().filter(|(bit, _)| *bit != LOGIN) {
            if key.flags & bit != 0 {
                kinds += 1;
                reasons.push(name.to_string());
            }
        }
        if key.logins > BRUTE_FORCE {
            kinds += 1;
            reasons.push(format!("Brute force ({} attempts)", key.logins));
        }
        if key.errors >= 20 && key.errors * 2 > key.count {
            reasons.push(format!("{}% errors", key.errors * 100 / key.count));
        }
        if reasons.is_empty() {
            return None;
        }
        // errors alone are not dangerous: they are limits (429) and missing pictures (404)
        let hostile = key.attacks + key.logins;
        let threat = if kinds == 0 {
            Threat::Low
        } else if hostile > 100 || kinds > 3 {
            Threat::High
        } else if hostile > 50 || kinds > 1 {
            Threat::Medium
        } else {
            Threat::Low
        };
        Some(Suspect {
            client,
            threat,
            reasons,
        })
    }

    /// All suspicious clients: dangerous ones first, then those with more signs.
    pub fn suspects(&self, clients: &Keys) -> Vec<Suspect> {
        let weight = |s: &Suspect| {
            let key = clients.get(s.client);
            (
                s.threat,
                key.attacks + key.logins,
                key.errors,
                std::cmp::Reverse(s.client),
            )
        };
        let mut found: Vec<_> = clients.pick(|id, key| self.suspect(id, key), |_| ());
        found.sort_by_cached_key(|s| std::cmp::Reverse(weight(s)));
        found
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn attacks_are_found_and_ordinary_requests_are_not() {
        let checks = Config::built_in().checks;
        let kinds = |target: &str| {
            let flags = checks.attacks.target(target.as_bytes(), &mut Vec::new());
            checks
                .attacks
                .kinds()
                .filter(|(bit, _)| flags & bit != 0)
                .map(|(_, name)| name)
                .collect::<Vec<_>>()
                .join(",")
        };
        for (target, want) in [
            (
                "/search?q=1%27%20union%20select%20password%20from%20users--",
                "SQL injection",
            ),
            ("/search?q=1+UNION+SELECT+1", "SQL injection"),
            ("/search?q=%3Cscript%3Ealert(1)%3C/script%3E", "XSS"),
            ("/files/..%2f..%2fetc/passwd", "Path traversal"),
            ("/files/%252e%252e%252fetc", "Path traversal"),
            ("/run?x=$(id)", "Command injection"),
            ("/run?x=1%26%26whoami", "Command injection"),
            ("/?x=${jndi:ldap://x}", "Log4Shell"),
            ("/.git/config", "Sensitive files"),
            ("/", ""),
            ("/api/users?page=1&sort=-id;desc", ""),
            ("/catalog/select-update?q=don't", ""),
            ("/news/2026..2026/", ""),
            ("/товары?q=чай|кофе", ""),
            ("/img/a%20b.png?w=10,20", ""),
            ("/a?next=b&&c=1", ""),
            ("/wp-includes/pomo/x.php?a=1", "Web shells and CMS probes"),
            ("/wp-includes/js/a.js?f=x.php", ""),
            ("/a?q=1/**/select/**/2", "SQL injection"),
            ("/recaptcha/api.js?onload=cb&render=explicit", ""),
            ("/api/items?filters[price][$gt]=10&sort=name|id", ""),
            ("/a?x=1&&id=5&sort=-id;desc", ""),
            ("/search?q=powershell+tutorial", ""),
            ("/search?q=rock+and+roll+(live)&union=select", ""),
            ("/search?q=O%27Reilly+%26+sons", ""),
            ("/search?q=what%27s+new+or+old", ""),
            (
                "/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A3000%2Fcb",
                "",
            ),
            (
                "/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A8976%2Fcb",
                "",
            ),
            ("/webhooks/sendgrid", ""),
            ("/static/config.env.js", ""),
            ("/docs/ecosystem(new)?q=retrieval(a)", ""),
            ("/wp-content/uploads/2026/01/photo.jpg?x=a.php", ""),
            ("/wp-content/plugins/woo/assets/app.js", ""),
            ("/wp-includes/js/jquery/jquery.min.js?ver=3.7", ""),
            ("/images/thumb.php?src=1.jpg", ""),
            ("/.well-known/acme-challenge/abc", ""),
            ("/.well-known/openid-configuration", ""),
            ("/api/session", ""),
            ("/environment/settings", ""),
            ("/blog/sql-union-select-explained", ""),
            ("/news/2026..2026/", ""),
            ("/catalog?price=10..20&color=%23fff", ""),
            (
                "/%D1%82%D0%BE%D0%B2%D0%B0%D1%80%D1%8B?q=%D1%87%D0%B0%D0%B9%7C%D0%BA%D0%BE%D1%84%D0%B5",
                "",
            ),
            ("/graphql?query={user(id:1){name}}", ""),
            ("/download?file=report.sql.pdf", ""),
            ("/avatar?u=https://site.example/a.png", ""),
        ] {
            assert_eq!(kinds(target), want, "{target}");
        }
        let login = |path: &str| checks.attacks.login(path.as_bytes()) != 0;
        assert!(
            ["/wp-admin/login.php", "/login", "/wp-login.php"]
                .into_iter()
                .all(login)
                && !["/authors/1", "/administrators"].into_iter().any(login)
        );
    }
}
