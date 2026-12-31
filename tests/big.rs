//! A big log with answers known from how it was made. A small one is always checked, a big one by hand:
//! `SIZE=5G KIND=vhost PROFILE=hard cargo test --release --test big -- --ignored --nocapture`

#[path = "../examples/biglog.rs"]
mod biglog;
mod common;

use biglog::{Kind, Plan};
use common::screen::{Screen, key};
use logutil::data::keys::Keys;
use logutil::data::names::Interner;
use logutil::data::row::Column;
use logutil::data::store::Store;
use logutil::data::view::{Query, View, Want};
use logutil::ui::app::Stage;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The file disappears however the check ends.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn top(keys: &Keys, names: &Interner, want: &serde_json::Value, what: &str) {
    assert_eq!(
        keys.unique(),
        want["unique"].as_u64().unwrap(),
        "{what}: how many different"
    );
    for pair in want["top"].as_array().unwrap() {
        let name = pair[0].as_str().unwrap();
        let got = names
            .find(name.as_bytes())
            .map_or(0, |id| keys.get(id).count);
        assert_eq!(got, pair[1].as_u64().unwrap(), "{what} {name}");
    }
}

fn check(store: &Store, want: &serde_json::Value, kind: Kind) {
    let s = &store.stats;
    let number = |name: &str| want[name].as_u64().unwrap();
    assert_eq!(
        (s.records(), s.unparsed),
        (number("records"), number("unparsed"))
    );
    assert_eq!(
        (s.first, s.last),
        (
            want["first"].as_i64().unwrap(),
            want["last"].as_i64().unwrap()
        )
    );
    if kind == Kind::App {
        for (name, level) in [("INFO", 3), ("WARN", 5), ("ERROR", 6)] {
            assert_eq!(
                s.levels[level],
                want["levels"][name].as_u64().unwrap(),
                "{name}"
            );
        }
        top(
            &s[Column::Source],
            &store.names[Column::Source],
            &want["fields"]["client"],
            "sources",
        );
        return;
    }
    assert_eq!(
        (s.requests, s.bytes, s.attacks[0]),
        (number("records"), number("bytes"), number("attacks"))
    );
    for (status, count) in want["statuses"].as_object().unwrap() {
        assert_eq!(
            s.statuses[status.parse::<usize>().unwrap()],
            count.as_u64().unwrap(),
            "{status}"
        );
    }
    if kind != Kind::Combined {
        assert_eq!(s.durations.slow, number("slow"), "slow");
    }
    top(
        &s[Column::Client],
        &store.names[Column::Client],
        &want["fields"]["client"],
        "clients",
    );
    top(
        &s[Column::Url],
        &store.names[Column::Url],
        &want["fields"]["url"],
        "urls",
    );
}

fn spread(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize];
    format!(
        "median {:.1} ms, 99% {:.1} ms, worst {:.1} ms",
        at(0.5),
        at(0.99),
        at(1.0)
    )
}

fn group(store: &Store, field: &str) -> View {
    let mut view = View::new(
        Query {
            want: Want::Groups(field.into()),
            ..Query::default()
        },
        store,
    );
    view.wait(store);
    view
}

#[test]
fn right_by_construction() {
    for kind in [Kind::Vhost, Kind::Combined, Kind::Traefik, Kind::App] {
        for hard in [false, true] {
            let dir = common::temp();
            let path = dir.path().join("big.log");
            let want = biglog::write(
                &Plan {
                    size: 20 << 20,
                    kind,
                    hard,
                    seed: 7,
                },
                &mut std::fs::File::create(&path).unwrap(),
            )
            .unwrap();
            let (store, reader) = common::read(&path);
            println!(
                "{kind:?} hard {hard}: {} records as {}",
                store.stats.records(),
                reader.name()
            );
            check(&store, &want, kind);
            if kind == Kind::Vhost {
                let keys = group(&store, "apikey");
                top(
                    &keys.groups.keys,
                    &keys.groups.names,
                    &want["fields"]["apikey"],
                    "apikeys",
                );
            }
        }
    }
}

