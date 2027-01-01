//! The real program in a pseudoterminal: start, keys, exit, errors, reading standard input.

mod common;

use common::{log, temp};
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn size(value: u16) -> std::num::NonZero<u16> {
    std::num::NonZero::new(value).unwrap()
}

const BIN: &str = env!("CARGO_BIN_EXE_logutil");

struct Terminal {
    screen: vt100::Parser,
    output: Receiver<Vec<u8>>,
    raw: Vec<u8>,
    keys: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Terminal {
    fn run(command: &str, args: &[&str], dir: &Path) -> Terminal {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 40,
                cols: 130,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut builder = CommandBuilder::new(command);
        builder.args(args);
        builder.cwd(dir);
        builder.env("TERM", "xterm-256color");
        builder.env("TZ", "UTC");
        // tests do not see the developer's own `.logutil.toml`
        builder.env("HOME", dir);
        builder.env("USERPROFILE", dir);
        // the owner's clipboard is not touched: over SSH copying goes to the terminal
        builder.env("SSH_TTY", "/dev/test");
        let child = pair.slave.spawn_command(builder).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let (sender, output) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 1 << 16];
            while let Ok(n @ 1..) = reader.read(&mut buffer) {
                if sender.send(buffer[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Terminal {
            screen: vt100::Parser::new(size(40), size(130), 0),
            output,
            raw: Vec::new(),
            keys: pair.master.take_writer().unwrap(),
            child,
            master: pair.master,
        }
    }

    fn open(args: &[&str], dir: &Path) -> Terminal {
        Self::run(BIN, args, dir)
    }

    fn text(&self) -> String {
        self.screen.screen().contents()
    }

    fn wait(&mut self, what: &str) -> &mut Self {
        self.until(what, |t| t.text().contains(what))
    }

    fn until(&mut self, what: &str, ready: impl Fn(&Terminal) -> bool) -> &mut Self {
        let end = Instant::now() + Duration::from_secs(20);
        while !ready(self) {
            match self
                .output
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(bytes) => {
                    self.screen.process(&bytes);
                    self.raw.extend(bytes);
                }
                Err(_) => panic!("never happened: {what}\n{}", self.text()),
            }
        }
        self
    }

    fn keys(&mut self, keys: &str) -> &mut Self {
        self.keys.write_all(keys.as_bytes()).unwrap();
        self.keys.flush().unwrap();
        self
    }

    /// The exit code; the terminal is back in its previous state.
    fn end(mut self) -> (u32, String) {
        self.until("the terminal is restored", |t| {
            let raw = String::from_utf8_lossy(&t.raw);
            raw.contains("\x1b[?1049l")
                && raw.contains("\x1b[?1000l")
                && raw.contains("\x1b[?2004l")
                && !t.screen.screen().hide_cursor()
        });
        let code = self.child.wait().unwrap().exit_code();
        // the program closed the terminal: it is read to the end, not to the first silence
        while let Ok(bytes) = self.output.recv() {
            self.screen.process(&bytes);
        }
        (code, self.text())
    }
}

#[test]
fn a_whole_session() {
    let dir = temp();
    let path = dir.path().join("web.log");
    std::fs::copy(log("nginx.timed.log"), &path).unwrap();
    let mut terminal = Terminal::open(&["web.log", "--count", "-1"], dir.path());
    terminal
        .wait("200 requests")
        .wait("LIVE")
        .wait("Top clients")
        .wait("10.77.1.1");
    for (key, sign) in [
        ("2", "newest first"),
        ("3", "Its requests"),
        ("4", "By "),
        ("5", "Weeks"),
        ("6", "Suspicious clients"),
        ("7", "p99"),
        ("8", "Error codes"),
        ("9", "Googlebot"),
        ("\t", "Protocol"),
        ("\t", "Top URLs"),
        ("\x1b[Z", "Protocol"),
        ("\x1b[Z", "Addresses of"),
    ] {
        terminal.keys(key).wait(sign);
    }
    terminal
        .keys("?")
        .wait("Shift+Tab")
        .wait("Ctrl+B")
        .keys("\x1b")
        .until("help is closed", |t| !t.text().contains("Ctrl+B"));
    terminal
        .keys("2/union")
        .wait("/union█")
        .keys("\r")
        .wait(" found");
    terminal
        .keys("\r")
        .wait("Attack")
        .wait("SQL injection")
        .keys("\x1b")
        .wait("/union")
        .until("the record is closed", |t| !t.text().contains("Attack"))
        .keys("\x1b")
        .until("the search is cleared", |t| !t.text().contains("/union"));
    // over SSH copying goes to the terminal
    terminal.keys("y").wait("Sent to the terminal clipboard");
    assert!(String::from_utf8_lossy(&terminal.raw).contains("\x1b]52;c;"));
    // an added line is visible without keys
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"192.0.2.9 - - [31/Dec/2026:23:00:00 +0000] \"GET /appended HTTP/1.1\" 200 1 \"-\" \"x\" rt=0.001 uct=- urt=-\n").unwrap();
    terminal.wait("/appended").wait("201 requests");
    // the size changes on the fly
    for (rows, cols, sign) in [
        (24, 80, "201 requests"),
        (8, 30, "2 List"),
        (50, 180, "201 requests"),
    ] {
        terminal
            .screen
            .screen_mut()
            .set_size(size(rows), size(cols));
        terminal
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        terminal.wait(sign);
    }
    terminal.keys("q");
    assert_eq!(terminal.end().0, 0);
}

#[test]
fn control_c_and_quit_while_loading() {
    let dir = temp();
    let path = dir.path().join("big.log");
    let part = std::fs::read(log("nginx.combined.log")).unwrap();
    let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    for _ in 0..600 {
        file.write_all(&part).unwrap();
    }
    drop(file);
    for key in ["\x03", "q"] {
        let mut terminal = Terminal::open(&["big.log", "--count=-1"], dir.path());
        terminal.wait("big.log").keys(key);
        assert_eq!(terminal.end().0, 0);
    }
}

#[test]
fn picker_to_screen_and_to_console() {
    let dir = temp();
    std::fs::copy(log("caddy.json.log"), dir.path().join("caddy.log")).unwrap();
    let mut terminal = Terminal::open(&["--count=-1"], dir.path());
    terminal.wait("choose a log").wait("lines match").keys("\r");
    terminal.wait("requests").wait("Top clients").keys("q");
    assert_eq!(terminal.end().0, 0);
    // printing from the window for choosing: the table stays in the ordinary terminal
    let mut terminal = Terminal::open(&["--show", "ip", "--top", "3"], dir.path());
    terminal.wait("lines match").keys("\r");
    let (code, text) = terminal.end();
    assert_eq!(code, 0);
    assert!(
        text.contains("Top 3 IPs") && text.contains("10.77.1.1"),
        "{text}"
    );
    // the settings name a file, and a named folder opens the choice anyway
    std::fs::write(
        dir.path().join(".logutil.toml"),
        "[options]\nfile = \"caddy.log\"\n",
    )
    .unwrap();
    let mut terminal = Terminal::open(&["."], dir.path());
    // which settings file is in force is visible both here and on the screen
    terminal
        .wait("choose a log   ~/.logutil.toml")
        .wait("caddy.log")
        .keys("\x1b");
    assert_eq!(terminal.end().0, 0);
    let mut terminal = Terminal::open(&["--count=-1"], dir.path());
    terminal
        .wait("Settings from ~/.logutil.toml")
        .wait("   ~/.logutil.toml")
        .keys("q");
    assert_eq!(terminal.end().0, 0);
    let mut terminal = Terminal::open(&["--no-config"], dir.path());
    terminal.wait("choose a log").keys("\x1b");
    assert_eq!(terminal.end().0, 0);
    std::fs::remove_file(dir.path().join(".logutil.toml")).unwrap();
    let mut terminal = Terminal::open(&[], dir.path());
    terminal.wait("choose a log").keys("\x1b");
    assert_eq!(terminal.end().0, 0);
}

#[test]
#[cfg(unix)]
fn standard_input_is_followed() {
    let dir = temp();
    let script = format!(
        "(cat '{}'; read line < fifo; echo \"$line\") | '{BIN}'",
        log("traefik.clf.log").display()
    );
    assert!(
        Command::new("mkfifo")
            .arg(dir.path().join("fifo"))
            .status()
            .unwrap()
            .success()
    );
    let mut terminal = Terminal::run("sh", &["-c", &script], dir.path());
    terminal
        .wait("stdin")
        .wait("100 requests")
        .keys("2")
        .wait("newest first");
    std::fs::write(dir.path().join("fifo"), "192.0.2.77 - - [31/Dec/2026:23:00:00 +0000] \"GET /from-pipe HTTP/1.1\" 200 1 \"-\" \"-\" 1 \"r\" \"u\" 5ms\n").unwrap();
    terminal.wait("/from-pipe").wait("ENDED").keys("q");
    assert_eq!(terminal.end().0, 0);
}

fn plain(args: &[&str], dir: &Path) -> (i32, String, String) {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("TZ", "UTC")
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn console_prints_only_the_table() {
    let dir = temp();
    let path = log("nginx.combined.log");
    let (code, out, err) = plain(
        &[path.to_str().unwrap(), "--show", "url,ip", "--top=2"],
        dir.path(),
    );
    assert_eq!((code, err.as_str()), (0, ""));
    let lines: Vec<&str> = out.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 10, "{out}");
    assert!(lines[0].starts_with("Top 2 URLs (total unique: "));
    assert!(
        lines[3].starts_with("/ ")
            && lines[8].starts_with("10.77.1.1 ")
            && lines[8].contains("| 120"),
        "{out}"
    );
    // the last lines, not the whole file
    let (_, out, _) = plain(
        &[path.to_str().unwrap(), "--show", "ip", "--count", "1"],
        dir.path(),
    );
    assert!(out.contains("total unique: 1)"), "{out}");
    assert!(
        std::fs::read_dir(dir.path()).unwrap().next().is_none(),
        "nothing is written without --log-to-file"
    );
    plain(
        &[path.to_str().unwrap(), "--show", "ip", "--log-to-file"],
        dir.path(),
    );
    assert!(
        std::fs::read_to_string(dir.path().join("app.log"))
            .unwrap()
            .contains("format: combined")
    );
}

#[test]
fn mistakes_are_explained_and_the_screen_is_not_touched() {
    let dir = temp();
    std::fs::write(dir.path().join("a.log"), "x\n").unwrap();
    for (args, sign) in [
        (vec!["missing.log"], "Cannot open missing.log"),
        (vec!["a.log", "--count", "-5"], "-5"),
        (vec!["a.log", "--regex", "(?<ip>.+)"], ".logutil.toml"),
        (vec!["a.log", "--format=$ip"], ".logutil.toml"),
        (vec!["a.log", "--date-format", "%d"], "time = "),
        (vec!["a.log", "--show-ips"], "write --show ip"),
        (vec!["a.log", "--show-urls"], "write --show url"),
        (vec!["a.log", "--top-by", "apikey"], "write --show apikey"),
        (vec!["a.log", "--preset", "combinde"], "maybe combined"),
        (vec!["a.log", "--filter", "what is it"], "is not a filter"),
        (vec!["a.log", "--top", "0"], "0"),
        (
            vec!["a.log", "--enable-security"],
            "just leave the option out",
        ),
    ] {
        let mut console = args.clone();
        console.extend(["--show", "ip"]);
        let (code, out, err) = plain(&console, dir.path());
        assert!(
            code != 0 && out.is_empty() && err.contains(sign),
            "{args:?}: {code} {out} {err}"
        );
        let mut terminal = Terminal::open(&args, dir.path());
        terminal.wait(sign);
        assert_ne!(terminal.child.wait().unwrap().exit_code(), 0);
        assert!(
            !String::from_utf8_lossy(&terminal.raw).contains("\x1b[?1049h"),
            "{args:?}"
        );
    }
    let (code, _, err) = plain(&["a.log"], dir.path());
    assert!(code != 0 && err.contains("not a terminal"), "{err}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            dir.path().join("a.log"),
            std::fs::Permissions::from_mode(0o0),
        )
        .unwrap();
        let (code, _, err) = plain(&["a.log", "--show", "ip"], dir.path());
        // root always has enough rights
        assert!(
            code != 0 && err.contains("Permission denied") || code == 0,
            "{err}"
        );
    }
}

