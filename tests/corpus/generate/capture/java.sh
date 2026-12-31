# Spring Boot with its default console layout, logback's own default pattern and the structured formats Boot ships; then log4j2
run java alpine tail -f /dev/null
in_ java sh -s <<'S'
set -e
apk add -q --no-cache openjdk21-jdk maven
cp -r /gen/apps/java /gen/apps/log4j2 /srv; export LC_ALL=C.UTF-8
cd /srv/java && mvn -q -B package
boot() { out=$1; shift; java -jar target/shop.jar --logging.level.shop=debug "$@" > "/logs/$out.log" 2>&1; }
boot spring-boot
boot logback '--logging.pattern.console=%d{HH:mm:ss.SSS} [%thread] %-5level %logger{36} -- %msg%n' --spring.main.banner-mode=off
boot spring-boot.ecs --logging.structured.format.console=ecs --spring.main.banner-mode=off
boot spring-boot.logstash --logging.structured.format.console=logstash --spring.main.banner-mode=off
boot spring-boot.gelf --logging.structured.format.console=gelf --spring.main.banner-mode=off
cd /srv/log4j2 && mvn -q -B package dependency:copy-dependencies && java -cp 'target/log4j2-1.0.jar:target/dependency/*' shop.Main
S
ver java in_ java java -version; printf 'spring-boot	3.5.0\nlog4j2	2.24.3\n' >> "$OUT/versions.tsv"
