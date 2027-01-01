//! Own formats of nginx: the log is made by putting in values from the plan of requests, the answers are known
//! beforehand. Each is read in all ways: written into `.logutil.toml` as it is and without its wrapping, taken from
//! there by the path to the settings, found in the settings of the server, not given at all.

mod common;

use common::{built_in, fields, file, load, options, own, plan, render, temp, value};
use logutil::config::{Config, FILE, Places};
use logutil::data::load::Options;
use logutil::data::row::Kind;
use logutil::format::meaning::{NO_DURATION, NO_SIZE, micros};
use logutil::format::servers;
use std::path::Path;
use std::sync::Arc;

struct Own {
    name: &'static str,
    /// The part of the directive after the name, as it is written in settings.
    directive: &'static str,
    /// What is visible without settings, by the look of the line alone.
    alone: &'static [&'static str],
}

const ALL: &[&str] = &[
    "client", "method", "url", "query", "status", "agent", "referer", "host", "size", "duration",
    "time",
];

/// The owner's formats have ready ones, so everything is visible without settings too.
const EVERY: &[&str] = &[
    "client", "method", "url", "query", "status", "agent", "referer", "host", "size", "duration",
    "time", "upstream", "apikey", "user_id", "body",
];

const FORMATS: &[Own] = &[
    // three formats of the owner
    Own {
        name: "main",
        directive: r#"'$remote_addr - $remote_user [$time_local] "$host"  to: "$upstream_addr" "$request" '
                    '$status $body_bytes_sent "$http_referer" '
                    '"$http_user_agent" "$http_x_forwarded_for"'"#,
        alone: EVERY,
    },
    Own {
        name: "custom",
        directive: r#"'$remote_addr - $remote_user [$time_local] "$host" to: "$upstream_addr" "$request" '
                    'st: $status $body_bytes_sent ref: "$http_referer" '
                    'agent: "$http_user_agent" forw: "$http_x_forwarded_for" body: "$request_body"'"#,
        alone: EVERY,
    },
    Own {
        name: "vhost",
        directive: r#"'$remote_addr - "$arg_apikey|$arg_user_id" [$time_local] $request_time "$host" "$request" $server_port $status $body_bytes_sent "$http_referer" "$http_user_agent" "$http_x_forwarded_for" $sent_http_content_type "$req_body_start$req_body_pwd$req_body_end" rt=$request_time  "$http_x_cdn_request"'"#,
        alone: EVERY,
    },
    Own {
        name: "elk_json",
        directive: r#"escape=json '{"@timestamp":"$time_iso8601","client":"$remote_addr","method":"$request_method","uri":"$request_uri",'
            '"status":$status,"bytes":$body_bytes_sent,"request_time":$request_time,"host":"$host","upstream":"$upstream_addr",'
            '"user_agent":"$http_user_agent","referer":"$http_referer","apikey":"$arg_apikey"}'"#,
        alone: ALL,
    },
    Own {
        name: "pairs",
        directive: r#"'time=$time_iso8601 ip=$remote_addr host=$host method=$request_method uri="$request_uri" status=$status bytes=$body_bytes_sent duration=$request_time ua="$http_user_agent" referer="$http_referer" upstream="$upstream_addr"'"#,
        alone: ALL,
    },
    Own {
        name: "pipes",
        directive: r#"'$remote_addr|$time_iso8601|$host|$request_method|$request_uri|$status|$body_bytes_sent|$request_time|$http_user_agent|$http_referer|$arg_apikey'"#,
        alone: &["client", "time", "status", "method", "url", "query"],
    },
    Own {
        name: "tabs",
        directive: r#"'$time_iso8601\t$remote_addr\t$request_method\t$request_uri\t$status\t$body_bytes_sent\t$request_time\t$http_user_agent\t$host'"#,
        alone: &["client", "time", "status", "method", "url", "query"],
    },
    Own {
        name: "host_first",
        directive: r#"'$host $remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_referer" "$http_user_agent"'"#,
        alone: ALL,
    },
    Own {
        name: "forwarded",
        directive: r#"'$http_x_forwarded_for - [$time_local] "$request" $status $body_bytes_sent "$http_user_agent" $request_time'"#,
        alone: ALL,
    },
    Own {
        name: "upstreams",
        directive: r#"'$remote_addr [$time_local] "$request" $status $body_bytes_sent rt=$request_time uct="$upstream_connect_time" uht="$upstream_header_time" urt="$upstream_response_time" "$upstream_addr" "$http_user_agent"'"#,
        alone: ALL,
    },
    Own {
        name: "msec",
        directive: r#"'$msec $request_time $remote_addr $status $request_method $scheme://$host$request_uri $body_bytes_sent "$http_user_agent"'"#,
        alone: &["client", "time", "status", "method", "agent"],
    },
    Own {
        name: "split",
        directive: r#"'[$time_iso8601] $remote_addr $scheme $request_method $uri $args $status $ssl_protocol $geoip_country_code "$http_user_agent"'"#,
        alone: &["client", "time", "status", "method", "url", "agent"],
    },
];

