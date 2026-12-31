//! Following a file: new lines, unfinished lines, rotation, truncation, the number of lines at opening.

mod common;

use common::screen::Screen;
use common::{settings, temp};
use logutil::data::load::Count;
use logutil::mode::Settings;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

fn line(client: u32, path: &str) -> String {
    format!(
        "192.0.2.{client} - - [31/Dec/2026:10:00:00 +0000] \"GET {path} HTTP/1.1\" 200 5 \"-\" \"Mozilla/5.0\"\n"
    )
}

fn append(path: &Path, text: impl AsRef<[u8]>) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_ref())
        .unwrap();
}

fn requests(screen: &mut Screen, count: u64) {
    screen.wait(&format!("{count} requests"), |s| s.all().requests == count);
}

#[test]
fn new_lines_appear_on_every_tab() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, "/old")).unwrap();
    let mut screen = Screen::whole(&path);
    screen.keys("2");
    append(&path, line(2, "/new"));
    screen.wait_text("/new");
    // a thousand lines at once
    append(
        &path,
        (0..1000)
            .map(|i| line(3, &format!("/many/{i}")))
            .collect::<String>(),
    );
    requests(&mut screen, 1002);
    screen.wait_text("/many/999");
    // half of a line is not a record until it is finished
    let whole = line(4, "/half");
    append(&path, &whole[..30]);
    append(&path, &whole[30..]);
    requests(&mut screen, 1003);
    screen.wait_text("/half");
    assert_eq!(screen.all().unparsed, 0);
    // text other than UTF-8 does not stop following
    append(&path, b"192.0.2.5 - - [31/Dec/2026:10:00:01 +0000] \"GET /\xff\xfe HTTP/1.1\" 200 5 \"-\" \"\xe0\"\n");
    append(&path, line(6, "/after"));
    requests(&mut screen, 1005);
    screen.keys("6");
    append(&path, line(7, "/?q=1+union+select+password+from+users"));
    screen.wait_text("SQL injection");
}

/// A line without a line feed is shown, and when it is finished it is replaced, not counted twice.
#[test]
fn an_unfinished_line_is_replaced() {
    let dir = temp();
    let path = dir.path().join("a.log");
    let whole = line(2, "/second");
    std::fs::write(&path, line(1, "/first") + whole.trim_end()).unwrap();
    let mut screen = Screen::whole(&path);
    screen.keys("2");
    requests(&mut screen, 2);
    append(&path, " extra\n");
    append(&path, line(3, "/third"));
    requests(&mut screen, 3);
    assert_eq!(screen.store().data.len(), 3);
    screen.wait_text("/third");
}

#[test]
fn selection_stays_on_its_line() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(
        &path,
        (0..50)
            .map(|i| line(1, &format!("/{i}")))
            .collect::<String>(),
    )
    .unwrap();
    let mut screen = Screen::whole(&path);
    screen.keys("2 Down Down");
    append(
        &path,
        (50..60)
            .map(|i| line(1, &format!("/{i}")))
            .collect::<String>(),
    );
    requests(&mut screen, 60);
    screen.keys("y");
    assert!(screen.copied().contains("GET /47 "));
    // Home follows new ones again
    screen.keys("Home");
    append(&path, line(1, "/last"));
    requests(&mut screen, 61);
    screen.keys("y");
    assert!(screen.copied().contains("GET /last "));
}

#[test]
fn pause_holds_and_loses_nothing() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, "/")).unwrap();
    let mut screen = Screen::whole(&path);
    screen.keys("Space");
    screen.has("PAUSED");
    append(&path, line(1, "/more").repeat(5));
    screen.keys("2 1");
    assert_eq!(screen.all().requests, 1);
    screen.keys("Space");
    requests(&mut screen, 6);
    screen.wait_text("LIVE");
}

