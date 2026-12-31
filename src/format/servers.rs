//! Formats from server settings: `log_format` of nginx and `LogFormat` of Apache, together with included files. Here
//! formats of Apache are also translated into the language of `$name`, the only one templates understand.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// A format that has a name in the settings.
#[derive(Clone, PartialEq, Debug)]
pub struct Named {
    pub name: String,
    pub format: String,
    /// The file the reading began with.
    pub path: PathBuf,
}

/// No more settings files are read, and none is longer than this.
const FILES: usize = 1000;
const LONGEST: u64 = 1 << 20;

/// Where servers keep their settings.
pub fn usual() -> Vec<PathBuf> {
    [
        "/etc/nginx/nginx.conf",
        "/usr/local/etc/nginx/nginx.conf",
        "/opt/homebrew/etc/nginx/nginx.conf",
        "/usr/local/openresty/nginx/conf/nginx.conf",
        "/etc/apache2/apache2.conf",
        "/etc/apache2/httpd.conf",
        "/etc/httpd/conf/httpd.conf",
        "/usr/local/etc/httpd/httpd.conf",
        "/usr/local/etc/apache24/httpd.conf",
        "/opt/homebrew/etc/httpd/httpd.conf",
    ]
    .map(PathBuf::from)
    .to_vec()
}

/// All formats from these settings.
pub fn found(places: &[PathBuf]) -> Vec<Named> {
    places.iter().flat_map(|path| read(path)).collect()
}

enum Directive {
    Format(String, String),
    Include(String),
    /// Apache counts relative paths from this folder.
    Root(String),
}

/// All formats of the file and of what it includes. What cannot be read does not exist.
pub fn read(main: &Path) -> Vec<Named> {
    let mut found: Vec<Named> = Vec::new();
    let mut seen = HashSet::new();
    let mut root = main.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut queue = VecDeque::from([main.to_path_buf()]);
    while let Some(path) = queue.pop_front() {
        // a file that includes itself is read once
        let Ok(real) = path.canonicalize() else {
            continue;
        };
        if seen.len() >= FILES
            || !seen.insert(real)
            || !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= LONGEST)
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let has = |word: &str| memchr::memmem::find(&bytes, word.as_bytes()).is_some();
        if !["log_format", "LogFormat", "nclude"].into_iter().any(has) {
            continue;
        }
        for directive in directives(&String::from_utf8_lossy(&bytes)) {
            match directive {
                Directive::Format(name, format)
                    if !found.iter().any(|f| f.name == name && f.format == format) =>
                {
                    found.push(Named {
                        name,
                        format,
                        path: main.to_path_buf(),
                    })
                }
                Directive::Format(..) => {}
                Directive::Include(pattern) => queue.extend(glob(&root, &pattern)),
                Directive::Root(path) => root = path.into(),
            }
        }
    }
    found
}

/// The value of `line`: the format itself, a line of settings with it or a whole piece of settings. Returns the
/// formats and their names, if they are named.
pub fn given(text: &str) -> Vec<(String, String)> {
    let found: Vec<_> = directives(text)
        .into_iter()
        .filter_map(|d| {
            if let Directive::Format(name, format) = d {
                Some((name, format))
            } else {
                None
            }
        })
        .collect();
    if !found.is_empty() {
        return found;
    }
    // php-fpm: `access.format = "%R - ..."`; and just pieces in quotes
    let text = text.trim_matches(['\n', '\r']);
    let body = text
        .trim()
        .strip_prefix("access.format")
        .map_or(text.trim(), |rest| {
            rest.trim_start_matches([' ', '=', '\t'])
        });
    let quoted = body.starts_with('\'') || body.len() < text.trim().len();
    let format = if quoted {
        statements(body)
            .into_iter()
            .next()
            .unwrap_or_default()
            .concat()
    } else {
        text.replace("\\t", "\t")
    };
    vec![(String::new(), translate(format))]
}

/// A format of Apache and php-fpm in words `$name`; the others are returned as they are.
fn translate(format: String) -> String {
    if format.contains('$') || !format.contains('%') {
        format
    } else {
        apache(&format)
    }
}

