//! Поток загрузки: выбирает формат, разбирает файл всеми ядрами, потом следит за новыми строками.

use super::batch::{Batch, Parser};
use super::file::{self, read_at};
use super::follow::{Facts, Follow, SETTLED, Step, Tail};
use super::open::{self, Input, Opened, Spool};
use super::{InOrder, parallel};
use crate::config::Config;
use crate::format::detect::{coverage, detect};
use crate::format::{Reader, line_at, time::Zone};
use anyhow::Result;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant, SystemTime};

/// Сколько строк прочитать, прежде чем следить за новыми.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Count {
    New,
    All,
    Last(u64),
}

/// Что и как читать.
#[derive(Clone)]
pub struct Options {
    pub input: Input,
    pub count: Count,
    pub config: Arc<Config>,
    /// Формат, если его выбрал человек.
    pub preset: Option<String>,
    /// Следить за файлом после загрузки.
    pub follow: bool,
}

pub enum Event {
    Reader(Arc<Reader>),
    Source {
        base: u64,
        file: Arc<File>,
        truncated: bool,
    },
    /// Сколько байт предстоит прочитать.
    Total(u64),
    Batch(Box<Batch>),
    /// Последняя строка была недописана и сейчас придёт целиком: всё с этого смещения нужно убрать.
    Retract(u64),
    /// Прочитано не всё, и вот почему.
    Warning(String),
    /// Прежние данные прочитаны.
    Loaded,
    /// Новых строк больше не будет.
    Ended,
    Failed(String),
}

/// Канал от загрузки. Поток загрузки останавливается, когда это значение исчезает.
pub struct Loading {
    /// Разобранное приходит в любом порядке, поэтому с номером.
    events: Receiver<(Option<u64>, Event)>,
    _stop: Sender<()>,
    parsed: InOrder<Event>,
}

impl Loading {
    /// `None`: за это время ничего не пришло.
    pub fn next(&mut self, wait: Duration) -> Option<Event> {
        let until = Instant::now() + wait;
        loop {
            if let Some(event) = self.parsed.take() {
                return Some(event);
            }
            match if wait.is_zero() {
                self.events.try_recv().ok()?
            } else {
                self.events
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                    .ok()?
            } {
                (Some(number), event) => self.parsed.put(number, event),
                (None, event) => return Some(event),
            }
        }
    }
}

/// Больше памяти уходит на буферы, а быстрее не становится: проверены 256 КБ, 1 и 4 МБ.
const CHUNK: u64 = 1 << 20;
/// Больше записей не открывается.
const MOST: usize = u32::MAX as usize - 1;
const POLL: Duration = Duration::from_millis(50);
/// Меньше строк недостаточно, чтобы окончательно выбрать формат.
const SURE: usize = 20;

pub fn start(options: Options, zone: Zone) -> Result<Loading> {
    let opened = open::open(&options.input)?;
    let (sender, events) = sync_channel(super::threads() * 2);
    let (stop, stopped) = channel();
    std::thread::Builder::new()
        .name("loader".into())
        .spawn(move || {
            let failed = sender.clone();
            let mut loader = Loader {
                sender,
                stopped,
                options,
                zone,
                number: 0,
                reader: Arc::default(),
                sure: false,
                records: AtomicUsize::new(0),
            };
            if let Err(Stop::Failed(text)) = loader.run(opened) {
                let _ = failed.send((None, Event::Failed(text)));
            }
        })?;
    Ok(Loading {
        events,
        _stop: stop,
        parsed: InOrder::default(),
    })
}

enum Stop {
    /// Программа закрывается.
    Closed,
    Failed(String),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Failed(e.to_string())
    }
}

struct Loader {
    sender: SyncSender<(Option<u64>, Event)>,
    stopped: Receiver<()>,
    options: Options,
    zone: Zone,
    /// Номер следующей пачки.
    number: u64,
    reader: Arc<Reader>,
    /// Формат выбран по достаточному числу строк.
    sure: bool,
    /// Сколько записей разобрано: номер записи занимает 32 бита.
    records: AtomicUsize,
}

