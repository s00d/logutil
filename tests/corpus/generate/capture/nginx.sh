# nginx + php-fpm, and with them: docker json-file / -t / compose output, syslog wrappers, Postgres, Valkey, hostile requests
pull nginx:alpine
c() { docker compose -f "$here/compose.yml" "$@"; }
printf 'time,client,method,path,status,bytes,duration,user_agent\n' > "$OUT/nginx.csv.log"
printf 'ts\tclient\tmethod\tpath\tstatus\tbytes\tduration\tuser_agent\n' > "$OUT/nginx.tsv.log"
c up -d --wait --quiet-pull
replay nginx:80 nginx:82
docker exec "$L-client" sh -c 'for i in 1 2 3 4 5; do curl -s -o /dev/null "http://nginx/down?n=$i"; done; curl -s -o /dev/null http://nginx/trace; curl -s -o /dev/null http://nginx/trace'
docker exec -i "$L-client" sh -s < "$here/capture/hostile-requests"
c exec -T postgres psql -U postgres -v ON_ERROR_STOP=0 < "$here/conf/postgres.sql" || true # its last statement kills its own session
ver nginx c exec -T nginx nginx -v; ver php-fpm c exec -T fpm php -v; ver postgres c exec -T postgres postgres --version
ver valkey c exec -T redis valkey-server --version; ver rsyslog c exec -T syslog rsyslogd -v; ver docker docker --version; ver docker-compose docker compose version
id=$(c ps -q nginx)
docker run --rm -v "/var/lib/docker/containers/$id:/c:ro" alpine cat "/c/$id-json.log" > "$OUT/docker.json.log"
c logs -t --no-log-prefix nginx > "$OUT/docker.timestamps.log" 2>&1
c logs --no-color nginx postgres redis > "$OUT/docker.compose.log" 2>&1
c stop -t 10
c logs --no-log-prefix postgres > "$OUT/postgres.log" 2>&1; c logs --no-log-prefix redis > "$OUT/valkey.log" 2>&1
c down -v