/// A measurement on a big file. The one who starts it checks the space on the disk: the size of the file and 20 GB
/// more are needed.
#[test]
#[ignore = "writes gigabytes, started by hand"]
fn big() {
    let set = |name: &str, default: &str| std::env::var(name).unwrap_or(default.into());
    let kind = biglog::parse_kind(&set("KIND", "vhost")).unwrap();
    let hard = set("PROFILE", "real") == "hard";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/big");
    std::fs::create_dir_all(&dir).unwrap();
    let file = Temporary(dir.join("test.log"));
    let started = Instant::now();
    let want = biglog::write(
        &Plan {
            size: biglog::parse_size(&set("SIZE", "2G")).unwrap(),
            kind,
            hard,
            seed: 1,
        },
        &mut std::fs::File::create(&file.0).unwrap(),
    )
    .unwrap();
    let gb = want["size"].as_f64().unwrap() / 1e9;
    println!(
        "{kind:?} hard {hard}: {gb:.2} GB, {} records, written in {:.1} s",
        want["records"],
        started.elapsed().as_secs_f64()
    );

    // the screen is drawn all the time while loading, as in the program
    let started = Instant::now();
    let mut screen = Screen::open(common::settings(&file.0));
    screen.size(200, 50);
    let (mut waits, mut answers, mut frames, mut first) = (Vec::new(), Vec::new(), 0, None);
    let ms = |from: Instant| from.elapsed().as_secs_f64() * 1000.0;
    while screen.app.progress.stage == Stage::Loading {
        let from = Instant::now();
        screen.app.pull();
        screen.draw();
        waits.push(ms(from));
        frames += 1;
        if screen.all().records() > 0 && first.is_none() {
            first = Some(ms(started));
        }
        let from = Instant::now();
        screen.app.key(key([
            "Down", "Tab", "1", "2", "3", "4", "5", "6", "7", "8", "9",
        ][frames % 11]));
        screen.app.pull();
        screen.draw();
        answers.push(ms(from));
        if !screen.app.behind {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    let load = started.elapsed().as_secs_f64();
    println!(
        "load {load:.2} s, {:.2} GB/s; first data {:.0} ms; {frames} frames, {}; keys, {}",
        gb / load,
        first.unwrap_or(0.0),
        spread(waits),
        spread(answers)
    );
    check(screen.store(), &want, kind);
    for tab in "123456789".chars() {
        screen.write(&tab.to_string());
        let (mut sum, mut worst) = (0.0, 0.0f64);
        for _ in 0..50 {
            screen.app.key(key("Down"));
            let from = Instant::now();
            screen.draw();
            worst = worst.max(ms(from));
            sum += ms(from);
        }
        screen.app.generation += 1;
        let from = Instant::now();
        screen.draw();
        println!(
            "tab {tab}: average {:.2} ms, worst {worst:.2} ms, with new data {:.2} ms",
            sum / 50.0,
            ms(from)
        );
    }
    let query = |what: &str, query: Query| {
        let from = Instant::now();
        let mut view = View::new(query, screen.store());
        view.wait(screen.store());
        println!(
            "{what}: {:.0} ms, {} rows, {} groups",
            ms(from),
            view.len(),
            view.groups.count()
        );
    };
    let search = |text: &str| Query {
        text: text.into(),
        ..Query::default()
    };
    query("search, rare word", search("union+select"));
    query("search, frequent word", search("e"));
    query("search, no match", search("zzqqxxyy"));
    query(
        "group by apikey",
        Query {
            want: Want::Groups(
                if kind == Kind::App {
                    "source"
                } else if kind == Kind::Vhost {
                    "apikey"
                } else {
                    "arg.apikey"
                }
                .into(),
            ),
            ..Query::default()
        },
    );
    if hard {
        query(
            "group by arg.t, all different",
            Query {
                want: Want::Groups("arg.t".into()),
                ..Query::default()
            },
        );
    }
}
