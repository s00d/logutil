i=opensearchproject/opensearch:3; pull $i
run opensearch -e discovery.type=single-node -e DISABLE_SECURITY_PLUGIN=true -e DISABLE_INSTALL_DEMO_CONFIG=true -e 'OPENSEARCH_JAVA_OPTS=-Xms512m -Xmx512m' $i
docker exec -i -e u=http://opensearch:9200 "$L-client" sh -s < "$here/conf/search-requests"
ver opensearch in_ opensearch bin/opensearch --version
finish opensearch; logs opensearch > "$OUT/opensearch.log"
