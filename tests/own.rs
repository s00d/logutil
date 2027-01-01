//! The user's file `.logutil.toml` and the lists: own formats, bots, signs of attacks, fields and tabs.

mod common;

use common::screen::Screen;
use common::{built_in, fields, file, load, log, options, own, settings, temp, value};
use logutil::config::{Config, FILE, Places};
use logutil::data::load::Options;
use logutil::data::row::Column;
use logutil::format::meaning::micros;
use logutil::mode::Settings;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn read(files: &[&Path]) -> Config {
    Config::load(&Places {
        files: files.iter().map(|f| f.to_path_buf()).collect(),
        servers: Vec::new(),
    })
}

/// A log in a format the program does not know, with a bot and a sign it does not know.
fn shop(dir: &tempfile::TempDir) -> PathBuf {
    let line = |i: usize| {
        let (agent, url) = if i.is_multiple_of(4) {
            ("ShopWatch/2.0", "/internal/dump")
        } else {
            ("Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0", "/cart")
        };
        format!(
            "shop-{} ~ 2026-12-31 10:00:{:02} ~ 192.0.2.{} ~ GET {url}?apikey=KEY{} ~ 200 ~ {} ~ {agent}\n",
            i % 2,
            i % 60,
            i % 5,
            i % 3,
            i * 10
        )
    };
    file(dir, "shop.log", (0..80).map(line).collect::<String>())
}

const SHOP: &str = r#"
[[format]]
name = "shop"
line = '$store ~ $time ~ $ip ~ $method $url ~ $status ~ $size ~ $agent'

[bots]
Monitor = [{ name = "Shop watcher", find = ["ShopWatch"] }]

[attacks]
"Our secrets" = ["/internal/*ump"]
XSS = ["evil-sign"]

[fields]
store = ["store"]

[[tab]]
name = "API keys"
layout = [["keys", "addresses"]]
[tab.keys]
table = "arg.apikey"
title = "Top keys"
[tab.addresses]
table = "who"
title = "Addresses of {of}"
of = "keys"

[[tab]]
name = "Bots"
layout = ["bots"]
[tab.bots]
table = "bot"
title = "My own bots"
"#;

/// One file, no options: the format, the bot, the sign and the tabs are visible on the screen and in print.
#[test]
fn everything_of_ones_own() {
    let dir = temp();
    let path = shop(&dir);
    // the field `store` is not among the known roles: such an entry is an error, not silence
    let text = SHOP.replace("[fields]\nstore = [\"store\"]\n", "");
    let config = own(&dir, &text);
    let mut screen = Screen::ready(Settings {
        config,
        ..settings(&path)
    });
    screen.size(160, 45);
    screen.has("shop.log · shop");
    screen.has("80 requests");
    assert_eq!(value(&fields(screen.store(), 1), "store"), "shop-1");
    screen.keys("6");
    screen.has("Our secrets");
    screen.keys("8");
    screen.has("My own bots");
    screen.has("Shop watcher");
    // the tenth tab: the Tab key reaches it, and windows open from it as from the built-in ones
    screen.keys("Tab Tab");
    screen.has("Top keys");
    screen.has("Addresses of KEY");
    // a table by any field has the share and the traffic too
    screen.has("10.3 KB");
    let all = screen.all().requests;
    screen.keys("Enter");
    screen.has("arg.apikey KEY");
    screen.keys("Esc f");
    screen.has("arg.apikey = KEY");
    assert!(screen.app.stats().requests < all);
    let print = |name: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_logutil"))
            .arg(&path)
            .args(["--show", name])
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(
        print("api keys").contains(" 33.8% ")
            && print("api keys").contains("Top keys")
            && print("STORE").contains("shop-0")
    );
    assert!(print("security").contains("Our secrets") && print("bots").contains("Shop watcher"));
}