fn apache(format: &str) -> String {
    let mut out = String::new();
    // in php-fpm %r is a path without a method, and there are no brackets around the time
    let fpm = format.contains("%R") || format.contains("%Q");
    let addressed = format.contains("%h") || format.contains("%a");
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => continue,
            '%' => {}
            c => {
                out.push(c);
                continue;
            }
        }
        // modifiers: `%>s`, `%<s`, `%!200,304{Referer}i`
        while chars
            .next_if(|c| matches!(c, '>' | '<' | '!' | ',') || c.is_ascii_digit())
            .is_some()
        {}
        let argument: String = if chars.next_if_eq(&'{').is_some() {
            chars.by_ref().take_while(|c| *c != '}').collect()
        } else {
            String::new()
        };
        let Some(code) = chars.next() else { break };
        if code == '^' {
            // `%^FB` and the like
            chars.nth(1);
        }
        let argument = argument.to_ascii_lowercase().replace('-', "_");
        let name = match (code, argument.as_str()) {
            ('%', _) => {
                out.push('%');
                continue;
            }
            ('h' | 'a' | 'R', _) => "remote_addr",
            ('i', "x_forwarded_for") if !addressed => "http_x_forwarded_for",
            ('t', "") if !fpm => {
                out.push_str("[$time]");
                continue;
            }
            ('t', _) => "time",
            // `"%m %r%Q%q"` is read as `"$request"`
            ('r', _) if fpm => match out.strip_suffix("${method} ").map(str::len) {
                Some(len) => {
                    out.truncate(len);
                    "request"
                }
                None => "url",
            },
            ('r', _) => "request",
            ('m', _) => "method",
            ('U', _) => "url",
            ('s', _) => "status",
            ('b' | 'B' | 'O', _) => "size",
            ('D', _) | ('T', "us") => "duration_us",
            ('F', _) | ('T', "ms") => "duration_ms",
            ('T', _) => "duration_s",
            ('d', "mili" | "milliseconds") if fpm => "duration_ms",
            ('d', "micro" | "microseconds") if fpm => "duration_us",
            ('d', _) if fpm => "duration_s",
            ('i', "user_agent") => "agent",
            ('i', "referer") => "referer",
            ('i', "host") | ('v' | 'V', "") => "host",
            ('l', _) => "logname",
            ('u', _) => "user",
            ('p', _) => "port",
            ('P', _) => "pid",
            ('I', _) => "received",
            ('X', _) => "connection",
            ('f', _) => "script",
            ('k', _) => "keepalive",
            ('L', _) => "log_id",
            ('M', _) => "memory",
            ('C', _) if argument.is_empty() => "cpu",
            ('H', _) => "protocol",
            ('A', _) => "server_ip",
            // a header with any name: this is the user's own field, even if the name is familiar
            (_, name) => {
                let own = code.to_string();
                out.push_str(&format!(
                    "${{{}:text}}",
                    if name.is_empty() { &own } else { name }
                ));
                continue;
            }
        };
        out.push_str(&format!("${{{name}}}"));
    }
    out
}

fn directives(text: &str) -> Vec<Directive> {
    let mut found = Vec::new();
    for words in statements(text) {
        match (words[0].as_str(), &words[1..]) {
            ("log_format", [name, parts @ ..]) if !parts.is_empty() => {
                let parts = if parts[0].starts_with("escape=") {
                    &parts[1..]
                } else {
                    parts
                };
                found.push(Directive::Format(name.clone(), translate(parts.concat())));
            }
            ("include", [pattern]) => found.push(Directive::Include(pattern.clone())),
            _ => {}
        }
    }
    // a directive of Apache ends together with the line
    for line in text
        .replace("\\\r\n", "")
        .replace("\\\n", "")
        .lines()
        .map(str::trim)
    {
        let Some((directive, rest)) = line.split_once([' ', '\t']).filter(|(d, _)| {
            matches!(
                *d,
                "LogFormat" | "Include" | "IncludeOptional" | "ServerRoot"
            )
        }) else {
            continue;
        };
        let Some(words) = statements(rest).into_iter().next() else {
            continue;
        };
        let first = words[0].clone();
        found.push(match directive {
            "LogFormat" => {
                Directive::Format(words.get(1).cloned().unwrap_or_default(), translate(first))
            }
            "ServerRoot" => Directive::Root(first),
            _ => Directive::Include(first),
        });
    }
    found
}

