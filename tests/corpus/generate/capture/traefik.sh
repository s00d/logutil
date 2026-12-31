pull traefik:v3
t() { n=$1; shift; run "$n" traefik:v3 --entrypoints.web.address=:80 --providers.file.filename=/gen/conf/traefik.yml "$@"; replay "$n:80"; }
keep='--accesslog.fields.headers.names'
t traefik --log.level=DEBUG --log.format=json --accesslog.filepath=/logs/traefik.json.log --accesslog.format=json $keep.User-Agent=keep $keep.Referer=keep
t traefik-ua --log.level=DEBUG --accesslog.filepath=/logs/traefik.clf.log $keep.User-Agent=keep $keep.Referer=keep
t traefik-default --accesslog.filepath=/logs/traefik.clf-default.log
ver traefik in_ traefik traefik version
finish traefik; finish traefik-ua; logs traefik > "$OUT/traefik.runtime.json.log"; logs traefik-ua > "$OUT/traefik.runtime.log"