#[test]
fn known_names_are_replaced_and_new_ones_added() {
    let dir = temp();
    let home = file(
        &dir,
        "home.toml",
        "[[format]]\nname = \"combined\"\nline = '$ip $status $url'\n[bots]\nSearch = [\"HomeBot\"]\n",
    );
    let here = file(
        &dir,
        "here.toml",
        "[[format]]\nname = \"combined\"\nline = '$ip $url $status'\n[attacks]\nreplace = true\nMine = [\"needle\"]\n",
    );
    let config = read(&[&home, &here]);
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(config.read, [home.clone(), here.clone()]);
    // both own ones instead of the built-in: the one from the current folder matters more
    let mine: Vec<_> = config
        .formats
        .iter()
        .filter(|f| f.name == "combined" && f.origin != logutil::format::Origin::BuiltIn)
        .collect();
    assert_eq!(mine.len(), 1);
    let path = file(&dir, "a.log", "192.0.2.1 /page 404\n".repeat(30));
    let (store, _) = load(Options {
        config: Arc::new(config),
        ..options(&path)
    })
    .unwrap();
    assert_eq!(
        (store.stats.statuses[404], store.stats[Column::Url].unique()),
        (30, 1)
    );
    let config = read(&[&home, &here]);
    let kinds: Vec<_> = config
        .checks
        .attacks
        .kinds()
        .map(|(_, name)| name.to_string())
        .collect();
    assert_eq!(kinds, ["Mine", "Scanner", "Login pages"]);
    assert_eq!(
        config.checks.bots.name(b"HomeBot/1.0"),
        Some(&b"HomeBot"[..])
    );
    assert_eq!(
        config
            .checks
            .bots
            .name(b"Mozilla/5.0 (compatible; Googlebot/2.1)"),
        Some(&b"Googlebot"[..])
    );
    // there is no file: this is quite usual
    assert!(read(&[&dir.path().join("absent.toml")]).problems.is_empty());
}

/// A wrong file is named together with the line, and the program works with the built-in settings.
#[test]
fn a_broken_file_is_named_and_the_rest_works() {
    let dir = temp();
    for (text, sign) in [
        ("[bots]\nSearch = [\"A\"\n", ":2"),
        ("\n\n[atacks]\nX = [\"a\"]\n", ":3"),
        (
            "[[tab]]\nname = \"Mine\"\nlayout = [\"nowhere\"]\n",
            "nowhere",
        ),
        (
            "[[tab]]\nname = \"Mine\"\nlayout = [\"a\"]\n[tab.a]\nshow = \"pie\"\n",
            "pie",
        ),
        ("[fields]\nstore = [\"store\"]\n", "store"),
        (
            &(String::from("[attacks]\n")
                + &(0..20)
                    .map(|i| format!("Kind{i} = [\"needle{i}\"]\n"))
                    .collect::<String>()),
            "at most",
        ),
    ] {
        let path = file(&dir, FILE, text);
        let config = Arc::new(read(&[&path]));
        assert_eq!(config.problems.len(), 1, "{text}: {:?}", config.problems);
        assert!(
            config.problems[0].contains(sign) && config.problems[0].contains(FILE),
            "{text}: {:?}",
            config.problems
        );
        let mut screen = Screen::ready(Settings {
            config,
            ..settings(&log("nginx.combined.log"))
        });
        screen.has("499 requests");
        screen.has(FILE);
        screen.keys("8");
        screen.has("Googlebot");
    }
}

/// The full lists from `extra/` are put beside logs as `.logutil.toml`: each is read and fits.
#[test]
fn full_lists_fit() {
    let found: Vec<PathBuf> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/extra"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    assert!(found.len() >= 2, "{found:?}");
    for path in found {
        let config = read(&[&path]);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        assert_eq!(
            config
                .checks
                .bots
                .name(b"Mozilla/5.0 (compatible; Googlebot/2.1)"),
            Some(&b"Googlebot"[..]),
            "{}",
            path.display()
        );
        assert_eq!(
            config
                .checks
                .attacks
                .target(b"/index.html?page=2", &mut Vec::new()),
            0,
            "{}",
            path.display()
        );
    }
}

/// Bots are under their own names, browsers and phones are not bots.
#[test]
fn bots_and_browsers() {
    let config = built_in();
    let bots = &config.checks.bots;
    let name = |agent: &str| {
        bots.name(agent.as_bytes())
            .map(|n| String::from_utf8_lossy(n).into_owned())
    };
    for (agent, want) in [
        (
            "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
            "Googlebot",
        ),
        (
            "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; bingbot/2.0; +http://www.bing.com/bingbot.htm) Chrome/130.0.0.0 Safari/537.36",
            "Bingbot",
        ),
        (
            "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; GPTBot/1.2; +https://openai.com/gptbot)",
            "GPTBot",
        ),
        (
            "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; ClaudeBot/1.0; +claudebot@anthropic.com)",
            "ClaudeBot",
        ),
        (
            "Mozilla/5.0 (compatible; YandexBot/3.0; +http://yandex.com/bots)",
            "YandexBot",
        ),
        (
            "Mozilla/5.0 (compatible; AhrefsBot/7.0; +http://ahrefs.com/robot/)",
            "AhrefsBot",
        ),
        ("sqlmap/1.8#stable (https://sqlmap.org)", "sqlmap"),
        (
            "Mozilla/5.0 (compatible; BrandNewBot/1.0; +https://new.example/bot)",
            "BrandNewBot",
        ),
    ] {
        assert_eq!(name(agent).as_deref(), Some(want), "{agent}");
    }
    for agent in [
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        "Mozilla/5.0 (Linux; Android 13; CUBOT KINGKONG 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36",
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1",
        "Mozilla/5.0 (X11; Linux x86_64; rv:132.0) Gecko/20100101 Firefox/132.0",
        "-",
        "",
    ] {
        assert_eq!(name(agent), None, "{agent}");
    }
    assert_eq!(bots.kind(b"BrandNewBot"), "Other");
    assert_eq!(bots.kind(b"sqlmap"), "Scanner");
}

