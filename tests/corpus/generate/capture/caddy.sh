run caddy -v "$here/conf/Caddyfile:/etc/caddy/Caddyfile:ro" caddy:2.11.9-alpine
replay caddy:80 caddy:81
in_ client sh -c 'for i in 1 2 3; do curl -s -o /dev/null http://caddy/down; done'
ver caddy in_ caddy caddy version; finish caddy; logs caddy > "$OUT/caddy.runtime.log"
