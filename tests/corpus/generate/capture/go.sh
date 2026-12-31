run go alpine sh -c 'apk add -q --no-cache go && mkdir /src && cd /src && cp /gen/apps/go/main.go . && go mod init corpus && go mod tidy && go build -o /corpus . && exec /corpus'
wait_http go:80/healthz
replay go:80 go:81 go:82
ver go in_ go go version; in_ go sh -c "cd /src && go list -m -f '{{if not .Indirect}}{{.Path}} {{.Version}}{{end}}' all" | sed -n 's/^\([^ ]*\) \(v.*\)/go \1	\2/p' >> "$OUT/versions.tsv"
finish go
