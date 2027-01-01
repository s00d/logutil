<div align="center">

![logutil](https://github.com/s00d/logutil/blob/main/assets/logo.png?raw=true)

<a href="https://crates.io/crates/logutil" target="_blank"><img src="https://img.shields.io/crates/v/logutil?style=for-the-badge" alt="crates.io version"></a>
<a href="https://crates.io/crates/logutil" target="_blank"><img src="https://img.shields.io/crates/d/logutil?style=for-the-badge" alt="crates.io downloads"></a>
<a href="https://github.com/s00d/logutil/blob/main/LICENSE" target="_blank"><img src="https://img.shields.io/crates/l/logutil?style=for-the-badge" alt="crates.io license"></a>
<a href="https://github.com/s00d/logutil" target="_blank"><img src="https://img.shields.io/github/stars/s00d/logutil?style=for-the-badge" alt="GitHub stars"></a>

**A terminal analyser for logs of any size.**<br>
It detects the format by itself, reads gigabytes in seconds and keeps following the file.

[Install](#install) · [Quick start](#quick-start) · [Speed](#speed) · [Screen](#screen) · [Console](#console) · [Formats](#formats) · [Documentation](https://s00d.github.io/logutil/)

</div>

![The screen of logutil](https://github.com/s00d/logutil/blob/main/assets/img.gif?raw=true)

- **Any log.** Web servers, proxies, clouds, databases, JSON, logfmt, ordinary application logs, archives and streams. Nothing to set up.
- **Any field.** API key, user, host, an argument of the address, a value in the body: group by it, filter by it, print its top. Nothing is
  hidden or masked.
- **Answers, not lines.** Top clients and URLs, errors, percentiles, slow requests, attacks, bots, activity by hours.
- **Screen or console.** The same numbers in an interactive screen, in a printed table, or live like `tail -f`.
- **One small binary.** No server, no database, no index files.

## Install

macOS, Linux, FreeBSD:

```bash
curl -fsSL https://raw.githubusercontent.com/s00d/logutil/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/s00d/logutil/main/install.ps1 | iex
```

The same line updates an installed one. The script takes the file for your system from the
[latest release](https://github.com/s00d/logutil/releases/latest) and adds its folder to `PATH`; `LOGUTIL_DIR` chooses another folder.

With Rust: `cargo install --git https://github.com/s00d/logutil`.

## Quick start

```bash
logutil                              # choose a file
logutil access.log                   # new lines only, as they come
logutil access.log --count -1        # the whole file, then new lines
logutil access.log.1.gz --count -1   # an archive
docker logs -f web 2>&1 | logutil    # a stream

logutil access.log --show ip,url     # print the tops and exit
logutil access.log -f                # follow in the console
```

## Speed

**The speed depends on the disk.** These numbers are from a fast one: an Apple M1 Max with 10 cores, 64 GB of memory and an internal SSD
that reads about 5 GB/s. It is an nginx log, the middle of three runs, everything the tabs show is counted.

| Log | Records | From the disk | Already in the memory of the system | Memory used |
| --- | ---: | ---: | ---: | ---: |
| 1 GB | 2.2 million | 0.6 s | 0.3 s | 0.2 GB |
| 5 GB | 10.9 million | 2.5 s | 2.0 s | 0.7 GB |
| 10 GB | 21.9 million | 4.7 s | 3.6 s | 1.4 GB |

On a slower disk the disk is the limit, and no program can read a file faster than that: 5 GB take at least 10 s from an SSD of 500 MB/s
and at least 33 s from a hard disk of 150 MB/s. A file that was read recently may still be in the memory of the system, then the disk does not matter.

More in [Speed](https://s00d.github.io/logutil/reference/speed).

## Screen

| Tab | What is there |
|---|---|
| `1` Overview | graph, statuses, top clients and URLs |
| `2` Requests | all lines, newest first, with search |
| `3` Clients | every client and its requests; `b` puts any other field in its place |
| `4` Timeline | requests, errors and traffic by time |
| `5` Heatmap | hours by days, totals of days and weeks |
| `6` Security | signs of attacks, suspicious clients and the reasons |
| `7` Performance | percentiles, slowest requests and URLs |
| `8` Errors | codes, URLs and clients with errors |
| `9` Bots | search engines, AI crawlers, scanners, monitors, tools |
| Fields | every other field of the log and its values |

A tab without data is not shown, and other logs get their own: Queries for databases, Logins for sshd and dovecot, DNS, Mail,
Firewall.

In application logs clients become sources and URLs become messages; equal messages with different numbers are counted together.
Panels rearrange to fit a window of any size.

| Key | Action |
|---|---|
| `1`-`9`, `Tab` | tabs |
| `↑` `↓` `←` `→` | move, go to another panel |
| `Enter` / `Esc` | everything about the selected / back |
| `f` | show only the selected on all tabs; conditions add up |
| `F` | type a filter: `status >= 500`, `apikey = KEY`, `duration > 1s`, `url contains /api`, `error` |
| `b` | group by any field |
| `/` | search |
| `s`, `+` `-` | sorting, time step |
| `y` | copy, over SSH too |
| `p` | read the log as another format |
| `Space` | pause |
| `?` / `q` | all keys / quit |

The mouse works as well: click, double click, wheel, right click to go back.

## Console

`--show` prints any tab, any field, or `all`:

```bash
logutil access.log --show ips,urls --top 20
logutil access.log --show apikey
logutil access.log --show security,bots
logutil access.log --show errors --filter 'url contains /api'
logutil access.log --show arg.page --count 100000
```

`-f` follows the file and survives its rotation:

```bash
logutil access.log -f --filter 'status >= 500'
logutil access.log -f --show ip,status             # tables, redrawn in place
logutil access.log -f --filter error | grep api    # a pipe gets the original lines
```

| Option | Meaning | Default |
|---|---|---|
| `[FILE]` | log file, `-` for standard input, or a folder to choose a file in | a file picker |
| `-c`, `--count N` | last lines to read: `0` only new ones, `-1` the whole file | `0` on the screen, `-1` with `--show`, `10` with `-f` |
| `--show NAME` | print tabs and fields and exit | |
| `-f`, `--follow` | print new records as they come | |
| `--filter EXPR` | only matching records; repeat to add conditions | |
| `-t`, `--top N` | rows in the tables | `10` when printing |
| `--preset NAME` | force a format | detected |
| `--list-presets` | list known formats and the files that were read | |
| `--no-config` | read no `.logutil.toml` | |
| `--log-to-file` | write a diagnostic log to `app.log` | |

Any of them can be written down once in [`.logutil.toml`](https://s00d.github.io/logutil/guides/options); then plain `logutil` is enough.

## Formats

| Kind | What |
|---|---|
| Web servers and proxies | nginx, ingress-nginx, Apache, Traefik, Caddy, HAProxy, lighttpd, Tomcat, IIS, Squid, Envoy, Istio |
| Clouds | AWS ALB, ELB, S3, CloudFront, VPC Flow Logs, Google Cloud load balancer, Cloudflare |
| Applications | php-fpm, Django, aiohttp, morgan, pino, bunyan, zap, slog, Spring Boot, logback, log4j, Laravel, Symfony, Rails, .NET, NestJS, Keycloak, Python logging |
| DNS, mail, security | bind, dnsmasq, CoreDNS, Postfix, dovecot, sshd, fail2ban, ufw, Vault, Consul |
| Databases and queues | PostgreSQL, MySQL, MariaDB, MongoDB, Redis, ClickHouse, Kafka, RabbitMQ |
| By structure | JSON lines, logfmt, CSV and TSV with a header, W3C, any text with a time |

- A program that writes both text and JSON has two formats: `traefik` and `traefik_json`, `postgres` and `postgres_json`.
- Docker, compose, Kubernetes, syslog and journald wrappers are taken off first.
- One file may mix formats, and a stack trace stays with its message.
- gzip is unpacked by the program itself; zstd, xz, bzip2 and lz4 by the tools of the same name.
- What is not recognised is counted and shown, and what a log does not have is not on the screen.
- On a server your own `log_format` is read from the nginx and Apache configs.

Everything else is one entry in `.logutil.toml`, for example a format copied from `nginx.conf` as it is:

```toml
[[format]]
name = "shop"
line = '''
log_format shop '$remote_addr - "$arg_apikey" [$time_local] $request_time '
                '"$host" "$request" $status $body_bytes_sent "$http_user_agent"';
'''
```

The same file adds bots, signs of attacks, names of fields and whole tabs: see the [documentation](https://s00d.github.io/logutil/guides/own-format). Longer lists of
bots and attacks, renewed every day, are in [extra](extra).

## Development

```bash
cargo test
cargo bench                  # speed of the parser per format
vhs assets/demo.tape         # the animation above, see the file
```

`tests/corpus` holds logs of real programs. Changes are listed in the [changelog](CHANGELOG.md).

## License

[MIT](LICENSE)