/// Values of one request. Names as in nginx.
struct Request {
    row: Vec<String>,
    index: usize,
}

impl Request {
    fn path(&self) -> (&str, &str) {
        self.row[2].split_once('?').unwrap_or((&self.row[2], ""))
    }

    fn status(&self) -> u16 {
        [200, 200, 404, 200, 503, 301][self.index % 6]
    }

    fn body(&self) -> String {
        match self.index % 5 {
            0 => "name=Anna+Li&city=%D0%9C%D0%BE%D1%81%D0%BA%D0%B2%D0%B0&password=secret".into(),
            1 => r#"{"order":{"id":17,"note":"say \"hi\"\n"},"tags":["a","b"]}"#.into(),
            2 => "x=".to_string() + &"long ".repeat(4000),
            3 => "line one\r\nline two \u{1}".into(),
            _ => String::new(),
        }
    }

    fn get(&self, name: &str) -> String {
        let at = self.index as i64;
        let part = |n: usize| self.row[n].replace('-', if self.row[n] == "-" { "" } else { "-" });
        match name {
            "remote_addr" => self.row[0].clone(),
            "http_x_forwarded_for" => format!("{}, 172.16.0.9", self.row[0]),
            "request" => format!("{} {} HTTP/1.1", self.row[1], self.row[2]),
            "request_method" => self.row[1].clone(),
            "request_uri" => self.row[2].clone(),
            "uri" => self.path().0.into(),
            "args" => self.path().1.into(),
            "status" => self.status().to_string(),
            "body_bytes_sent" => (at * 7 + 1).to_string(),
            "request_time" => format!("{}.{:03}", at % 3, at % 1000),
            "upstream_connect_time" | "upstream_header_time" | "upstream_response_time" => {
                if at % 3 == 0 {
                    "0.001, 0.020".into()
                } else {
                    "0.004".into()
                }
            }
            "upstream_addr" => [
                "10.0.0.5:8080",
                "10.0.0.5:8080, 10.0.0.6:8080 : 10.0.0.7:9000",
                "unix:/run/app.sock",
                "",
            ][self.index % 4]
                .into(),
            "http_user_agent" => part(3),
            "http_referer" => part(4),
            "host" => format!("shop{}.example", at % 3),
            "server_port" => "443".into(),
            "scheme" => "https".into(),
            "arg_apikey" => {
                if at % 7 == 0 {
                    String::new()
                } else {
                    format!("key-{:03}", at % 20)
                }
            }
            "arg_user_id" => (at % 50).to_string(),
            "sent_http_content_type" => "text/html; charset=utf-8".into(),
            "req_body_start" => self.body(),
            "request_body" => self.body(),
            "time_local" => format!("31/Dec/2026:10:{:02}:{:02} +0000", at / 60, at % 60),
            "time_iso8601" => format!("2026-12-31T10:{:02}:{:02}+00:00", at / 60, at % 60),
            "msec" => format!("{}.{:03}", 1_798_711_200 + at, 0),
            "ssl_protocol" => "TLSv1.3".into(),
            "ssl_cipher" => "TLS_AES_128_GCM_SHA256".into(),
            "connection" => (80_000 + at * 3).to_string(),
            "connection_requests" => (at % 4 + 1).to_string(),
            "request_id" => format!(
                "{:032x}",
                (at as u128 + 1) * 0x1234_5678_9abc_def0_1234_5678_9abc
            ),
            "request_length" => (200 + at * 37 % 700).to_string(),
            "bytes_sent" => (at * 7 + 230).to_string(),
            "upstream_status" => {
                if at % 4 == 3 {
                    String::new()
                } else {
                    self.status().to_string()
                }
            }
            "upstream_cache_status" => ["HIT", "MISS", "EXPIRED"][self.index % 3].into(),
            "http_x_real_ip" => self.row[0].clone(),
            "server_addr" => "10.99.0.1".into(),
            "remote_port" => (30_000 + at * 7919 % 30_000).to_string(),
            "gzip_ratio" => {
                if at % 3 == 0 {
                    String::new()
                } else {
                    format!("{}.{:02}", at % 5 + 1, at % 100)
                }
            }
            "pipe" => [".", "p"][self.index % 2].into(),
            "inner_body" => format!("POST /inner/{at} HTTP/1.1"),
            _ => String::new(),
        }
    }

