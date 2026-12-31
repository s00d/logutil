i=jetty:12-jre21; pull $i
run jetty $i sh -c 'java -jar "$JETTY_HOME/start.jar" --add-modules=http,ee10-deploy,ee10-jsp,requestlog >/dev/null; mkdir -p webapps/ROOT/WEB-INF logs && cp /gen/apps/tomcat/index.jsp webapps/ROOT/ && cp /gen/apps/tomcat/web.xml webapps/ROOT/WEB-INF/ && exec java -jar "$JETTY_HOME/start.jar"'
replay jetty:8080
ver jetty in_ jetty sh -c 'echo jetty $JETTY_VERSION'; finish jetty; logs jetty > "$OUT/jetty.stderr.log"
docker cp -q "$L-jetty:/var/lib/jetty/logs/." "$OUT/jetty-logs"; cat "$OUT"/jetty-logs/*.request.log > "$OUT/jetty.log"; rm -r "$OUT/jetty-logs"
