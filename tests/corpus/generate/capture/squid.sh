run squid alpine sh -c 'apk add -q --no-cache squid && exec squid -N -f /gen/conf/squid.conf'
replay squid:80
ver squid in_ squid squid -v; finish squid
