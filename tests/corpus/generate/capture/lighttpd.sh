run lighttpd alpine sh -c 'apk add -q --no-cache lighttpd && exec lighttpd -D -f /gen/conf/lighttpd.conf'
replay lighttpd:80
in_ client curl -s -o /dev/null http://lighttpd/down
ver lighttpd in_ lighttpd lighttpd -v; finish lighttpd