#[test]
fn rotation_truncation_and_return() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, "/one")).unwrap();
    let mut screen = Screen::whole(&path);
    // renaming: the last lines of the old file are visible too
    let moved = dir.path().join("a.log.1");
    std::fs::rename(&path, &moved).unwrap();
    append(&moved, line(2, "/tail"));
    std::fs::write(&path, line(3, "/two")).unwrap();
    requests(&mut screen, 3);
    // truncation in place
    let file = OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(0).unwrap();
    append(&path, line(4, "/3"));
    requests(&mut screen, 4);
    // removed and appeared again
    std::fs::remove_file(&path).unwrap();
    screen.keys("2");
    let mut file = File::create(&path).unwrap();
    file.write_all(line(5, "/four").as_bytes()).unwrap();
    requests(&mut screen, 5);
    screen.wait_text("/four");
    // the line of the new file is parsed, not shown whole: it is whole only in the line at the bottom
    assert!(
        screen.text().matches("HTTP/1.1").count() <= 1,
        "{}",
        screen.text()
    );
    // text from the old file can still be read
    screen.keys("End y");
    assert_eq!(screen.copied(), line(1, "/one").trim_end());
}

#[test]
fn how_many_lines_to_read() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(
        &path,
        (0..100)
            .map(|i| line(i, &format!("/{i}")))
            .collect::<String>(),
    )
    .unwrap();
    for (count, want) in [
        (Count::All, 100),
        (Count::New, 0),
        (Count::Last(7), 7),
        (Count::Last(100), 100),
        (Count::Last(5000), 100),
    ] {
        let mut screen = Screen::ready(Settings {
            count: Some(count),
            ..settings(&path)
        });
        assert_eq!(screen.all().requests, want, "{count:?}");
        if want > 0 {
            screen.keys("2 y");
            assert!(screen.copied().contains("GET /99 "));
        }
    }
    // "only new ones" really sees new ones
    let mut screen = Screen::open(Settings {
        count: Some(Count::New),
        ..settings(&path)
    });
    screen.wait_text("Waiting for new lines");
    append(&path, line(1, "/fresh"));
    requests(&mut screen, 1);
}

/// The format changes together with the file after a rotation.
#[test]
fn a_file_that_starts_empty_gets_its_format() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, "").unwrap();
    let mut screen = Screen::whole(&path);
    append(
        &path,
        "{\"time\":\"2026-12-31T10:00:00Z\",\"level\":\"error\",\"msg\":\"disk is full\"}\n",
    );
    screen.wait("one message", |s| s.all().messages == 1);
    screen.keys("2");
    screen.wait_text("disk is full");
    screen.has("error");
}

/// The file is rewritten: shorter, at once longer than the previous one or of exactly the same length. The old
/// records stay, the new ones are read from the beginning.
#[test]
fn rewritten_in_place() {
    let dir = temp();
    let path = dir.path().join("a.log");
    let text = |client: u32, count: usize| {
        (0..count)
            .map(|i| line(client, &format!("/{i:03}")))
            .collect::<String>()
    };
    for (before, after) in [(200, 300), (200, 200), (5, 5), (1, 4)] {
        for count in [Count::All, Count::New] {
            std::fs::write(&path, text(1, before)).unwrap();
            let mut screen = Screen::ready(Settings {
                count: Some(count),
                ..settings(&path)
            });
            let old = if count == Count::All { before } else { 0 };
            assert_eq!(screen.all().requests as usize, old);
            // the same file (the branch with a new one goes through a rotation); the modification time differs on a
            // coarse clock too
            let file = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            (&file).write_all(text(2, after).as_bytes()).unwrap();
            file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
                .unwrap();
            requests(&mut screen, (old + after) as u64);
            assert_eq!(screen.all().unparsed, 0);
            screen.keys("2");
            screen.wait_text(&format!("/{:03}", after - 1));
        }
    }
}

/// A folder at the place of the file: this is not an error but waiting for its return.
#[test]
fn a_directory_for_a_moment() {
    let dir = temp();
    let path = dir.path().join("a.log");
    std::fs::write(&path, line(1, "/before")).unwrap();
    let mut screen = Screen::whole(&path);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    // during this time the file is checked several times; `wait` itself fails if loading ended with an error
    let since = std::time::Instant::now();
    screen.wait("a few checks", |_| since.elapsed().as_millis() > 400);
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, line(2, "/after")).unwrap();
    requests(&mut screen, 2);
    screen.keys("2");
    screen.wait_text("/after");
}