    fn want(&self, field: &str) -> String {
        let at = self.index as i64;
        match field {
            "client" => self.row[0].clone(),
            "method" => self.row[1].clone(),
            "url" => self.path().0.into(),
            "query" => self.path().1.into(),
            "status" => self.status().to_string(),
            "agent" => self.get("http_user_agent"),
            "referer" => self.get("http_referer"),
            "host" => self.get("host"),
            "size" => (at * 7 + 1).to_string(),
            "duration" => ((at % 3) * 1_000_000 + at % 1000 * 1000).to_string(),
            "time" => ((1_798_711_200 + at) * 1000).to_string(),
            "upstream" => self.get("upstream_addr"),
            "apikey" => self.get("arg_apikey"),
            "user_id" => self.get("arg_user_id"),
            "body" => self.body(),
            other => panic!("{other}"),
        }
    }
}

/// Literals and variables of the directive joined from the quotes.
fn body(directive: &str) -> String {
    directive
        .split('\'')
        .skip(1)
        .step_by(2)
        .collect::<String>()
        .replace("\\t", "\t")
}

fn requests() -> Vec<Request> {
    plan()
        .into_iter()
        .take(300)
        .enumerate()
        .map(|(index, row)| Request { row, index })
        .collect()
}

fn write(path: &Path, own: &Own) -> Vec<Request> {
    let all = requests();
    let format = body(own.directive);
    // three variables of the body stand with nothing between them, nginx writes the empty ones as `-`; here the whole
    // body is in the first one
    let format = format.replace("$req_body_pwd$req_body_end", "");
    let text: String = all
        .iter()
        .map(|r| {
            render(&format, own.directive.starts_with("escape=json"), &|name| {
                r.get(name)
            }) + "\n"
        })
        .collect();
    std::fs::write(path, text).unwrap();
    all
}

/// Settings with one own format.
fn with(dir: &tempfile::TempDir, line: &str) -> Arc<Config> {
    own(
        dir,
        &format!("[[format]]\nname = \"own\"\nline = '''\n{line}'''\n"),
    )
}

fn found(conf: &Path) -> Arc<Config> {
    Arc::new(Config::load(&Places {
        files: Vec::new(),
        servers: vec![conf.to_path_buf()],
    }))
}

/// Fields that this format writes at all.
fn present(own: &Own) -> Vec<&'static str> {
    let has = |any: &[&str]| any.iter().any(|v| own.directive.contains(&format!("${v}")));
    let vars: [(&str, &[&str]); 15] = [
        ("client", &["remote_addr", "http_x_forwarded_for"]),
        ("method", &["request ", "request\"", "request_method"]),
        ("url", &["request\"", "request_uri", "uri"]),
        ("query", &["request\"", "request_uri", "args"]),
        ("status", &["status"]),
        ("agent", &["http_user_agent"]),
        ("referer", &["http_referer"]),
        ("host", &["host"]),
        ("size", &["body_bytes_sent"]),
        ("duration", &["request_time"]),
        ("time", &["time_local", "time_iso8601", "msec"]),
        ("upstream", &["upstream_addr"]),
        ("apikey", &["arg_apikey"]),
        ("user_id", &["arg_user_id"]),
        ("body", &["request_body", "req_body_start"]),
    ];
    vars.iter()
        .filter(|(_, any)| has(any))
        .map(|(f, _)| *f)
        .collect()
}