/// `kill` closes the program as cleanly as a key.
#[test]
#[cfg(unix)]
fn signals_give_the_terminal_back() {
    let dir = temp();
    std::fs::copy(log("nginx.timed.log"), dir.path().join("web.log")).unwrap();
    for signal in ["TERM", "HUP", "INT"] {
        let mut terminal = Terminal::open(&["web.log", "--count=-1"], dir.path());
        terminal.wait("200 requests");
        let pid = terminal.child.process_id().unwrap().to_string();
        assert!(
            Command::new("kill")
                .args(["-s", signal, &pid])
                .status()
                .unwrap()
                .success()
        );
        terminal.end();
    }
}

#[test]
fn console_says_what_it_did_not_print() {
    let dir = temp();
    let show = |file: &str, args: &[&str]| {
        plain(&[&[log(file).to_str().unwrap()], args].concat(), dir.path())
    };
    // there are no addresses at all
    let (code, _, err) = show("spring-boot.log", &["--show", "ip"]);
    assert!(
        code == 0 && err.contains("no IPs found in this log"),
        "{code} {err}"
    );
    for (many, one) in [
        ("ips", "ip"),
        ("URLs", "url"),
        ("statuses", "status"),
        ("agents", "agent"),
        ("queries", "query"),
    ] {
        let (code, out, err) = show("nginx.combined.log", &["--show", many]);
        assert_eq!(
            (code, &out),
            (0, &show("nginx.combined.log", &["--show", one]).1),
            "{many}: {err}"
        );
    }
    let (code, _, err) = show("nginx.combined.log", &["--show", "colour"]);
    assert!(
        code == 1 && err.contains("no field «colour»"),
        "{code} {err}"
    );
    // zero lines is zero, and without --count the whole file
    let (_, out, _) = show("nginx.combined.log", &["--show", "ip", "--count", "0"]);
    assert!(!out.contains("10.77.1.1"), "{out}");
    let (_, out, _) = show("nginx.combined.log", &["--show", "ip"]);
    assert!(out.contains("| 120"), "{out}");
}

