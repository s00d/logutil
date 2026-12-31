# Laravel (Monolog line + JSON), Symfony, PHP's built-in server and PHP's own error_log
run php -e COMPOSER_ALLOW_SUPERUSER=1 -e COMPOSER_NO_INTERACTION=1 alpine tail -f /dev/null
in_ php sh -s <<'S'
set -e
apk add -q --no-cache composer; php=$(ls /usr/bin/php8? | head -1); v=$(basename $php)
apk add -q --no-cache $v-tokenizer $v-xml $v-xmlwriter $v-dom $v-session $v-fileinfo $v-pdo_sqlite $v-ctype $v-curl $v-simplexml
cd /srv; composer create-project -q --prefer-dist laravel/laravel shop; cp /gen/apps/laravel/console.php shop/routes/console.php
cd shop; $php artisan --version
LOG_LEVEL=debug LOG_STDERR_FORMATTER='Monolog\Formatter\JsonFormatter' $php artisan corpus 2> /logs/monolog.json.log
cp storage/logs/laravel.log /logs/laravel.log
cd /srv; composer create-project -q symfony/skeleton web; cd web; composer config extra.symfony.allow-contrib true; composer require -q symfony/monolog-bundle
cp /gen/apps/symfony/ShopController.php src/Controller/
$php -S 127.0.0.1:8000 -t public >/dev/null 2>&1 & 
S
in_ php sh -s <<'S'
set -e
apk add -q --no-cache curl; php=$(ls /usr/bin/php8? | head -1)
curl -s -o /dev/null --retry 60 --retry-connrefused http://127.0.0.1:8000/order/1
for n in $(seq 2 20); do curl -s -o /dev/null http://127.0.0.1:8000/order/$n; done; curl -s -o /dev/null http://127.0.0.1:8000/missing
cp /srv/web/var/log/dev.log /logs/symfony.log
cat > /srv/errors.php <<'P'
<?php
function charge($n) { throw new RuntimeException("payment $n declined"); }
echo $missing; $a = []; echo $a['key']; error_log('plain message from error_log()'); trigger_error('old API', E_USER_DEPRECATED); 1 <=> strpos('a', 'b'); file_get_contents('/no/such/file');
charge(10);
P
for n in 1 2 3 4 5; do $php -d log_errors=1 -d display_errors=0 -d error_log=/logs/php.error_log.log /srv/errors.php || true; done
S
docker exec "$L-php" sh -c 'exec $(ls /usr/bin/php8? | head -1) -S 0.0.0.0:80 -t /gen/conf > /logs/php-cli-server.log 2>&1' & srv=$!
replay php:80
in_ php pkill -INT -f '0.0.0.0:80 -t'; wait $srv || true
ver php-cli in_ php sh -c '$(ls /usr/bin/php8? | head -1) -v'; ver laravel in_ php sh -c 'cd /srv/shop && $(ls /usr/bin/php8? | head -1) artisan --version'
in_ php sh -c 'cd /srv/web && composer show 2>/dev/null' | awk '/^(monolog\/monolog|symfony\/framework-bundle)/{print $1"\t"$2}' >> "$OUT/versions.tsv"
