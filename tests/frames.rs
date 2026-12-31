//! The time of a frame on a big log, started by hand:
//! `LOG=big.log cargo test --release --test frames -- --ignored --nocapture`
mod common;

use common::screen::{Screen, key};
use logutil::data::view::{Query, View, Want};
use std::time::Instant;

#[test]
#[ignore = "a measurement, needs a big log in LOG"]
fn frames() {
    let log = std::env::var("LOG").expect("LOG=file");
    let mut screen = Screen::whole(std::path::Path::new(&log));
    screen.size(160, 50);
    for tab in "123456789".chars() {
        screen.write(&tab.to_string());
        let (mut sum, mut worst) = (0.0, 0.0f64);
        for step in 0..200 {
            screen
                .app
                .key(key(if step % 40 == 39 { "End" } else { "Down" }));
            let start = Instant::now();
            screen.draw();
            let took = start.elapsed().as_secs_f64() * 1000.0;
            worst = worst.max(took);
            sum += took;
        }
        let start = Instant::now();
        screen.app.generation += 1;
        screen.draw();
        println!(
            "tab {tab}: average {:.2} ms, worst {worst:.2} ms, with new data {:.2} ms",
            sum / 200.0,
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    // a search and a grouping over the whole log: the middle one of five
    let store = screen.store();
    let search = |text: &str| Query {
        text: text.into(),
        ..Query::default()
    };
    let by = |field: &str| Query {
        want: Want::Groups(field.into()),
        ..Query::default()
    };
    for (name, query) in [
        ("rare word", search("union+select")),
        (
            "frequent word",
            search(&std::env::var("WORD").unwrap_or("GET".into())),
        ),
        ("no such word", search("zzqqxxyy")),
        ("Cyrillic", search("чай")),
        ("group by apikey", by("apikey")),
        ("group by arg.id", by("arg.id")),
    ] {
        let mut took: Vec<f64> = (0..5)
            .map(|_| {
                let start = Instant::now();
                View::new(query.clone(), store).wait(store);
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        took.sort_by(f64::total_cmp);
        println!("{name}: {:.0} ms, best {:.0} ms", took[2], took[0]);
    }
}