/// The reader closed the pipe early: this is not an error.
#[test]
#[cfg(unix)]
fn a_closed_pipe_is_quiet() {
    let dir = temp();
    let path = dir.path().join("many.log");
    std::fs::write(
        &path,
        (0..60_000)
            .map(|i| {
                format!(
                    "10.{}.{}.{} - - [31/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" 200 5\n",
                    i >> 16,
                    i >> 8 & 255,
                    i & 255
                )
            })
            .collect::<String>(),
    )
    .unwrap();
    let mut child = Command::new(BIN)
        .arg(&path)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .args(["--show", "ip", "--top", "60000"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).as_ref()
        ),
        (Some(0), "")
    );
}

fn line(client: usize, status: u16, url: &str) -> String {
    format!(
        "192.0.2.{client} - - [31/Dec/2026:10:00:00 +0000] \"GET {url} HTTP/1.1\" {status} 5 \"-\" \"ua\"\n"
    )
}

fn append(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_ref())
        .unwrap();
}

/// A program whose output is read as it appears.
struct Pipe {
    child: std::process::Child,
    lines: Receiver<String>,
    path: std::path::PathBuf,
}

impl Pipe {
    fn run(dir: &Path, name: &str, args: &[&str]) -> Pipe {
        let mut child = Command::new(BIN)
            .arg(name)
            .args(args)
            .current_dir(dir)
            .env("HOME", dir)
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            std::io::BufRead::lines(out)
                .map_while(Result::ok)
                .all(|line| sender.send(line).is_ok())
        });
        Pipe {
            child,
            lines,
            path: dir.join(name),
        }
    }

    #[track_caller]
    fn next(&self, want: &str) {
        let got = self
            .lines
            .recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("«{want}» never came"));
        assert_eq!(got, want.trim_end());
    }

    #[track_caller]
    fn adds(&self, text: &str) {
        append(&self.path, text);
        text.lines().for_each(|line| self.next(line));
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `-f` on the screen of a terminal: the last ten, new ones, rotation, truncation, exit.
#[test]
fn follow_in_a_terminal() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(
        &path,
        (0..30)
            .map(|i| line(i, 200, &format!("/old/{i}/")))
            .collect::<String>(),
    )
    .unwrap();
    let mut terminal = Terminal::open(&["a.log", "-f"], dir.path());
    terminal.wait("/old/29/").wait("/old/20/");
    assert!(!terminal.text().contains("/old/19/"), "{}", terminal.text());
    append(&path, line(3, 502, "/bad/"));
    terminal.wait("/bad/").wait("502");
    // an error is marked in red
    let row = terminal
        .text()
        .lines()
        .position(|l| l.contains("/bad/"))
        .unwrap() as u16;
    assert!(
        (0..130).any(|x| terminal
            .screen
            .screen()
            .cell(row, x)
            .is_some_and(
                |c| c.fgcolor() == vt100::Color::Idx(1) || c.fgcolor() == vt100::Color::Idx(9)
            )),
        "{}",
        terminal.text()
    );
    std::fs::rename(&path, dir.path().join("a.log.1")).unwrap();
    std::fs::write(&path, line(4, 200, "/rotated/")).unwrap();
    terminal.wait("the file was replaced").wait("/rotated/");
    std::fs::write(&path, line(5, 200, "/cut/")).unwrap();
    terminal.wait("/cut/").keys("\x03");
    terminal.child.wait().unwrap();
    assert!(
        !String::from_utf8_lossy(&terminal.raw).contains("\x1b[?1049h"),
        "the screen is not touched"
    );
    // --count changes the beginning, --filter selects
    let mut terminal = Terminal::open(
        &[
            "a.log",
            "--follow",
            "--count",
            "0",
            "--filter",
            "status >= 500",
        ],
        dir.path(),
    );
    // only new lines show that the program is already waiting for them
    let end = Instant::now() + Duration::from_secs(20);
    while !terminal.text().contains("/broken/") {
        assert!(Instant::now() < end, "nothing is printed");
        append(&path, line(6, 200, "/fine/") + &line(6, 500, "/broken/"));
        if let Ok(bytes) = terminal.output.recv_timeout(Duration::from_millis(50)) {
            terminal.screen.process(&bytes);
        }
    }
    assert!(
        !terminal.text().contains("/fine/") && !terminal.text().contains("/cut/"),
        "{}",
        terminal.text()
    );
    terminal.keys("\x03");
    terminal.child.wait().unwrap();
}

