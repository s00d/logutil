i=mysql:8.4; pull $i
run mysql -e MYSQL_ROOT_PASSWORD=corpus $i --general-log-file=/var/lib/mysql/general.log --slow-query-log-file=/var/lib/mysql/slow.log --long-query-time=0 --log-error-verbosity=3
wait_log mysql 'ready for connections.*port: 3306 '
# not at start: the image loads its time zone tables first, 170 000 lines. A separate connection: MariaDB keeps the setting per session
in_ mysql mysql -h127.0.0.1 -uroot -pcorpus -e 'set global general_log=1; set global slow_query_log=1'
in_ mysql mysql -f -h127.0.0.1 -uroot -pcorpus < "$here/conf/shop.sql" >/dev/null || true
in_ mysql mysql -h127.0.0.1 -umallory -pwrong </dev/null || true
ver mysql in_ mysql mysqld --version; finish mysql
logs mysql > "$OUT/mysql.error.log"; docker cp -q "$L-mysql:/var/lib/mysql/general.log" "$OUT/mysql.general.log"; docker cp -q "$L-mysql:/var/lib/mysql/slow.log" "$OUT/mysql.slow.log"
