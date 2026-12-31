# Changelog

## 0.21.0

### Formats

- A JSON format says what is taken from where: `json = true` and `fields = { client = "ClientHost", status = "DownstreamStatus" }`.
  The order of the keys does not matter, `request.uri` leads inside an object, any other name on the left becomes a field of your own.
  All built-in JSON formats are written this way. It replaces `json = ["..."]`, the list of texts to recognise a program by.
- MySQL, MariaDB, PostgreSQL, Redis, ClickHouse, RabbitMQ, Kafka, php-fpm and the error logs of nginx and Apache have real line
  formats instead of `text = true`: they are named on the screen and give more fields (`pid`, `thread`, `code`, `query_id`).
  `text = true` is removed, a log without a format is read by its look as before.
- The duration in JSON of logrus is read as nanoseconds: 73 ms was shown as 20 hours.
- One log with lines of a JSON program and other JSON lines keeps the meaning of the program's fields.

### Settings

- `.logutil.toml` is found from any subfolder of a project: the nearest one is taken, from the current folder up through its parents.
  When there is none, it is looked for from the folder of the log and up.
- The screen, the picker and printing in a terminal name the `.logutil.toml` in use. `--no-config` ignores it.
- A relative `file` in `[options]` is counted from the folder of the `.logutil.toml` it is written in, not from the current folder.

## 0.20.0

The program is rewritten: engine, interface and tests.

### Breaking

- `--enable-*` and `--no-clear` are removed: all tabs are always there, and nothing is ever thrown away.
- `--regex` and `--date-format` are removed. A format of your own is written into `.logutil.toml` and is found by itself:
  `--regex '^(?<ip>\S+) \[(?<time>[^\]]+)\] (?<status>\d+) (?<url>\S+)$'` becomes

  ```toml
  [[format]]
  name = "my"
  line = '$ip [$time] $status $url'
  ```
- `--show-ips` and `--show-urls` are now `--show ip` and `--show url`; the tables look the same. They read the whole file when
  `--count` is not given and print only the table to stdout. A removed option names the new one.
- `Enter` opens details; `y` or `c` copies.
- Time without a zone is read as the time of this machine.
- Search is opened with `/`; before, any letter on the tab with requests began it.
- URLs are counted without the query string.
- Blocking of IP addresses in Security is removed: it blocked nothing.

### Added

- The format is detected: nginx, Apache, Traefik, Caddy, HAProxy, Envoy, IIS, AWS, php-fpm, Kafka, PostgreSQL and many others,
  any JSON, logfmt, CSV, W3C and application logs. Docker, Kubernetes, compose and syslog envelopes are taken off.
- `.logutil.toml` in the home or the current folder: your own formats (a pasted nginx `log_format` or Apache `LogFormat` too), bots,
  attack signs, field names and tabs. `--preset` and `--list-presets` know them. Formats of the nginx and Apache installed on this
  machine are tried by themselves.
- Every option can be written in the section `[options]` of `.logutil.toml`: `file`, `count`, `preset`, `filter`, `show`, `follow`, `top`,
  `log-to-file`. The command line wins, then the current folder, then the home folder. `--follow=false`, `--log-to-file=false`,
  `--preset auto`, `--show ''` and `--filter ''` cancel a written one.
- `--show NAME` prints any tab, any field or `all`: `--show security`, `--show apikey`, `--show ip,url,bots`.
  Plural names work too: `--show ips,urls`.
- `-f` prints new records right in the console; with `--show` the tables are renewed in place every second.
- `--filter 'status >= 500'` for printing, following and the screen; `F` sets the same on the screen: `=`, `!=`, `>`, `>=`, `<`, `<=`,
  `contains`, also for size and duration. An unknown field is an error that names similar ones.
- Every field of the log: in details, for grouping (`b`), for filters, for printing, including arguments of the address and the
  body of the request. A field whose meaning is not certain is called `field 7`, not guessed.
- A bare fraction under `took`, `duration`, `elapsed` is seconds, a bare integer milliseconds.
- Lists of bots, scanners and attack signs are renewed. A bot that is not in the list is shown under its own name. Bots and
  Security use one list of scanners. Full lists are in `extra/`.
- The format can be changed on the screen (`p`).
- Standard input (`-`), gzip, zstd, xz, bzip2, lz4, UTF-16, rotation and truncation of the followed file.
- Details of a record, client, URL, code, bot and hour; filter of all tabs; search with highlighting; sorting; help; mouse.
- Percentiles, traffic, levels and sources of application logs, lines that were not recognised.
- The screen works in a window of any size: panels rearrange, and graphs fit their width.
- `install.sh` and `install.ps1` install and update the program with one line.
- Documentation with pictures: https://s00d.github.io/logutil/.
- File picker with the detected format and a preview; `logutil FOLDER` opens it in that folder.
- Copying over SSH, 16-colour terminals, `NO_COLOR`.

### Fixed

- Numbers: durations with other units, statuses, times with zones, several records in one second, the last incomplete line.
- `--count -1` with a space, `--top` on the screen, errors with a non-zero exit code before the screen opens.
- The terminal is restored after a failure and after `kill`.
- A damaged archive or a full disk is reported, and the exit code is not 0.
- Brute force is counted by attempts to log in, not by every visit of an admin page.

### Speed

- A 724 MB log is read in 0.3 s instead of 38 s, with 0.2 GB of memory instead of 3.3 GB. That is
  with the file already in the memory of the system; from a slow disk the disk is the limit.
- Millions of different clients and URLs do not freeze the screen.
