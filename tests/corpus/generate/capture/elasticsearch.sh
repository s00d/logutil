i=docker.elastic.co/elasticsearch/elasticsearch:9.0.0; pull $i
run elasticsearch -e discovery.type=single-node -e xpack.security.enabled=false -e ingest.geoip.downloader.enabled=false -e xpack.ml.enabled=false -e 'ES_JAVA_OPTS=-Xms512m -Xmx512m' $i
docker exec -i -e u=http://elasticsearch:9200 "$L-client" sh -s < "$here/conf/search-requests"
printf 'elasticsearch	9.0.0\n' >> "$OUT/versions.tsv"
finish elasticsearch; logs elasticsearch > "$OUT/elasticsearch.log"