/// `-f` together with `--show`: the same table at the same place, the last one stays after the exit.
#[test]
fn a_live_table() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, 200, "/a").repeat(3) + &line(2, 404, "/b")).unwrap();
    let mut terminal = Terminal::open(&["a.log", "-f", "--show", "ip"], dir.path());
    terminal
        .wait("Top 10 IPs (total unique: 2)")
        .wait("4 requests")
        .wait("25.0% errors");
    append(&path, line(7, 200, "/c").repeat(5));
    terminal
        .wait("total unique: 3")
        .wait("9 requests")
        .wait("+/s");
    let text = terminal.text();
    assert_eq!(text.matches("Top 10 IPs").count(), 1, "{text}");
    let first = text.lines().find(|l| l.starts_with("192.0.2.")).unwrap();
    assert!(
        first.starts_with("192.0.2.7 ") && first.contains("| 5 "),
        "{text}"
    );
    terminal
        .keys("\x03")
        .until("the cursor is back", |t| !t.screen.screen().hide_cursor());
    terminal.child.wait().unwrap();
    assert!(terminal.text().contains("192.0.2.7 "));
    // in a pipe there is nothing to redraw
    let (code, out, err) = plain(&["a.log", "-f", "--show", "ip"], dir.path());
    assert!(
        code != 0 && out.is_empty() && err.contains("needs a terminal"),
        "{err}"
    );
}

