//! Журнал запросов незнакомого вида. Назван только тот столбец, смысл которого доказан: статусы во всех строках,
//! единица или дробные секунды у времени, вид User-Agent. Остальные остаются с номером: `field 7`.

use super::meaning::{
    self, Dictionary, NO_DURATION, NO_SIZE, Record, Role, Unit, authority, method_id, unit,
};
use super::split::words::{self, WORDS, Word, is_agent, is_integer, is_prose};
use super::{Each, is_none, unescape};
use std::borrow::Cow;
use std::ops::Range;

/// Столбцы, которые смотрятся до и после запроса.
const AROUND: isize = 24;
/// Меньше строк ничего не говорят о столбце целиком.
const ENOUGH: usize = 10;

/// Где в строке запрос: одно слово в кавычках или метод, адрес и протокол отдельно.
#[derive(Clone, Copy)]
struct Http<'a> {
    method: &'a [u8],
    target: &'a [u8],
    from: usize,
    to: usize,
    /// Назван протокол, как это делают только серверы.
    whole: bool,
}

fn is_target(text: &[u8]) -> bool {
    text.starts_with(b"/") || text.starts_with(b"http://") || text.starts_with(b"https://")
}

fn http_at<'a>(words: &[Word<'a>], from: usize) -> Option<Http<'a>> {
    let text = words[from].text;
    let end = memchr::memchr2(b' ', b'\t', text).unwrap_or(text.len());
    let method = &text[..end];
    if method_id(method) == 0 {
        return None;
    }
    if end < text.len() {
        let rest = text[end..].trim_ascii();
        let protocol = memchr::memmem::rfind(rest, b" HTTP/");
        let target = rest[..protocol.unwrap_or(rest.len())].trim_ascii();
        let target = target
            .strip_prefix(b"\"")
            .and_then(|t| t.strip_suffix(b"\""))
            .unwrap_or(target);
        // без протокола это могут быть и слова сообщения
        let good = if protocol.is_some() {
            is_target(target) || target == b"*"
        } else {
            is_target(target) && !target.contains(&b' ')
        };
        return good.then_some(Http {
            method,
            target,
            from,
            to: from,
            whole: protocol.is_some(),
        });
    }
    let target = words
        .get(from + 1)
        .filter(|w| is_target(w.text) && w.name.is_empty())?
        .text;
    let whole = words
        .get(from + 2)
        .is_some_and(|w| w.text.starts_with(b"HTTP/"));
    Some(Http {
        method,
        target,
        from,
        to: from + 1 + whole as usize,
        whole,
    })
}

fn is_status(text: &[u8]) -> bool {
    text.len() == 3 && meaning::number(text).is_some_and(|v| meaning::is_status(v as u16))
}

fn no_status(text: &[u8]) -> bool {
    is_none(text) || matches!(text, b"0" | b"000")
}

/// После этих слов называют статус.
fn is_label(text: &[u8]) -> bool {
    matches!(
        text,
        b"responded" | b"returned" | b"status" | b"code" | b"completed" | b"from" | b"with"
    )
}

/// `1.2ms`, `3s`
fn has_unit(text: &[u8]) -> bool {
    text.first().is_some_and(u8::is_ascii_digit)
        && text.ends_with(b"s")
        && meaning::duration(text, Unit::Seconds).is_some()
}

/// Дробные секунды: три знака после точки и больше. Два знака бывают у степени сжатия, а миллиард это время суток.
fn fraction(text: &[u8]) -> Option<f64> {
    let dot = memchr::memchr(b'.', text)?;
    let good =
        is_integer(&text[..dot]) && is_integer(&text[dot + 1..]) && text.len() - dot > 3 && dot < 9;
    std::str::from_utf8(text)
        .ok()
        .filter(|_| good)?
        .parse()
        .ok()
}

/// Полный адрес страницы; у заголовка Origin пути нет.
fn is_page(text: &[u8]) -> bool {
    authority(text).is_some_and(|(_, path)| path != usize::MAX)
        || text.starts_with(b"android-app://")
}

/// Места столбцов: сколько слов от запроса, назад или вперёд.
#[derive(Clone, Copy, Default, Debug)]
pub struct Layout {
    /// Номер слова с запросом. Есть, только если в журнале почти одни запросы.
    request: Option<usize>,
    status: Option<isize>,
    size: Option<isize>,
    duration: Option<(isize, Unit)>,
    client: Option<isize>,
    agent: Option<isize>,
    referer: Option<isize>,
}

struct Line<'a> {
    words: Vec<Word<'a>>,
    http: Http<'a>,
}

