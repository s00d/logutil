i=tomcat:11-jre21-temurin; pull $i
run tomcat $i sh -c 'mkdir -p webapps/ROOT/WEB-INF && cp /gen/apps/tomcat/index.jsp webapps/ROOT/ && cp /gen/apps/tomcat/web.xml webapps/ROOT/WEB-INF/ &&
  perl -v >/dev/null 2>&1; sed -i "s#</Host>#<Valve className=\"org.apache.catalina.valves.AccessLogValve\" directory=\"logs\" prefix=\"timed\" suffix=\".log\" pattern=\"%h %l %u %t \&quot;%r\&quot; %s %b %D %F %I\" /></Host>#" conf/server.xml && exec catalina.sh run'
replay tomcat:8080
ver tomcat in_ tomcat catalina.sh version; finish tomcat; logs tomcat > "$OUT/tomcat.catalina.log"
docker cp -q "$L-tomcat:/usr/local/tomcat/logs/." "$OUT/tomcat-logs"
cat "$OUT"/tomcat-logs/localhost_access_log.*.txt > "$OUT/tomcat.log"; cat "$OUT"/tomcat-logs/timed*.log > "$OUT/tomcat.timed.log"; cat "$OUT"/tomcat-logs/localhost.*.log > "$OUT/tomcat.localhost.log"; rm -r "$OUT/tomcat-logs"