/// Файл, который сейчас читается.
struct Current {
    file: Arc<File>,
    base: u64,
    follow: Follow,
    /// Последние разобранные байты: по ним видно, что файл переписан на месте.
    print: Vec<u8>,
    /// Размер и время изменения в прошлый раз: пока они те же, байты сравнивать незачем.
    seen: Option<(u64, SystemTime)>,
}

impl Current {
    fn new(file: File, base: u64) -> Self {
        Current {
            file: Arc::new(file),
            base,
            follow: Follow::new(0),
            print: Vec::new(),
            seen: None,
        }
    }

    fn remember(&mut self) -> io::Result<()> {
        // новый журнал бывает похож на старый до последней сотни байт: отличие ищется на многих строках
        let len = self.follow.at.min(16 << 10);
        self.print.resize(len as usize, 0);
        read_at(&self.file, &mut self.print, self.follow.at - len)?;
        Ok(())
    }

    fn is_rewritten(&self) -> io::Result<bool> {
        let mut now = vec![0; self.print.len()];
        // во время загрузки здесь ещё прежнее место
        read_at(
            &self.file,
            &mut now,
            self.follow.at - self.print.len() as u64,
        )?;
        Ok(now != self.print)
    }
}

impl Loader {
    fn send(&self, event: Event) -> Result<(), Stop> {
        self.sender.send((None, event)).map_err(|_| Stop::Closed)
    }

    /// Пауза, которую прерывает выход из программы.
    fn pause(&self) -> Result<(), Stop> {
        match self.stopped.recv_timeout(POLL) {
            Err(RecvTimeoutError::Timeout) => Ok(()),
            _ => Err(Stop::Closed),
        }
    }

    fn run(&mut self, Opened { file, path, spool }: Opened) -> Result<(), Stop> {
        let mut current = Current::new(file, 0);
        self.send(Event::Source {
            base: 0,
            file: current.file.clone(),
            truncated: false,
        })?;
        if let Some(spool) = &spool {
            self.fill(&current, spool)?;
        }
        let end = current.file.metadata()?.len();
        self.detect(&current.file, end)?;
        let follow = self.options.follow;
        let start = match self.options.count {
            Count::All => 0,
            // архив и stdin смотрят целиком: «только новых строк» у них нет
            Count::New if follow && spool.is_some() => 0,
            // где конец у живого потока, неизвестно: он читается как идёт
            Count::Last(_) if follow && spool.as_ref().is_some_and(|spool| !spool.archive) => 0,
            Count::New if !follow => end,
            Count::New => file::last_line_end(&current.file, 0, end)?,
            Count::Last(count) => file::lines_back(&current.file, 0, end, count)?,
        };
        current.follow = Follow::new(start);
        current.remember()?;
        self.send(Event::Total(end - start))?;
        let mut loaded = false;
        loop {
            // признак читается до данных: иначе последние строки можно пропустить
            let done = spool
                .as_ref()
                .map_or(!follow, |s| s.done.load(Ordering::Acquire));
            let facts = self.facts(&mut current, path.as_deref(), done, spool.is_some())?;
            match current.follow.step(&facts) {
                Step::Wait => {}
                step => {
                    self.perform(step, &mut current, &facts, path.as_deref())?;
                    continue;
                }
            }
            if let Some(text) = spool.as_ref().filter(|_| done).and_then(|s| s.failed.get()) {
                self.send(Event::Warning(text.clone()))?;
            }
            if !loaded && (done || spool.as_ref().is_none_or(|s| !s.archive)) {
                loaded = true;
                self.send(Event::Loaded)?;
            }
            if done {
                return self.send(Event::Ended);
            }
            self.pause()?;
        }
    }

