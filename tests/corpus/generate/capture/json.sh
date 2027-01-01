# The JSON side of programs whose text logs are captured by their own scripts
run postgres -e POSTGRES_PASSWORD=corpus postgres:18.7-alpine -c logging_collector=on -c log_destination=jsonlog -c log_directory=/tmp/pg -c log_filename=pg.log -c log_statement=all -c log_duration=on
in_ postgres sh -c 'until pg_isready -q -h 127.0.0.1; do :; done'
in_ postgres psql -q -h 127.0.0.1 -U postgres < "$here/conf/postgres.sql" >/dev/null 2>&1 || true
ver postgres in_ postgres postgres --version; finish postgres; docker cp -q "$L-postgres:/tmp/pg/pg.json" "$OUT/postgres.json.log"

i=mysql:8.4; pull $i
run mysql -e MYSQL_ROOT_PASSWORD=corpus $i --log-error-verbosity=3
wait_log mysql 'ready for connections.*port: 3306 '
in_ mysql mysql -h127.0.0.1 -uroot -pcorpus -e "install component 'file://component_log_sink_json'; set persist log_error_services='log_filter_internal; log_sink_json'"
ver mysql in_ mysql mysqld --version; docker restart "$L-mysql" >/dev/null
wait_log mysql '^\{.*ready for connections.*port: 3306 '
in_ mysql mysql -h127.0.0.1 -umallory -pwrong </dev/null || true
finish mysql; logs mysql > "$OUT/mysql.json.log"; clean target

i=clickhouse/clickhouse-server:25.8; pull $i
run clickhouse -e CLICKHOUSE_PASSWORD=corpus -v "$here/conf/clickhouse-json.xml:/etc/clickhouse-server/config.d/json.xml:ro" $i
wait_http clickhouse:8123/ping
in_ clickhouse clickhouse-client --password corpus --ignore-error -q "select sum(number) from numbers(100000); select * from missing" >/dev/null 2>&1 || true
ver clickhouse in_ clickhouse clickhouse-server --version; finish clickhouse
docker cp -q "$L-clickhouse:/var/log/clickhouse-server/clickhouse-server.log" "$OUT/clickhouse.json.log"; clean target

i=rabbitmq:4-alpine; pull $i
run rabbitmq -v "$here/conf/rabbitmq-json.conf:/etc/rabbitmq/conf.d/20-json.conf:ro" $i
wait_log rabbitmq 'Server startup complete'
ver rabbitmq-server in_ rabbitmq rabbitmqctl version; finish rabbitmq; logs rabbitmq > "$OUT/rabbitmq.json.log"; clean target

i=hashicorp/vault:1.20; pull $i
run vault --cap-add IPC_LOCK -e VAULT_LOG_FORMAT=json $i server -dev -log-level=debug
wait_http vault:8200/v1/sys/health
ver vault in_ vault vault version; finish vault; logs vault | sed -E "s/^(Unseal Key|Root Token): .*/\1: (removed)/" > "$OUT/vault.json.log"; clean target

i=quay.io/keycloak/keycloak:26.4; pull $i
run keycloak $i start-dev
wait_log keycloak 'started in'
ver keycloak in_ keycloak /opt/keycloak/bin/kc.sh --version; finish keycloak; logs keycloak > "$OUT/keycloak.log"
run keycloak-json $i start-dev --log-console-output=json
wait_log keycloak-json 'started in'; finish keycloak-json; logs keycloak-json > "$OUT/keycloak.json.log"; clean target

run nest alpine sh -c 'apk add -q --no-cache nodejs npm && cp -r /gen/apps/node /app && cd /app && npm install --silent --no-audit --no-fund && node nest-json.js > /logs/nest.json.log 2>&1 && npm ls --depth 0 > /tmp/versions; exec tail -f /dev/null'
in_ nest sh -c 'until [ -f /tmp/versions ]; do :; done; cat /tmp/versions' | sed -n 's/.* \(@nestjs\/common\)@\(.*\)/npm \1	\2/p' >> "$OUT/versions.tsv"; clean target

run lograge alpine tail -f /dev/null
in_ lograge sh -s <<'S'
set -e
apk add -q --no-cache ruby ruby-dev build-base yaml-dev linux-headers tzdata git
gem install -q --no-document rails puma lograge
cd /srv && rails new shop --api --minimal --skip-git --skip-active-record -q
cd shop && cp /gen/apps/rails/shop_controller.rb app/controllers/
echo 'gem "lograge"' >> Gemfile && bundle install --quiet
cat > config/routes.rb <<'R'
Rails.application.routes.draw { get "/healthz", to: proc { [200, {}, ["ok"]] }; root to: "shop#all", via: :all; match "*path", to: "shop#all", via: :all }
R
sed -i 's/config.force_ssl = true/config.force_ssl = false/; s/config.assume_ssl = true//; /config.log_tags/d' config/environments/production.rb
sed -i '/^end/i config.lograge.enabled = true; config.lograge.formatter = Lograge::Formatters::Json.new' config/environments/production.rb
S
docker exec -e RAILS_ENV=production -e SECRET_KEY_BASE=corpus "$L-lograge" sh -c 'cd /srv/shop && exec bin/rails server -b 0.0.0.0 -p 80 > /logs/rails.json.log 2>&1' &
replay lograge:80
ver lograge in_ lograge gem list -e lograge; finish lograge; wait || true
