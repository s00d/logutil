run varnish alpine sh -c 'apk add -q --no-cache varnish && varnishd -a :80 -f /gen/conf/varnish.vcl -s default,64m && varnishncsa -a -D -w /logs/varnish.log &&
  exec varnishncsa -a -w /logs/varnish.timed.log -F "%h %l %u %t \"%r\" %s %b \"%{Referer}i\" \"%{User-agent}i\" %D %{Varnish:time_firstbyte}x %{Varnish:handling}x"'
replay varnish:80
ver varnish in_ varnish varnishd -V; finish varnish