/// Own formats are visible in the list of formats, and it says where they are looked for.
#[test]
fn the_list_of_formats() {
    let dir = temp();
    let path = file(
        &dir,
        FILE,
        "[[format]]\nname = \"mine\"\nabout = \"the shop\"\nline = '$ip $url'\n",
    );
    let list = read(&[&path]).list();
    assert!(
        list.contains("mine")
            && list.contains("the shop")
            && list.contains(FILE)
            && list.contains("combined"),
        "{list}"
    );
}

/// JSON whose names say nothing to the program: the format tells what is taken from where, in any order of the keys.
#[test]
fn json_with_fields_named_by_the_format() {
    let dir = temp();
    let lines = [
        r#"{"when":"2026-12-30T12:48:52Z","visitor":"192.0.2.7","code":404,"took":30898,"req":{"verb":"GET","path":"/cart"},"shop":{"id":"s-17"}}"#,
        r#"{"took":1200000,"req":{"path":"/","verb":"POST"},"shop":{"id":"s-18"},"code":200,"visitor":"192.0.2.8","when":"2026-12-30T12:48:53Z","note":"x"}"#,
        // one of the fields is missing: the others keep their meaning
        r#"{"when":"2026-12-30T12:48:54Z","visitor":"192.0.2.9","code":200,"took":5000,"req":{"verb":"GET","path":"/a"}}"#,
    ];
    let log = file(&dir, "a.log", lines.join("\n") + "\n");
    let config = own(
        &dir,
        r#"
[[format]]
name = "shop"
json = true
fields = { time = "when", client = "visitor", method = "req.verb", url = "req.path", status = "code", duration_ns = "took", shop = "shop.id" }
"#,
    );
    let (store, reader) = load(Options {
        config,
        ..options(&log)
    })
    .unwrap();
    assert_eq!(reader.name(), "shop");
    let want = [
        ("192.0.2.7", "GET", "/cart", "404", "s-17", 31),
        ("192.0.2.8", "POST", "/", "200", "s-18", 1200),
        ("192.0.2.9", "GET", "/a", "200", "", 5),
    ];
    for (number, (client, method, url, status, shop, took)) in (0..).zip(want) {
        let got = fields(&store, number);
        for (name, want) in [
            ("client", client),
            ("method", method),
            ("url", url),
            ("status", status),
            ("shop", shop),
        ] {
            assert_eq!(value(&got, name), want, "{name} of line {number}");
        }
        assert_eq!(micros(store.data.row(number).duration), took);
    }
}

/// `log_format … escape=json`: a field is called what it is called in the log.
#[test]
fn json_format_fields_are_named_by_their_keys() {
    let dir = temp();
    let config = own(
        &dir,
        r#"
[[format]]
name = "elk"
line = '{"ip":"$remote_addr","at":"$time_iso8601","request":"$request","status":$status,"client_key":"$arg_apikey"}'
"#,
    );
    let line = |i: usize| {
        format!(
            "{{\"ip\":\"192.0.2.{i}\",\"at\":\"2026-12-31T10:00:{i:02}+00:00\",\"request\":\"GET /a HTTP/1.1\",\"status\":200,\"client_key\":\"KEY{i}\"}}\n"
        )
    };
    let path = file(&dir, "elk.log", (0..20).map(line).collect::<String>());
    let (store, _) = load(Options {
        config,
        preset: Some("elk".into()),
        ..options(&path)
    })
    .unwrap();
    assert_eq!(value(&fields(&store, 3), "client_key"), "KEY3");
}
