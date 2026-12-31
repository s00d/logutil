# the server's own log, and CSV / TSV with a header exported by clickhouse-local from the captured nginx JSON log
i=clickhouse/clickhouse-server:25.8; pull $i
run clickhouse -e CLICKHOUSE_PASSWORD=corpus $i
wait_http clickhouse:8123/ping
in_ clickhouse clickhouse-client --password corpus --ignore-error -q "create table t (n UInt32) engine=MergeTree order by n; insert into t select number from numbers(100000); select sum(n) from t; select * from missing; select throwIf(number = 3, 'boom') from numbers(10)" >/dev/null 2>&1 || true
export_() { in_ clickhouse clickhouse-local --input-format JSONEachRow --output-format "$1" -q "select time_iso8601 as time, remote_addr, request_method, request_uri, status, body_bytes_sent, request_time, http_referer, http_user_agent from table" < "$OUT/nginx.json.log"; }
export_ CSVWithNames > "$OUT/clickhouse.export.csv.log"; export_ TSVWithNames > "$OUT/clickhouse.export.tsv.log"
ver clickhouse in_ clickhouse clickhouse-server --version; finish clickhouse
docker cp -q "$L-clickhouse:/var/log/clickhouse-server/clickhouse-server.log" "$OUT/clickhouse.log"
