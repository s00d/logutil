i=apache/kafka-native:latest; pull $i
run kafka $i; wait_log kafka 'Kafka Server started'
finish kafka; logs kafka > "$OUT/kafka.log"; sed -n 's/.*Kafka version: \([0-9.]*\).*/kafka	\1/p' "$OUT/kafka.log" | sort -u >> "$OUT/versions.tsv"