/// How many values of each field did not match.
fn wrong(
    path: &Path,
    config: Arc<Config>,
    all: &[Request],
    check: &[&str],
) -> (String, Vec<String>) {
    let (store, reader) = load(Options {
        config,
        ..options(path)
    })
    .unwrap();
    let mut out = Vec::new();
    if store.data.len() as usize != all.len() || store.stats.unparsed > 0 {
        out.push(format!(
            "{} rows, {} unparsed",
            store.data.len(),
            store.stats.unparsed
        ));
        return (reader.name(), out);
    }
    for field in check {
        let mut bad = Vec::new();
        for request in all {
            let row = store.data.row(request.index as u32);
            let got = match *field {
                "size" => row.size.to_string(),
                "duration" => micros(row.duration).to_string(),
                "time" => row.time.to_string(),
                name => value(&fields(&store, request.index as u32), name).to_string(),
            };
            let got = if got == "-" { String::new() } else { got };
            let want = request.want(field);
            if got != want || row.kind != Kind::Request {
                bad.push(format!("{want:.60?} read as {got:.60?}"));
            }
        }
        if !bad.is_empty() {
            out.push(format!(
                "{field}: {} of {}: {}",
                bad.len(),
                all.len(),
                bad[0]
            ));
        }
    }
    (reader.name(), out)
}

