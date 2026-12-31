# Servers packaged by Alpine, one after another in one container: each is started, used, stopped. No image is pulled.
run daemons alpine tail -f /dev/null
in_ daemons sh -s < "$here/conf/daemons-inside"
in_ daemons apk list -I 2>/dev/null | sed -n -E 's/^(redis|memcached|nats-server|etcd|minio|prometheus|loki|grafana|mosquitto|coredns|supervisor|rabbitmq-server)-([0-9][^ ]*)-r[0-9]+ .*/\1	\2/p' >> "$OUT/versions.tsv"
