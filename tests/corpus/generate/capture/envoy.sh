i=envoyproxy/envoy:distroless-v1.36-latest; pull $i
run envoy --user 0:0 $i -c /gen/conf/envoy.yaml
replay envoy:80
ver envoy in_ envoy envoy --version; finish envoy; logs envoy > "$OUT/envoy.runtime.log"
