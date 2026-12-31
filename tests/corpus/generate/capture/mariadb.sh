run mariadb -e MARIADB_ROOT_PASSWORD=corpus mariadb:10.6 --general-log-file=/logs/mariadb.general.log --slow-query-log-file=/logs/mariadb.slow.log --long-query-time=0 --log-error=/logs/mariadb.error.log --log-warnings=9
in_ mariadb mariadb-admin -h127.0.0.1 -uroot -pcorpus --wait=60 --connect-timeout=2 ping
# not at start: the image loads its time zone tables first, 170 000 lines. A separate connection: MariaDB keeps the setting per session
in_ mariadb mariadb -h127.0.0.1 -uroot -pcorpus -e 'set global general_log=1; set global slow_query_log=1'
in_ mariadb mariadb -f -h127.0.0.1 -uroot -pcorpus < "$here/conf/shop.sql" >/dev/null || true
in_ mariadb mariadb -h127.0.0.1 -umallory -pwrong </dev/null || true
ver mariadb in_ mariadb mariadbd --version; finish mariadb