    /// Ждёт от архива столько, чтобы хватило на выбор формата, а если нужны последние строки, то весь архив.
    fn fill(&self, current: &Current, spool: &Spool) -> Result<(), Stop> {
        let enough = match self.options.count {
            Count::Last(_) if spool.archive || !self.options.follow => u64::MAX,
            Count::New if !self.options.follow => u64::MAX,
            _ if spool.archive => 256 << 10,
            _ => 1,
        };
        while !spool.done.load(Ordering::Acquire) && current.file.metadata()?.len() < enough {
            self.pause()?;
        }
        Ok(())
    }

    /// Выбирает формат. Пока строк мало, выбор повторяется с каждой новой порцией.
    fn detect(&mut self, file: &File, len: u64) -> Result<(), Stop> {
        let (head, tail) = file::sample(file, len)?;
        let mut clock = file::clock(file, self.zone.clone());
        let (good, all) = coverage(&self.reader, &head, &mut clock);
        self.sure = memchr::memchr_iter(b'\n', &head).count() >= SURE;
        if all == 0 || good < all {
            self.reader = Arc::new(detect(
                &head,
                &tail,
                &self.options.config,
                self.options.preset.as_deref(),
                &mut clock,
            ));
            self.send(Event::Reader(self.reader.clone()))?;
        }
        Ok(())
    }

    /// Всё, что нужно знать о файле, чтобы решить, что делать дальше.
    fn facts(
        &mut self,
        current: &mut Current,
        path: Option<&Path>,
        done: bool,
        spooled: bool,
    ) -> Result<Facts, Stop> {
        let meta = current.file.metadata()?;
        let (len, at) = (meta.len(), current.follow.at);
        let modified = meta.modified().ok();
        let seen = modified.map(|time| (len, time));
        let changed = seen.is_none() || current.seen != seen;
        current.seen = seen;
        // файл давно не меняли: последняя строка без перевода уже не допишется
        let idle =
            !spooled && modified.is_some_and(|time| time.elapsed().is_ok_and(|age| age > SETTLED));
        // пока на месте файла ничего нет, ждём
        let replaced = path
            .is_some_and(|path| file::is_same_file(path, file::identity(&meta)) == Some(false))
            && self.options.follow;
        let mut facts = Facts {
            len,
            line: at,
            record: at,
            now: Instant::now(),
            rewritten: len >= at && changed && current.is_rewritten()?,
            last: done || idle,
            replaced,
        };
        let known =
            matches!(current.follow.tail, Tail::Growing { len: before, .. } if before == len);
        if len > at && !known && !facts.rewritten {
            let from = current.follow.start();
            facts.line = file::last_line_end(&current.file, from, len)?;
            if facts.line > from && !self.sure {
                self.detect(&current.file, len)?;
            }
            facts.record = self.complete(&current.file, from, facts.line)?;
        }
        Ok(facts)
    }

    fn perform(
        &mut self,
        step: Step,
        current: &mut Current,
        facts: &Facts,
        path: Option<&Path>,
    ) -> Result<(), Stop> {
        match step {
            Step::Wait => {}
            Step::Read { from, to } => {
                if !self.sure {
                    self.detect(&current.file, facts.len)?;
                }
                self.load(current, from, to)?;
                current.remember()?;
            }
            Step::Retract { from } => {
                self.sender
                    .send((Some(self.number), Event::Retract(current.base + from)))
                    .map_err(|_| Stop::Closed)?;
                self.number += 1;
                current.remember()?;
            }
            Step::Restart { truncated } => {
                let file = match path.filter(|_| !truncated) {
                    None => current.file.try_clone()?,
                    // пока открывали, файл могли убрать снова
                    Some(path) => match File::open(path) {
                        Ok(file) => file,
                        Err(_) => return self.pause(),
                    },
                };
                // смещения нового файла начинаются после всех прежних
                let base = current.base + facts.len.max(current.follow.at) + 1;
                *current = Current::new(file, base);
                self.sure = false;
                self.send(Event::Source {
                    base,
                    file: current.file.clone(),
                    truncated,
                })?;
            }
        }
        Ok(())
    }

