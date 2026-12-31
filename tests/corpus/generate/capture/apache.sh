pull httpd:alpine
run apache -v "$here/conf/httpd.conf:/usr/local/apache2/conf/httpd.conf:ro" httpd:alpine
replay apache:80
in_ client sh -c 'for i in 1 2 3; do curl -s -o /dev/null http://apache/down/$i; done'
ver apache in_ apache httpd -v; finish apache
