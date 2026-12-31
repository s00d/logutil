i=kong:3.9; pull $i
run kong --user root -e KONG_DATABASE=off -e KONG_DECLARATIVE_CONFIG=/gen/conf/kong.yml -e KONG_PROXY_LISTEN=0.0.0.0:80 -e KONG_NGINX_USER=root \
  -e KONG_PROXY_ACCESS_LOG=/logs/kong.access.log -e KONG_PROXY_ERROR_LOG=/logs/kong.error.log -e KONG_ANONYMOUS_REPORTS=off $i
replay kong:80
ver kong in_ kong kong version; finish kong