/// `-f` into a pipe: the original lines at once, without colour, each one once.
#[test]
fn follow_into_a_pipe() {
    let dir = temp();
    let write = |name: &str, text: String| std::fs::write(dir.path().join(name), text).unwrap();
    let old: Vec<String> = (0..12).map(|i| line(i, 200, &format!("/{i}"))).collect();
    write("a.log", old.concat());
    let pipe = Pipe::run(dir.path(), "a.log", &["-f"]);
    old[2..].iter().for_each(|line| pipe.next(line));
    pipe.adds(&line(1, 200, "/new?apikey=KEY&q=%D1%87"));
    pipe.adds(&(line(2, 500, "/x") + &line(3, 200, "/y")));
    // rotation: both the last lines of the previous file and the new ones
    std::fs::rename(&pipe.path, dir.path().join("a.log.1")).unwrap();
    append(&dir.path().join("a.log.1"), line(4, 200, "/tail"));
    write("a.log", line(5, 200, "/next"));
    pipe.next(&line(4, 200, "/tail"));
    pipe.next(&line(5, 200, "/next"));
    // selection
    write("b.log", line(1, 200, "/ok") + &line(1, 503, "/no"));
    let pipe = Pipe::run(dir.path(), "b.log", &["-f", "--filter", "status >= 500"]);
    pipe.next(&line(1, 503, "/no"));
    append(&pipe.path, line(2, 200, "/ok"));
    pipe.adds(&line(2, 500, "/again"));
    // an application log: a stack trace is printed together with its message, even if it came later
    write(
        "c.log",
        "2026-12-31 10:00:00 INFO app.main: started\n2026-12-31 10:00:01 ERROR app.db: lost\n"
            .into(),
    );
    let pipe = Pipe::run(dir.path(), "c.log", &["-f"]);
    pipe.next("2026-12-31 10:00:00 INFO app.main: started");
    pipe.next("2026-12-31 10:00:01 ERROR app.db: lost");
    pipe.adds("Traceback (most recent call last):\n  File \"x.py\", line 1\nValueError: boom\n");
    pipe.adds("2026-12-31 10:00:02 WARN app.db: retry\n");
}

