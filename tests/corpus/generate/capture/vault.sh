i=hashicorp/vault:1.20; pull $i
run vault --cap-add IPC_LOCK -e VAULT_DEV_ROOT_TOKEN_ID=corpus -e VAULT_ADDR=http://127.0.0.1:8200 $i server -dev -log-level=debug
wait_http vault:8200/v1/sys/health
in_ vault sh >/dev/null 2>&1 <<'S'
export VAULT_TOKEN=corpus
vault audit enable file file_path=/tmp/audit.log
vault kv put secret/shop key=value; vault kv get secret/shop; vault kv get secret/none
true
S
ver vault in_ vault vault version; docker cp -q "$L-vault:/tmp/audit.log" "$OUT/vault.audit.log"; finish vault; logs vault | sed -E "s/^(Unseal Key|Root Token): .*/\1: (removed)/" > "$OUT/vault.log"
