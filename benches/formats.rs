//! Speed of parsing each log of the corpus: `cargo bench`. The lines of a file are repeated up to 20 MB, one thread
//! parses.

use logutil::config::Config;
use logutil::data::batch::Parser;
use logutil::format::detect::detect;
use logutil::format::time::{Clock, Zone};
use std::sync::Arc;
use std::time::Instant;

const CHUNK: usize = 4 << 20;

fn main() {
    // the second argument: how many megabytes to parse, for a profile
    let size = std::env::args()
        .nth(2)
        .and_then(|n| n.parse().ok())
        .unwrap_or(20)
        << 20;
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/logs");
    let config = Config::built_in();
    println!(
        "{:<34} {:<28} {:>8} {:>10}",
        "file", "format", "MB/s", "lines/s"
    );
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .filter(|n| n.ends_with(".log"))
        .collect();
    names.sort();
    for name in &names {
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        let part = std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let clock = || Clock::new(Zone::system(), 0);
        let reader = Arc::new(detect(&part, &[], &config, None, &mut clock()));
        let chunk = part.repeat((CHUNK / part.len()).max(1));
        let mut parser = Parser::new(reader.clone(), config.checks.clone(), clock());
        let started = Instant::now();
        let (mut bytes, mut lines) = (0, 0);
        while bytes < size {
            lines += parser.parse(&chunk, 0).rows.len();
            bytes += chunk.len();
        }
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{name:<34} {:<28} {:>8.0} {:>10.0}",
            reader.name(),
            bytes as f64 / 1e6 / seconds,
            lines as f64 / seconds
        );
    }
}
