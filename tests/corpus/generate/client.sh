#!/bin/sh
# Runs inside the client container: replays the plan against host:port targets from real, distinct client addresses.
set -e
for target in "$@"; do
  curl -sf -o /dev/null --retry 900 --retry-delay 1 --retry-all-errors --max-time 10 "http://$target/healthz"
  while IFS="$(printf '\t')" read -r ip method path ua ref; do
    set -- -s -o /dev/null --max-time 20 --path-as-is --globoff --interface "$ip" -A "$ua" -X "$method" -H 'Host: shop.example'
    [ "$method" = HEAD ] && set -- "$@" -I
    [ "$method" = POST ] && set -- "$@" -d 'a=1'
    [ "$ip" = 10.77.1.3 ] && set -- "$@" -u alice:x
    [ "$ref" = - ] || set -- "$@" -e "$ref"
    curl "$@" "http://$target$path" || echo "curl $? $method $path"
  done < /gen/plan.tsv
  # Not HTTP at all: a TLS hello on the plain port, as every public server gets.
  printf '\026\003\001\002\000\001\000\001\374\003\003\r\n\r\n' | nc -w 2 "${target%:*}" "${target#*:}" >/dev/null || true
  echo "replayed $target"
done
