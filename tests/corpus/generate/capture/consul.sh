i=hashicorp/consul:1.21; pull $i
run consul $i agent -dev -client=0.0.0.0 -log-level=debug
wait_http consul:8500/v1/status/leader
in_ consul sh -c 'consul kv put shop/x 1; consul kv get shop/x; consul kv get nope; consul members; true' >/dev/null 2>&1
ver consul in_ consul consul version; finish consul; logs consul > "$OUT/consul.log"
