#!/usr/bin/env bash
# Regenerates the raw corpus: real programs in Docker, strictly one at a time.
#   tests/corpus/generate/run.sh [name ...]     names are files of capture/, default: all
# After each capture its containers, anonymous volumes and every image it pulled are removed.
# Images that were here before are never touched. Output: target/corpus-raw (or $OUT).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$here/../../../target/corpus-raw}; mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
export OUT here
L=logutil-corpus PHP=php:8.2-fpm-trixie
pulled=()

pull() { # image: fetch it only if missing, and remember to remove it
  docker image inspect "$1" >/dev/null 2>&1 && return
  local free; free=$(df -g "$here" | awk 'NR==2{print $4}')
  [ "$free" -ge 15 ] || { echo "only ${free} GB free, not pulling $1"; exit 1; }
  docker pull -q "$1"; pulled+=("$1")
}
run() { # name, docker run arguments: a detached container reachable as <name>
  local n=$1; shift
  docker run -d --name "$L-$n" --hostname "$n" --network "$L" --network-alias "$n" --label "$L=${role:-target}" \
    -v "$here:/gen:ro" -v "$OUT:/logs" "$@" >/dev/null
}
in_() { local n=$1; shift; docker exec -i "$L-$n" "$@"; }
logs() { docker logs "$L-$1" 2>&1; }
finish() { docker stop -t 10 "$L-$1" >/dev/null; } # lets the program flush its files
replay() { docker exec "$L-client" sh /gen/client.sh "$@"; }
wait_http() { docker exec "$L-client" curl -sf -o /dev/null --retry 900 --retry-delay 1 --retry-all-errors --max-time 10 "http://$1"; }
wait_log() { # name, pattern: until the program itself says it is ready
  perl -e 'alarm 900; exec @ARGV' bash -c 'grep -qE -m1 "$1" <(docker logs -f "$0" 2>&1)' "$L-$1" "$2" || { logs "$1" | tail -50; return 1; }
}
ver() { local n=$1; shift; local v; v=$("$@" 2>&1 | awk '/[0-9]\.[0-9]/ && !n++ {gsub(/\t/," "); print}'); echo "$n	$v" >> "$OUT/versions.tsv"; }
clean() { # role
  local ids; ids=$(docker ps -aq --filter "label=$L=$1"); [ -z "$ids" ] || docker rm -fv $ids >/dev/null
  if [ ${#pulled[@]} -gt 0 ]; then docker rmi "${pulled[@]}" | grep Untagged || true; pulled=(); fi
}
bye() { docker compose -f "$here/compose.yml" down -v --timeout 2 2>/dev/null || true; clean target; clean base; docker network rm "$L" >/dev/null 2>&1 || true; }
trap bye EXIT
bye
docker network create --subnet 10.77.0.0/16 --ip-range 10.77.200.0/24 "$L" >/dev/null
python3 "$here/plan.py" > "$here/plan.tsv"
role=base
run client --cap-add NET_ADMIN alpine tail -f /dev/null
in_ client sh -c 'apk add -q --no-cache curl && cut -f1 /gen/plan.tsv | sort -u | while read -r ip; do ip addr add "$ip/16" dev eth0; done'
run app dunglas/frankenphp:1-php8.2-trixie frankenphp run --config /gen/conf/frankenphp.Caddyfile
role=target
[ $# -gt 0 ] || set -- $(cd "$here/capture" && ls *.sh | sed 's/\.sh$//')
for t in "$@"; do
  echo "== $t  $(date +%T)"
  # Sourced, so that pulled images are known here. A failed command ends the whole run; bye() cleans up.
  made=$OUT/.made/$t; mkdir -p "$OUT/.made"
  [ ! -f "$made" ] || while IFS= read -r f; do rm -f "$f"; done < "$made" # programs append: start from nothing
  touch "$OUT/.started"
  . "$here/capture/$t.sh"
  find "$OUT" -maxdepth 1 -name '*.log' -newer "$OUT/.started" > "$made"
  clean target
done
echo "all done"
