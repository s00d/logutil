//! Tabs are made of what the log has: a database, a mail server and a web server get different screens.

mod common;

use common::screen::Screen;
use common::{file, log, manifest, settings, temp};
use logutil::ui::app::App;
use std::collections::HashSet;

fn tabs(app: &App) -> Vec<String> {
    app.suiting()
        .iter()
        .map(|at| app.tabs[*at].tab.title(app.is_messages()))
        .collect()
}

#[test]
fn a_log_gets_its_own_tabs() {
    for (name, has, lacks) in [
        (
            "nginx.combined",
            "Security Errors Bots",
            "Performance Queries Logins",
        ),
        (
            "traefik.json",
            "Security Performance Bots",
            "Queries DNS Mail",
        ),
        ("mysql.slow", "Queries Performance", "Security Bots Errors"),
        ("mysql.general", "Queries", "Security Bots Performance"),
        ("postgres", "Queries Performance Errors", "Security Bots"),
        (
            "postgres.json",
            "Queries Performance Errors",
            "Security Bots",
        ),
        ("auth", "Logins Errors", "Security Bots Performance DNS"),
        ("fail2ban", "Logins", "Sources Security"),
        ("bind", "DNS", "Security Bots Mail"),
        ("dnsmasq", "DNS", "Security Bots Mail"),
        ("coredns", "DNS", "Timeline Heatmap Security"),
        ("postfix", "Mail Logins", "Security DNS"),
        ("ufw", "Firewall", "Security Mail"),
        ("aws-vpc-flow", "Firewall", "Sources Security"),
    ] {
        let mut screen = Screen::ready(settings(&log(&format!("{name}.log"))));
        let tabs = tabs(&screen.app);
        for tab in has.split(' ') {
            assert!(
                tabs.iter().any(|t| t == tab),
                "{name}: no {tab} in {tabs:?}"
            );
        }
        for tab in lacks.split(' ') {
            assert!(tabs.iter().all(|t| t != tab), "{name}: {tab} in {tabs:?}");
        }
        // the digits and the Tab key go only through what is there
        screen.size(160, 45);
        for (at, tab) in tabs.iter().enumerate() {
            let number = if at < 9 {
                (at + 1).to_string()
            } else {
                "·".into()
            };
            screen.has(&format!("{number} {tab}"));
        }
        for _ in &tabs {
            screen.keys("Tab");
        }
        assert_eq!(screen.app.tab, 0, "{name}");
    }
}

/// A field that no real log has is a mistake or is out of date.
#[test]
fn screens_name_only_real_fields() {
    let mut known: HashSet<String> = HashSet::new();
    for entry in manifest() {
        let screen = Screen::ready(settings(&log(&entry.file)));
        known.extend(screen.store().known.fields.keys().cloned());
    }
    let special =
        "who what class problem attack suspect day week own fields value bot apikey user_id";
    for tab in &common::built_in().tabs {
        let fields = tab.blocks.values().flat_map(|block| block.fields());
        for field in tab.needs.iter().chain(fields) {
            let real = known.contains(&field.to_lowercase());
            assert!(
                real || special.split(' ').any(|s| s == field),
                "{}: no log has «{field}»",
                tab.name
            );
        }
    }
}

/// Any field the program knows nothing about gets a table on the first tab, and all of them are on the last one.
#[test]
fn own_fields_are_shown() {
    let dir = temp();
    let line = |i: usize| {
        format!(
            "{{\"time\":\"2026-12-31T10:00:{:02}Z\",\"level\":\"info\",\"msg\":\"paid\",\"tenant\":\"shop-{}\",\"order\":{i}}}\n",
            i % 60,
            i % 3
        )
    };
    let path = file(&dir, "pay.log", (0..90).map(line).collect::<String>());
    let mut screen = Screen::ready(settings(&path));
    screen.size(200, 45);
    screen.has("Top by tenant");
    screen.has("shop-2");
    let last = tabs(&screen.app).len();
    screen.keys(&last.to_string());
    screen.has("Fields");
    screen.has("tenant");
    screen.has("order");
    // the values of the selected field and the records of the selected value
    screen.keys("/").write("tenant").keys("Enter y");
    assert_eq!(screen.copied(), "tenant");
    screen.has("shop-1");
    screen.has("30");
}