/// The reader has left: the program ends by itself and silently.
#[test]
#[cfg(unix)]
fn follow_ends_with_its_reader() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, 200, "/")).unwrap();
    let mut child = Command::new(BIN)
        .args(["a.log", "-f"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    out.read_exact(&mut [0; 10]).unwrap();
    drop(out);
    let end = Instant::now() + Duration::from_secs(20);
    let status = loop {
        append(&path, line(1, 200, "/more"));
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < end, "it still follows");
    };
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert_eq!((status.code(), err.as_str()), (Some(0), ""));
}

/// A stream without a file: `docker logs -f web | logutil -f`.
#[test]
fn follow_standard_input() {
    let dir = temp();
    let mut child = Command::new(BIN)
        .arg("-f")
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    for i in 0..15 {
        input.write_all(line(i, 200, "/stream").as_bytes()).unwrap();
        let mut got = String::new();
        std::io::BufRead::read_line(&mut out, &mut got).unwrap();
        assert_eq!(got, line(i, 200, "/stream"));
    }
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

/// Tables are printed the same as always: the samples were made by the program before `--show` appeared.
#[test]
fn tables_have_not_changed() {
    let dir = temp();
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/console");
    for (name, log, args) in [
        (
            "vhost.ip.txt",
            samples.join("vhost.log"),
            ["--show", "ip", "--top", "10"],
        ),
        (
            "vhost.url.txt",
            samples.join("vhost.log"),
            ["--show", "URL", "--top", "5"],
        ),
        (
            "vhost.apikey.txt",
            samples.join("vhost.log"),
            ["--show", "apikey", "--top", "10"],
        ),
        (
            "vhost.status.txt",
            samples.join("vhost.log"),
            ["--show", "Status", "--top", "3"],
        ),
        (
            "timed.ip.txt",
            log("nginx.timed.log"),
            ["--show", "ip", "--top", "10"],
        ),
        (
            "timed.url.txt",
            log("nginx.timed.log"),
            ["--show", "url", "--top", "5"],
        ),
        (
            "timed.arg.page.txt",
            log("nginx.timed.log"),
            ["--show", "arg.page", "--top", "10"],
        ),
    ] {
        let (code, out, _) = plain(&[&[log.to_str().unwrap()], &args[..]].concat(), dir.path());
        assert_eq!(
            (code, out.as_str()),
            (
                0,
                std::fs::read_to_string(samples.join(name))
                    .unwrap()
                    .as_str()
            ),
            "{name}"
        );
    }
}

/// Printing any tab says the same as the screen; `all` is all tabs one after another.
#[test]
fn every_tab_is_printed() {
    let dir = temp();
    let path = log("nginx.timed.log");
    let show = |name: &str| {
        let (code, out, err) = plain(&[path.to_str().unwrap(), "--show", name], dir.path());
        assert_eq!(code, 0, "{name}: {err}");
        assert!(!out.contains('\x1b') && !out.contains('│'), "{name}: {out}");
        out
    };
    let mut all = 0;
    for (name, signs) in [
        ("overview", &["200 requests", "Top clients", "Top URLs"][..]),
        ("Requests", &["10.77.1."]),
        ("clients", &["10.77.1.1 "]),
        ("timeline", &["By 1 s (3)", "05:53:28"]),
        ("heatmap", &["Hours", "Days", "Weeks"]),
        ("security", &["SQL injection", "Suspicious clients"]),
        ("performance", &["p95", "Slowest"]),
        ("errors", &["404", "Not Found"]),
        ("BOTS", &["Googlebot"]),
        ("fields", &["protocol", "uct"]),
    ] {
        let out = show(name);
        signs
            .iter()
            .for_each(|sign| assert!(out.contains(sign), "{name}: {sign}\n{out}"));
        all += out.lines().filter(|l| l.starts_with("===")).count();
    }
    assert_eq!(
        show("all").lines().filter(|l| l.starts_with("===")).count(),
        all
    );
    // the selection works here too
    let (_, out, _) = plain(
        &[
            path.to_str().unwrap(),
            "--show",
            "errors,status",
            "--filter",
            "status = 404",
        ],
        dir.path(),
    );
    assert!(
        out.contains("404") && !out.contains("Internal Server Error"),
        "{out}"
    );
    let (code, out, err) = plain(&[path.to_str().unwrap(), "--show", "bost"], dir.path());
    assert!(code == 1 && out.is_empty() && err.contains("bots"), "{err}");
}