impl<'a> Line<'a> {
    /// `request`: номер слова, где запрос стоит в остальных строках.
    fn new(words: Vec<Word<'a>>, request: Option<usize>) -> Result<Self, Vec<Word<'a>>> {
        let found: Vec<Http> = (0..words.len())
            .filter_map(|at| http_at(&words, at))
            .take(4)
            .collect();
        let http = found
            .iter()
            .find(|h| Some(h.from) == request)
            // тело запроса само бывает похоже на запрос, но статус стоит не за ним
            .or_else(|| {
                found
                    .iter()
                    .find(|h| words.get(h.to + 1).is_some_and(|w| is_status(w.text)))
            })
            .or_else(|| found.iter().find(|h| h.whole))
            .or(found.first())
            .copied();
        match http {
            Some(http) => Ok(Line { words, http }),
            None => Err(words),
        }
    }

    fn index(&self, place: isize) -> Option<usize> {
        let at = place
            + if place > 0 {
                self.http.to
            } else {
                self.http.from
            } as isize;
        usize::try_from(at).ok().filter(|at| *at < self.words.len())
    }

    fn word(&self, place: isize) -> Option<&Word<'a>> {
        self.words.get(self.index(place)?)
    }

    fn text(&self, place: isize) -> &'a [u8] {
        self.word(place).map_or(b"", |w| w.text)
    }

    /// Между запросом и этим местом только столбцы. `strict`: и ни одного числа, которое само могло бы им быть.
    fn is_near(&self, place: isize, strict: bool) -> bool {
        let between = if place > 0 { 1..place } else { place + 1..0 };
        between.filter_map(|at| self.word(at)).all(|w| {
            (is_label(w.text) || !is_prose(w))
                && !(strict && w.name.is_empty() && is_integer(w.text))
        })
    }
}

type Test<'t> = &'t dyn Fn(&[u8]) -> bool;

/// Находит столбцы по всем строкам сразу.
fn learn(lines: &[Line]) -> Layout {
    let mut layout = Layout::default();
    // в девяти строках из десяти
    let most = |test: &dyn Fn(&Line) -> bool| {
        lines.iter().filter(|r| test(r)).count() * 10 >= lines.len() * 9
    };
    let once = |place: isize, test: Test| {
        lines
            .iter()
            .any(|r| r.word(place).is_some_and(|w| test(w.text)))
    };
    let column = |place: isize, test: Test| {
        once(place, test)
            && most(&|r| {
                r.word(place)
                    .is_some_and(|w| test(w.text) || is_none(w.text))
            })
    };
    let along = || (-AROUND..0).chain(1..=AROUND);
    let few = lines.len() < ENOUGH;

    let statuses = |place: isize, empty: bool| {
        let suits = |r: &Line| {
            r.word(place)
                .is_some_and(|w| is_status(w.text) || empty && no_status(w.text))
                && r.is_near(place, few)
        };
        once(place, &is_status)
            && lines.iter().filter(|r| suits(r)).count() * 20 >= lines.len() * 19
    };
    // ближние раньше, при равном расстоянии тот, что после запроса
    let near = || (1..=AROUND).flat_map(|d| [d, -d]);
    // свой статус есть всегда, а статус соседнего сервера бывает пустым
    layout.status = near()
        .find(|p| statuses(*p, false))
        .or_else(|| near().find(|p| statuses(*p, true)));

    let bytes = |text: &[u8]| text.strip_suffix(b"B").is_some_and(is_integer);
    layout.size = along().find(|p| column(*p, &bytes)).or_else(|| {
        // за статусом стоит размер, если это единственное целое: два подряд не различить
        let place = layout.status.filter(|s| *s > 0)? + 1;
        let named = |place| {
            lines
                .iter()
                .any(|r| r.word(place).is_some_and(|w| !w.name.is_empty()))
        };
        (column(place, &is_integer)
            && !named(place)
            && (named(place + 1) || !once(place + 1, &is_integer)))
        .then_some(place)
    });

    layout.duration = along()
        .find(|p| column(*p, &has_unit))
        .map(|p| (p, Unit::Seconds))
        .or_else(|| {
            let split = |p: &isize| {
                *p != -1
                    && most(&|r| {
                        r.text(*p).first().is_some_and(u8::is_ascii_digit)
                            && unit(r.text(p + 1)).is_some()
                    })
            };
            let place = along().find(split)?;
            lines
                .iter()
                .find_map(|r| unit(r.text(place + 1)))
                .map(|unit| (place, unit))
        });
    if layout.duration.is_none() {
        let named = |p: isize| {
            lines
                .iter()
                .any(|r| r.word(p).is_some_and(|w| !w.name.is_empty()))
        };
        let timed: Vec<isize> = along()
            .filter(|p| column(*p, &|text| fraction(text).is_some()) && !named(*p))
            .collect();
        let value = |r: &Line, p: isize| fraction(r.text(p)).unwrap_or(0.0);
        // время ответа не меньше любой своей части: подключения, ожидания соседнего сервера
        layout.duration = timed
            .iter()
            .find(|p| most(&|r| timed.iter().all(|other| value(r, **p) >= value(r, *other))))
            .map(|p| (*p, Unit::Seconds));
    }

    let addresses: Vec<isize> = along().filter(|p| column(*p, &meaning::is_ip)).collect();
    // адрес самого сервера во всех строках один
    let varies = |p: &&isize| lines.iter().any(|r| r.text(**p) != lines[0].text(**p));
    layout.client = addresses.iter().find(varies).or(addresses.first()).copied();

    let mostly = |place: isize, test: Test| {
        let mut texts = lines
            .iter()
            .map(|r| r.text(place))
            .filter(|t| !is_none(t))
            .map(test);
        let (good, all) = texts
            .by_ref()
            .fold((0, 0), |(good, all), is| (good + is as usize, all + 1));
        good > 0 && good * 10 >= all * 8
    };
    layout.agent = along().find(|p| mostly(*p, &is_agent));
    layout.referer = along().find(|p| mostly(*p, &is_page));
    layout
}

