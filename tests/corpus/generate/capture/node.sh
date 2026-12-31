run node alpine sh -c 'apk add -q --no-cache nodejs npm && cp -r /gen/apps/node /app && cd /app && npm install --silent --no-audit --no-fund && node events.js > /logs/nest.log 2>&1 && exec node server.js'
replay node:80 node:81
ver node in_ node node --version; in_ node sh -c 'cd /app && npm ls --depth 0' | sed -n 's/.* \(.*\)@\(.*\)/npm \1	\2/p' >> "$OUT/versions.tsv"
finish node
# the same real output as Docker's own drivers store it; the last line is longer than Docker's 16 KB record
cat "$OUT/pino-http.log" > "$OUT/docker-input"; python3 -c 'import json; print(json.dumps({"level":30,"msg":"big payload","data":"0123456789"*4000}))' >> "$OUT/docker-input"
run pino --log-driver json-file alpine cat /logs/docker-input
docker wait "$L-pino" >/dev/null; id=$(docker inspect -f '{{.Id}}' "$L-pino")
docker run --rm -v "/var/lib/docker/containers/$id:/c:ro" alpine cat "/c/$id-json.log" > "$OUT/docker.json-pino.log"