    /// Разбирает кусок файла всеми потоками.
    fn load(&mut self, current: &Current, from: u64, to: u64) -> Result<(), Stop> {
        let (file, base) = (&current.file, current.base);
        let cuts = self.cuts(file, from, to)?;
        let results = parallel(cuts.len() - 1, |numbers| -> Result<(), Stop> {
            let mut parser = Parser::new(
                self.reader.clone(),
                self.options.config.checks.clone(),
                file::clock(file, self.zone.clone()),
            );
            let mut buffer = Vec::new();
            for index in numbers {
                let (from, to) = (cuts[index], cuts[index + 1]);
                buffer.resize((to - from) as usize, 0);
                let read = read_at(file, &mut buffer, from)?;
                let batch = parser.parse(&buffer[..read], base + from);
                let count = batch.rows.len() + batch.orphans.len();
                if self.records.fetch_add(count, Ordering::Relaxed) + count > MOST {
                    return Err(Stop::Failed(format!(
                        "The log has more than {MOST} records, open its last part with --count"
                    )));
                }
                self.sender
                    .send((
                        Some(self.number + index as u64),
                        Event::Batch(Box::new(batch)),
                    ))
                    .map_err(|_| Stop::Closed)?;
            }
            Ok(())
        });
        self.number += cuts.len() as u64 - 1;
        results.into_iter().collect()
    }

    /// Границы кусков: начала строк, и не внутри записи из нескольких строк.
    fn cuts(&self, file: &File, start: u64, end: u64) -> io::Result<Vec<u64>> {
        let mut clock = file::clock(file, self.zone.clone());
        let mut cuts = vec![start];
        let mut at = start + CHUNK;
        while at < end {
            let mut cut = file::next_line(file, at, end)?;
            if self.reader.is_long() && cut < end {
                let mut previous: Option<Vec<u8>> = None;
                while cut < end {
                    let next = file::next_line(file, cut, end)?;
                    let mut line = vec![0; (next - cut).min(CHUNK) as usize];
                    let read = read_at(file, &mut line, cut)?;
                    line.truncate(line[..read].trim_ascii_end().len());
                    if previous
                        .is_some_and(|previous| self.reader.is_border(&previous, &line, &mut clock))
                    {
                        break;
                    }
                    (previous, cut) = (Some(line), next);
                }
            }
            if cut < end {
                cuts.push(cut);
            }
            at = cut.max(at) + CHUNK;
        }
        cuts.push(end);
        Ok(cuts)
    }

    /// Последняя запись из нескольких строк ещё может дописываться: ответ это место до неё.
    fn complete(&self, file: &File, from: u64, end: u64) -> io::Result<u64> {
        if !self.reader.is_long() || end <= from {
            return Ok(end);
        }
        let start = from.max(end.saturating_sub(CHUNK));
        let mut data = vec![0; (end - start) as usize];
        let read = read_at(file, &mut data, start)?;
        let data = &data[..read];
        // от конца к началу: первая же граница записей и есть начало последней
        let begins = |end: usize| {
            memchr::memrchr(b'\n', &data[..end.saturating_sub(1)]).map_or(0, |at| at + 1)
        };
        let mut line = begins(data.len());
        if !self.reader.is_open(line_at(data, line).0) {
            return Ok(end);
        }
        let mut clock = file::clock(file, self.zone.clone());
        while line > 0 {
            let previous = begins(line);
            if self
                .reader
                .is_border(line_at(data, previous).0, line_at(data, line).0, &mut clock)
            {
                return Ok(start + line as u64);
            }
            line = previous;
        }
        Ok(if start == from { from } else { end })
    }
}