impl Layout {
    pub fn of(sample: &[Vec<u8>]) -> Option<Layout> {
        let lines: Vec<Line> = sample
            .iter()
            .filter_map(|line| Line::new(words::split(line), None).ok())
            .collect();
        if lines.len() < ENOUGH {
            return None;
        }
        let at = |place: usize| lines.iter().filter(|r| r.http.from == place).count();
        let place = (0..WORDS).max_by_key(|place| at(*place))?;
        let layout = Layout {
            request: Some(place).filter(|p| at(*p) * 10 >= sample.len() * 9),
            ..learn(&lines)
        };
        // строки разного вида: каждая читается сама
        (layout.request.is_some() || layout.status.is_some()).then_some(layout)
    }
}

/// Может ли строка быть запросом: в ней метод рядом с адресом, или все строки журнала это запросы.
/// Дешёвая проверка до деления на слова.
pub fn is_possible(line: &[u8], layout: Option<&Layout>) -> bool {
    if layout.is_some_and(|l| l.request.is_some()) {
        return true;
    }
    let edge = |c: u8| matches!(c, b' ' | b'"' | b'|' | b'\t');
    // `at` это всегда начало слова: каждое слово смотрится один раз, сколько бы в нём ни было `/`
    let mut at = 0;
    while let Some(slash) =
        memchr::memchr(b'/', line.get(at..).unwrap_or_default()).map(|len| at + len)
    {
        let from = line[at..slash]
            .iter()
            .rposition(|c| edge(*c))
            .map_or(at, |i| at + i + 1);
        // метод стоит рядом: дальше назад смотреть незачем
        let near = from.saturating_sub(40);
        if (from == slash || line[from..].starts_with(b"http"))
            && let Some(end) = line[near..from]
                .iter()
                .rposition(|c| !edge(*c))
                .map(|i| near + i + 1)
        {
            let start = end
                - line[near..end]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_ascii_uppercase())
                    .count();
            if method_id(&line[start..end]) != 0 {
                return true;
            }
        }
        at = memchr::memchr2(b' ', b'"', &line[slash..]).map_or(line.len(), |len| slash + len + 1);
    }
    false
}

/// Прочитанная строка и биты слов, у которых нашлось имя.
struct Read<'a> {
    words: Vec<Word<'a>>,
    record: Record<'a>,
    used: u64,
}