/// Directives of nginx settings by words: quotes and comments are taken off, borders of blocks do not matter.
fn statements(text: &str) -> Vec<Vec<String>> {
    let mut all = Vec::new();
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(first) = chars.next() {
        match first {
            c if c.is_whitespace() => {}
            ';' => all.push(std::mem::take(&mut words)),
            '{' | '}' => words.clear(),
            '#' => while chars.next_if(|c| *c != '\n').is_some() {},
            _ => {
                let mark = matches!(first, '\'' | '"').then_some(first);
                let mut word = String::new();
                let mut next = if mark.is_some() {
                    chars.next()
                } else {
                    Some(first)
                };
                while let Some(c) = next.filter(|c| Some(*c) != mark) {
                    match c {
                        '\\' => match chars.next() {
                            Some('t') => word.push('\t'),
                            Some('n') => word.push('\n'),
                            Some('r') => word.push('\r'),
                            Some(c @ ('"' | '\'' | '\\')) => word.push(c),
                            Some(c) => word.extend(['\\', c]),
                            None => {}
                        },
                        c => word.push(c),
                    }
                    // `{` after `$` is the name of a variable
                    if mark.is_none()
                        && chars
                            .peek()
                            .is_none_or(|n| n.is_whitespace() || *n == ';' || *n == '{' && c != '$')
                    {
                        break;
                    }
                    next = chars.next();
                }
                words.push(word);
            }
        }
    }
    all.push(words);
    all.retain(|words| !words.is_empty());
    all
}

/// Files by a pattern with `*` and `?` in any part of the path.
fn glob(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![root.to_path_buf()];
    for part in Path::new(pattern).components() {
        let part = part.as_os_str().to_string_lossy();
        if !part.contains(['*', '?']) {
            found.iter_mut().for_each(|path| path.push(&*part));
            continue;
        }
        let inside = |dir: &PathBuf| {
            let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| suits(part.as_bytes(), e.file_name().to_string_lossy().as_bytes()))
                .map(|e| e.path())
                .collect();
            names.sort();
            names
        };
        found = found.iter().flat_map(inside).take(FILES).collect();
    }
    found
}

fn suits(pattern: &[u8], name: &[u8]) -> bool {
    if name.first() == Some(&b'.') && pattern.first() != Some(&b'.') {
        return false;
    }
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, n));
            p += 1;
        } else if pattern.get(p).is_some_and(|c| *c == b'?' || *c == name[n]) {
            (p, n) = (p + 1, n + 1);
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            (p, n) = (at + 1, from + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directives_as_people_write_them() {
        let text = r#"
            http { # log_format old '$a';
                map $x $y { default 1; }
                log_format  main  '$remote_addr [$time_local] '   # комментарий; с точкой
                                  '"$request" ' "$status";
                log_format elk escape=json '{"ip":"$remote_addr",'
                    '"s":$status,"t":"${request_time}"}';
                log_format bare $remote_addr|${status}s;
                include conf.d/*.conf;
            }"#;
        let formats = given(text);
        let want = [
            ("main", r#"$remote_addr [$time_local] "$request" $status"#),
            (
                "elk",
                r#"{"ip":"$remote_addr","s":$status,"t":"${request_time}"}"#,
            ),
            ("bare", "$remote_addr|${status}s"),
        ];
        assert_eq!(formats, want.map(|(a, b)| (a.to_string(), b.to_string())));
        let one = |text: &str| given(text).remove(0).1;
        assert_eq!(
            one(r#"LogFormat "%h \"%r\" %>s" own"#),
            r#"${remote_addr} "${request}" ${status}"#
        );
        assert_eq!(
            one(r#"access.format = "%R \"%m %r\" %s""#),
            r#"${remote_addr} "${request}" ${status}"#
        );
        assert_eq!(one("'$remote_addr ' '$status'"), "$remote_addr $status");
        assert_eq!(
            one(r#"$remote_addr "$request""#),
            r#"$remote_addr "$request""#
        );
    }

    #[test]
    fn wildcards() {
        for (pattern, name, want) in [
            ("*.conf", "a.conf", true),
            ("*.conf", ".a.conf", false),
            ("*", "x", true),
            ("a*b*c", "aXbYbc", true),
            ("a*b*c", "aXbY", false),
            ("?.x", "a.x", true),
            ("?.x", ".x", false),
        ] {
            assert_eq!(
                suits(pattern.as_bytes(), name.as_bytes()),
                want,
                "{pattern} {name}"
            );
        }
    }
}
