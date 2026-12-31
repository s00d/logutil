pull haproxy:alpine
run haproxy --user root -v "$here/conf/haproxy.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro" haproxy:alpine
replay haproxy:80 haproxy:81 haproxy:82 haproxy:83 haproxy:84
ver haproxy in_ haproxy haproxy -v; finish haproxy; logs haproxy > "$OUT/haproxy.log"