/// `leveled`: у строки есть уровень, значит, это запись приложения, если только рядом с запросом нет статуса.
fn read<'a>(
    line: &'a [u8],
    layout: Option<&Layout>,
    dictionary: &Dictionary,
    leveled: bool,
) -> Option<Read<'a>> {
    let request = layout.and_then(|l| l.request);
    let mut record = Record {
        request: true,
        ..Record::default()
    };
    let line = match Line::new(words::split(line), request) {
        Ok(line) => line,
        // сервер не разобрал запрос: на его месте в кавычках мусор
        Err(words) => {
            let from = request.filter(|at| words.get(*at).is_some_and(|w| !w.bare))?;
            record.bad_request = true;
            Line {
                words,
                http: Http {
                    method: b"",
                    target: b"",
                    from,
                    to: from,
                    whole: false,
                },
            }
        }
    };
    // статус не в одном и том же столбце: пустые значения между ними не видны, и строка читается сама
    let layout = match layout {
        Some(layout) if layout.status.is_some() => *layout,
        layout => {
            let own = learn(std::slice::from_ref(&line));
            layout.map_or(own, |l| Layout {
                status: own.status,
                size: own.size,
                duration: l.duration.or(own.duration),
                client: l.client.or(own.client),
                agent: own.agent,
                referer: own.referer,
                ..*l
            })
        }
    };
    record.method = Cow::Borrowed(line.http.method);
    record.target = unescape(line.http.target);
    let mut used = (line.http.from..=line.http.to).fold(0u64, |used, at| used | 1 << at);
    let take = |place: Option<isize>, test: Test| {
        place
            .and_then(|p| line.index(p))
            .map(|at| (at, line.words[at].text))
            .filter(|(_, text)| test(text))
    };
    if let Some((at, text)) = take(layout.status, &is_status) {
        record.status = meaning::number(text).unwrap_or(0) as u16;
        used |= 1 << at;
    }
    if let Some((at, text)) = take(layout.size, &|text| {
        is_integer(text.strip_suffix(b"B").unwrap_or(text))
    }) {
        record.size = meaning::number(text.strip_suffix(b"B").unwrap_or(text)).unwrap_or(NO_SIZE);
        used |= 1 << at;
    }
    if let Some((place, bare)) = layout.duration
        && let Some((at, text)) = take(Some(place), &|text| meaning::duration(text, bare).is_some())
    {
        record.duration = meaning::duration(text, bare).unwrap_or(NO_DURATION);
        used |= 1 << at
            | line
                .index(place + 1)
                .filter(|at| unit(line.words[*at].text).is_some())
                .map_or(0, |at| 1 << at);
    }
    if let Some((at, text)) = take(layout.client, &meaning::is_ip) {
        record.client = meaning::client(Cow::Borrowed(text));
        // из списка адресов взят только первый
        used |= !text.contains(&b',') as u64 * (1 << at);
    }
    for (place, field) in [
        (layout.agent, &mut record.agent),
        (layout.referer, &mut record.referer),
    ] {
        if let Some((at, text)) = take(place, &|text| !is_none(text)) {
            *field = unescape(text);
            used |= 1 << at;
        }
    }
    // имя рядом со значением надёжнее места
    for (at, word) in line
        .words
        .iter()
        .enumerate()
        .filter(|(_, w)| !w.name.is_empty() && !is_none(w.text))
    {
        let text = word.text;
        let Some(alias) = dictionary.find(word.name) else {
            continue;
        };
        match alias.role {
            Role::Status if record.status == 0 && is_status(text) => {
                record.status = meaning::number(text).unwrap_or(0) as u16
            }
            Role::Size if record.size == NO_SIZE && is_integer(text) => {
                record.size = meaning::number(text).unwrap_or(NO_SIZE)
            }
            Role::Duration if record.duration == NO_DURATION => {
                record.duration =
                    meaning::duration(text, alias.unit(text, None)).unwrap_or(NO_DURATION)
            }
            Role::Agent if record.agent.is_empty() => record.agent = unescape(text),
            Role::Referer if record.referer.is_empty() => record.referer = unescape(text),
            Role::Host if record.host.is_empty() => record.host = unescape(text),
            _ => continue,
        }
        used |= 1 << at;
    }
    // полный адрес без протокола в строке с уровнем: приложение само ходило по этому адресу
    let outgoing = leveled && !line.http.whole && !line.http.target.starts_with(b"/");
    (record.status != 0 && !outgoing || request.is_some() && !leveled && line.http.whole).then_some(
        Read {
            words: line.words,
            record,
            used,
        },
    )
}

pub fn parse<'a>(
    line: &'a [u8],
    layout: Option<&Layout>,
    dictionary: &Dictionary,
    leveled: bool,
) -> Option<Record<'a>> {
    read(line, layout, dictionary, leveled).map(|r| r.record)
}

/// Столбцы, которым имя не нашлось: под именем рядом со значением или под номером. `time`: где в строке время.
pub fn fields(
    line: &[u8],
    layout: Option<&Layout>,
    dictionary: &Dictionary,
    time: Range<usize>,
    each: &mut Each,
) {
    if let Some(read) = read(line, layout, dictionary, false) {
        words::rest(
            &read.words,
            |at, word| {
                read.used >> at & 1 != 0
                    || word.at < time.end && word.at + word.text.len() > time.start
            },
            each,
        );
    }
}
