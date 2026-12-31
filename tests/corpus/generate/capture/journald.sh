# only the journal daemon of systemd, fed by systemd-cat and logger, read back by journalctl in every output format
run journald "$PHP" tail -f /dev/null
in_ journald sh -s <<'S'
set -e
apt-get -qq update && apt-get -qq install -y --no-install-recommends systemd bsdutils >/dev/null 2>&1
systemd-machine-id-setup >/dev/null 2>&1; mkdir -p /run/systemd/journal
/usr/lib/systemd/systemd-journald >/dev/null 2>&1 &
timeout 30 journalctl --sync
for i in $(seq 1 40); do case $i in *0) echo "<3>charge failed: payment $i declined";; *5) echo "<4>stock is low: $i left";; *) echo "<6>order $i created for café №$i";; esac; done | systemd-cat -t shop
logger -t nginx -p daemon.err 'upstream timed out'; logger -t nginx "$(printf 'first line\nsecond line')"
journalctl --sync
for o in short short-iso short-precise short-full json; do journalctl -o $o --no-pager > /logs/journald.$o.log; done
S
ver systemd in_ journald sh -c 'journalctl --version | tr "()" "  "'