#[test]
fn every_format_every_way() {
    let dir = temp();
    let conf = file(
        &dir,
        "nginx.conf",
        FORMATS
            .iter()
            .map(|f| format!("log_format {} {};\n", f.name, f.directive))
            .collect::<String>(),
    );
    assert_eq!(servers::read(&conf).len(), FORMATS.len());
    let mut problems = Vec::new();
    for own in FORMATS {
        let path = dir.path().join(format!("{}.log", own.name));
        let all = write(&path, own);
        let check = present(own);
        for (way, config, check) in [
            (
                "pasted",
                with(&dir, &format!("log_format {} {};", own.name, own.directive)),
                &check[..],
            ),
            (
                "the bare format",
                with(&dir, &body(own.directive)),
                &check[..],
            ),
            (
                "path",
                common::own(&dir, &format!("[[format]]\nfrom = '{}'\n", conf.display())),
                &check[..],
            ),
            ("the server's own config", found(&conf), &check[..]),
            ("no options", built_in(), own.alone),
        ] {
            let check: Vec<&str> = check
                .iter()
                .filter(|f| present(own).contains(f))
                .copied()
                .collect();
            let (name, bad) = wrong(&path, config, &all, &check);
            println!(
                "{:<12} {way:<24} {name:<34} {} fields × {} lines, {} wrong",
                own.name,
                check.len(),
                all.len(),
                bad.len()
            );
            problems.extend(
                bad.into_iter()
                    .map(|b| format!("{} by {way} ({name}): {b}", own.name)),
            );
            // exactly this format is chosen, not a similar one
            if way == "path" || way == "the server's own config" {
                assert!(
                    name == own.name || own.name == "elk_json" || own.name == "pairs",
                    "{} by {way} was read as {name}",
                    own.name
                );
            }
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Foreign formats without a single hint: a value is either under its own name or under the number of its column, but
/// not under a wrong name.
#[test]
fn a_doubtful_column_stays_unnamed() {
    const COMBINED: &str = r#"$remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_referer" "$http_user_agent""#;
    const FOREIGN: [&str; 33] = [
        "{} $connection $connection_requests",
        "{} $request_id $server_port",
        "{} $server_port",
        "{} $connection",
        "{} $request_length",
        "{} $request_length $request_time",
        "{} $request_time $request_length",
        "{} $request_time $upstream_response_time $pipe",
        "{} took=$request_time",
        "{} \"$gzip_ratio\"",
        "{} $ssl_protocol $ssl_cipher",
        "{} \"$http_x_forwarded_for\" \"$host\" $request_time $upstream_addr",
        "{} uct=\"$upstream_connect_time\" urt=\"$upstream_response_time\"",
        "{} \"$sent_http_content_type\" \"$http_x_forwarded_for\"",
        "{} $upstream_status \"$upstream_addr\"",
        "{} \"$request_body\"",
        r#"$remote_addr - $remote_user [$time_local] "$request" $status $upstream_status $body_bytes_sent "$http_referer" "$http_user_agent""#,
        r#"$remote_addr - $remote_user [$time_local] "$request" $status $request_length $bytes_sent "$http_referer" "$http_user_agent""#,
        r#"$remote_addr - $remote_user [$time_local] "$request" $status $request_length $bytes_sent"#,
        r#"$remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$http_user_agent" "$http_referer""#,
        r#"$remote_addr - $remote_user [$time_local] "$request" $status $body_bytes_sent "$request_body""#,
        r#"$remote_addr - $remote_user [$time_local] "$inner_body" "$request" $status $body_bytes_sent"#,
        r#"$connection $remote_addr [$time_local] "$request" $request_length $status "$http_user_agent""#,
        "$msec\t$connection\t$remote_addr\t$status\t$request_method\t$request_uri\t$request_length\t$request_time",
        r#"$http_x_real_ip $remote_addr - [$time_local] "$request" $status $body_bytes_sent "$http_referer" "$http_user_agent""#,
        r#"$server_addr $remote_addr [$time_local] "$request" $status $body_bytes_sent"#,
        r#"$remote_addr [$time_local] $status "$request" $request_time"#,
        r#"$time_iso8601 $status $request_time $remote_addr "$request" "$http_user_agent""#,
        r#"$host $server_port $remote_addr [$time_local] "$request" $status $body_bytes_sent"#,
        r#"$remote_addr - [$time_local] "$request" $upstream_cache_status $status $body_bytes_sent"#,
        "$remote_addr|$host|$time_iso8601|$request|$status|$body_bytes_sent|$request_time",
        r#"$time_iso8601 client=$remote_addr request="$request" status=$status bytes=$bytes_sent took=$request_time"#,
        r#"$remote_addr $remote_port $time_iso8601 $status $body_bytes_sent $request_time "$request""#,
    ];
    // all this must be visible at least under a number
    const OTHER: [&str; 12] = [
        "connection",
        "request_id",
        "server_port",
        "request_length",
        "upstream_status",
        "upstream_cache_status",
        "ssl_cipher",
        "remote_port",
        "gzip_ratio",
        "sent_http_content_type",
        "request_body",
        "inner_body",
    ];
    // nginx always has empty responses, and it writes them as a zero
    let get = |r: &Request, name: &str| {
        if name == "body_bytes_sent" && r.index.is_multiple_of(10) {
            "0".into()
        } else {
            r.get(name)
        }
    };
    let dir = temp();
    let mut problems = Vec::new();
    for (number, format) in FOREIGN.iter().enumerate() {
        let format = format.replace("{}", COMBINED);
        let all = requests();
        let path = file(
            &dir,
            &format!("{number}.log"),
            all.iter()
                .map(|r| render(&format, false, &|name| get(r, name)) + "\n")
                .collect::<String>(),
        );
        let (store, reader) = load(options(&path)).unwrap();
        let has = |name: &str| {
            format
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|v| v == name)
        };
        let mut wrong: std::collections::BTreeMap<&str, (usize, String)> = Default::default();
        let mut bad = |field, text: String| wrong.entry(field).or_insert((0, text)).0 += 1;
        for request in &all {
            let row = store.data.row(request.index as u32);
            let got = fields(&store, request.index as u32);
            let size = if row.size == NO_SIZE {
                String::new()
            } else {
                row.size.to_string()
            };
            let duration = if row.duration == NO_DURATION {
                String::new()
            } else {
                micros(row.duration).to_string()
            };
            let texts = [
                "client", "method", "url", "status", "agent", "referer", "host",
            ]
            .map(|name| (name, value(&got, name).to_string()));
            for (name, got) in texts
                .into_iter()
                .chain([("size", size), ("duration", duration)])
            {
                let source = match name {
                    "agent" => "http_user_agent",
                    "referer" => "http_referer",
                    "host" => "host",
                    "size" if has("bytes_sent") => "bytes_sent",
                    "size" => "body_bytes_sent",
                    "duration" => "request_time",
                    _ => "",
                };
                let want = if !source.is_empty() && !has(source) {
                    String::new()
                } else if source.ends_with("bytes_sent") {
                    get(request, source)
                } else {
                    request.want(name)
                };
                if got != want && (source.is_empty() || !got.is_empty()) {
                    bad(name, format!("{want:.40?} read as {got:.40?}"));
                }
            }
            for name in OTHER.into_iter().filter(|name| has(name)) {
                let want = request.get(name);
                if !want.is_empty() && !got.iter().any(|(_, value)| *value == want) {
                    bad(name, format!("{want:.40?} is not shown"));
                }
            }
        }
        println!("{:<12} {format}", reader.name());
        problems.extend(wrong.into_iter().map(|(field, (count, text))| {
            format!("{format} ({}): {field}: {count}: {text}", reader.name())
        }));
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// A real nginx.conf is full of what a simple parser stumbles over.
#[test]
fn a_real_config() {
    let dir = temp();
    std::fs::create_dir_all(dir.path().join("conf.d")).unwrap();
    let conf = file(
        &dir,
        "nginx.conf",
        r#"
user www-data;
error_log /var/log/nginx/error.log warn;
events { worker_connections 4096; use epoll; }
http {
    include blocked.conf;
    include /nowhere/*.conf;
    include mime.types;
    # log_format commented '$remote_addr';
    access_log /var/log/nginx/access.log custom;
    geo $limited { default 1; 192.0.2.0/24 0; }
    map $limited $limit { 1 $binary_remote_addr; 0 ""; }
    map $request_body $start {
        "~(?<head>.*)\&secret=[^\&;{}#]*.+"  $head;   # quotes hide ; { } and #
        default $request_body;
    }
    map $request_body $hidden { "~.*\&secret=[^\&]*.+" '&secret=****'; default ""; }
    map $http_upgrade $connection { default upgrade; '' close; }
    log_format custom '$remote_addr - $remote_user [$time_local] "$host" to: "$upstream_addr" "$request" '
                      'st: $status $body_bytes_sent ref: "$http_referer" '   # a comment between the parts
                      'agent: "$http_user_agent" forw: "$http_x_forwarded_for" body: "$request_body"';
    limit_req_zone $server_name zone=perserver:10m rate=850r/m;
    gzip_types text/plain application/json;
    include conf.d/*.conf;
    server {
        listen 80;
        location ~ /.git/ { deny all; try_files /none @fallback; }
        location ~* \.(png|jpe?g){1,2}$ { access_log off; }
        location @fallback { proxy_set_header Host $host; proxy_pass http://127.0.0.1:8080; }
    }
}
"#,
    );
    file(
        &dir,
        "conf.d/10-loop.conf",
        "include ../nginx.conf;\ninclude conf.d/*.conf;\nlog_format tiny \"$remote_addr $status\";\n",
    );
    file(
        &dir,
        "conf.d/20-json.conf",
        "log_format elk escape=json '{\"ip\":\"$remote_addr\",'\n  '\"status\":\"$status\"}';\n",
    );
    let formats = servers::read(&conf);
    let names: Vec<&str> = formats.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["custom", "tiny", "elk"]);
    assert_eq!(
        formats[2].format,
        r#"{"ip":"$remote_addr","status":"$status"}"#
    );
    let own = FORMATS.iter().find(|f| f.name == "custom").unwrap();
    assert_eq!(formats[0].format, body(own.directive));
    let path = dir.path().join("a.log");
    let all = write(&path, own);
    let (name, bad) = wrong(
        &path,
        common::own(&dir, &format!("[[format]]\nfrom = '{}'\n", conf.display())),
        &all,
        &present(own),
    );
    assert_eq!((name.as_str(), bad), ("custom", Vec::new()));
    // nothing is said about what is not there; what was not found in a named file is told
    assert!(servers::read(&dir.path().join("absent.conf")).is_empty());
    let empty = file(&dir, "empty.conf", "user www-data;");
    let error = problem(&dir, &format!("from = '{}'", empty.display()));
    assert!(error.contains("no log_format or LogFormat"), "{error}");
}

/// Apache: `LogFormat` from a file, together with `ServerRoot` and `IncludeOptional`.
#[test]
fn apache_config() {
    let dir = temp();
    std::fs::create_dir_all(dir.path().join("extra")).unwrap();
    let conf = file(
        &dir,
        "httpd.conf",
        format!(
            "ServerRoot \"{}\"\nIncludeOptional extra/*.conf\n<IfModule log_config_module>\n  LogFormat \"%h %l %u %t \\\"%r\\\" %>s %b\" common\n</IfModule>\n",
            dir.path().display()
        ),
    );
    file(
        &dir,
        "extra/own.conf",
        "LogFormat \"%{Host}i|%a|%{%Y-%m-%dT%H:%M:%S%z}t|%m|%U|%>s|%B|%D|%{X-Api-Key}i|%{User-Agent}i\" own\n",
    );
    let line = |i: u32| {
        format!(
            "shop.example|192.0.2.{i}|2026-12-31T10:00:{i:02}+0000|GET|/a/{i}|200|{}|{}|key{}|curl/8.0\n",
            i * 10,
            i * 1000,
            i % 3
        )
    };
    let path = file(&dir, "a.log", (0..40).map(line).collect::<String>());
    for config in [
        own(&dir, &format!("[[format]]\nfrom = '{}'\n", conf.display())),
        found(&conf),
    ] {
        let (store, reader) = load(Options {
            config,
            ..options(&path)
        })
        .unwrap();
        assert_eq!(
            (
                reader.name().as_str(),
                store.stats.requests,
                store.stats.unparsed
            ),
            ("own", 40, 0)
        );
        let got = fields(&store, 7);
        let row = store.data.row(7);
        assert_eq!(
            (
                value(&got, "client"),
                value(&got, "url"),
                value(&got, "host"),
                value(&got, "x-api-key").len() + value(&got, "x_api_key").len()
            ),
            ("192.0.2.7", "/a/7", "shop.example", 4)
        );
        assert_eq!(
            (row.size, micros(row.duration), row.time),
            (70, 7000, (1_798_711_200 + 7) * 1000)
        );
    }
}

/// An application of one's own: short names, own fields, units of a duration, a tail, a time with a space at the end,
/// aligned columns.
#[test]
fn own_application() {
    let dir = temp();
    let read = |name: &str, format: &str, date: Option<&str>, text: String| {
        let path = file(&dir, name, text);
        let time = date.map_or(String::new(), |time| format!("time = \"{time}\"\n"));
        load(Options {
            config: own(
                &dir,
                &format!("[[format]]\nname = \"own\"\n{time}line = '{format}'\n"),
            ),
            ..options(&path)
        })
        .unwrap()
        .0
    };
    let store = read("app.log", "$time $level [$module] $source: $message", None, (0..30).map(|i| format!("2026-12-31 10:00:{i:02}.250   {:<5}   [billing]  worker-{}:   order {i} is \"done\"; a=b\n", ["INFO", "WARN", "ERROR"][i % 3], i % 2)).collect());
    let got = fields(&store, 4);
    assert_eq!(
        (
            store.stats.messages,
            store.stats.unparsed,
            store.stats.levels[5],
            store.stats.levels[6]
        ),
        (30, 0, 10, 10)
    );
    assert_eq!(
        (
            value(&got, "module"),
            value(&got, "source"),
            value(&got, "message"),
            value(&got, "level")
        ),
        ("billing", "worker-0", "order 4 is \"done\"; a=b", "warn")
    );
    assert_eq!(store.data.row(4).time, (1_798_711_200 + 4) * 1000 + 250);

    for (unit, want) in [
        ("s", 1_500_000_000),
        ("ms", 1_500_000),
        ("us", 1500),
        ("ns", 2),
    ] {
        let store = read(
            "unit.log",
            &format!("$ip $_ $method $url $status $duration_{unit} $size"),
            None,
            "192.0.2.1 skipped GET /a?b=1 200 1500 77 and more\n".repeat(30),
        );
        let (row, got) = (store.data.row(3), fields(&store, 3));
        // a duration is stored with a precision of 0.1%
        assert!(
            micros(row.duration).abs_diff(want) * 500 <= want,
            "{unit}: {}",
            micros(row.duration)
        );
        assert_eq!(
            (
                row.size,
                row.status,
                value(&got, "rest"),
                value(&got, "query")
            ),
            (77, 200, "and more", "b=1")
        );
        assert!(got.iter().all(|(name, _)| name != "_"));
    }
    // V13: a time with a space at the end; V02: a time of its own
    let store = read(
        "last.log",
        "$ip|$status|$url|$time",
        None,
        "192.0.2.1|200|/a|2026-12-31 10:00:07\n".repeat(120),
    );
    assert_eq!(
        (store.stats.requests, store.data.row(1).time),
        (120, (1_798_711_200 + 7) * 1000)
    );
    let store = read(
        "exotic.log",
        "$ip|$status|$url|$time",
        Some("%d~%m~%Y %H-%M-%S"),
        "192.0.2.1|200|/a|31~12~2026 10-00-07\n".repeat(120),
    );
    assert_eq!(
        (
            store.stats.requests,
            store.data.row(1).time,
            value(&fields(&store, 1), "url")
        ),
        (120, (1_798_711_200 + 7) * 1000, "/a")
    );
}

/// The name of a server before a bar looks like the output of docker compose, but a written format matters more than
/// a guess.
#[test]
fn a_written_format_beats_the_wrapping() {
    let dir = temp();
    let line = |i: usize| format!("shop-{} | {} | 200 | GET /a/{i}\n", i % 3, i % 7);
    let path = file(&dir, "a.log", (0..90).map(line).collect::<String>());
    let format = "$host | $shard | $status | $method $url";
    let conf = file(&dir, "nginx.conf", format!("log_format own '{format}';\n"));
    for config in [with(&dir, format), found(&conf)] {
        let (store, reader) = load(Options {
            config,
            ..options(&path)
        })
        .unwrap();
        assert!(reader.wraps.is_empty());
        let got = fields(&store, 5);
        assert_eq!(
            (
                value(&got, "host"),
                value(&got, "shard"),
                value(&got, "url")
            ),
            ("shop-2", "5", "/a/5")
        );
    }
}

/// What the program says about a wrong format; the rest works meanwhile.
fn problem(dir: &tempfile::TempDir, format: &str) -> String {
    let path = file(
        dir,
        FILE,
        format!("\n[[format]]\nname = \"own\"\n{format}\n"),
    );
    let config = Config::load(&Places {
        files: vec![path],
        servers: Vec::new(),
    });
    assert_eq!(config.formats.len(), built_in().formats.len());
    config.problems.concat()
}

/// Errors name the file, the line and the reason.
#[test]
fn mistakes_name_the_place() {
    let dir = temp();
    for (format, sign) in [
        ("line = '$ip$size x'", "column 1"),
        ("line = '[$time] $ip$user'", "$ip from $user"),
        ("line = 'nothing here'", "no fields"),
        ("lime = '$ip'", "lime"),
        ("about = 'nothing to read by'", "exactly one of"),
        ("line = '$ip'\nfields = { client = \"a\" }", "json = true"),
        ("line = '$ip", "string"),
    ] {
        let error = problem(&dir, format);
        assert!(
            error.contains(sign) && error.contains(".logutil.toml:"),
            "{format}: {error}"
        );
    }
}

/// Logs of applications have formats of their own, and these formats do not take lines of other programs.
/// Two formats under one name cannot be told apart on the screen, and an entry of the user would replace both.
#[test]
fn names_are_different() {
    let mut names = std::collections::BTreeSet::new();
    for format in &common::built_in().formats {
        assert!(names.insert(&format.name), "{} is there twice", format.name);
    }
}

#[test]
fn application_logs_are_named() {
    for (name, format, field) in [
        ("nginx.error", "nginx_error", "pid"),
        ("apache.error", "apache_error", "process"),
        ("mysql.error", "mysql_error", "code"),
        ("mariadb.error", "mariadb_error", "thread"),
        ("postgres", "postgres", "pid"),
        ("redis", "redis", "role"),
        ("clickhouse", "clickhouse", "query_id"),
        ("rabbitmq", "rabbitmq", "process"),
        ("keycloak", "keycloak", "thread"),
        ("php-fpm.slow", "php-fpm_slow", "script"),
        ("laravel", "laravel", "level"),
        ("traefik.json", "traefik_json", "RouterName"),
        ("postgres.json", "postgres_json", "backend_type"),
        ("mysql.json", "mysql_json", "err_code"),
        ("clickhouse.json", "clickhouse_json", "query_id"),
        ("rabbitmq.json", "rabbitmq_json", "pid"),
        ("vault.json", "hashicorp_json", "level"),
        ("keycloak.json", "keycloak_json", "threadName"),
        ("nest.json", "nest_json", "pid"),
        ("rails.json", "rails_json", "controller"),
        ("dotnet.json", "dotnet_json", "EventId"),
    ] {
        let (store, reader) = common::read(&common::log(&format!("{name}.log")));
        assert!(
            reader.name().split([' ', '·']).any(|n| n == format),
            "{name}: {}",
            reader.name()
        );
        let has = (0..store.data.len()).any(|i| {
            common::fields(&store, i)
                .iter()
                .any(|(n, v)| n == field && !v.is_empty())
        });
        assert!(has, "{name}: {field}");
    }
    for name in [
        "envoy.runtime",
        "etcd",
        "laravel",
        "symfony",
        "gunicorn.error",
        "opensearch",
    ] {
        let (_, reader) = common::read(&common::log(&format!("{name}.log")));
        let got = reader.name();
        for format in [
            "mysql",
            "postgres",
            "redis",
            "clickhouse",
            "rabbitmq",
            "php-fpm",
            "nginx",
        ] {
            assert!(!got.contains(format), "{name}: {got}");
        }
    }
}
