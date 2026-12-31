package shop;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.slf4j.MDC;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;
import org.springframework.context.annotation.Bean;
import org.springframework.boot.ApplicationRunner;

@SpringBootApplication
public class Shop {
    static final Logger log = LoggerFactory.getLogger(Shop.class);
    static void pay(int n) { throw new IllegalStateException("payment " + n + " declined", new java.io.IOException("connection reset")); }
    static void events() {
        for (int n = 1; n <= 50; n++) {
            MDC.put("order", "" + n);
            if (n % 10 == 0) { try { pay(n); } catch (RuntimeException e) { log.error("charge failed", e); } }
            else if (n % 10 == 5) log.warn("stock is low: {} left", n);
            else if (n % 10 == 7) log.debug("cache miss key=order:{}", n);
            else if (n == 33) log.info("first line\nsecond line");
            else log.info("order {} created for café №{}", n, n);
        }
        MDC.clear();
    }
    @Bean ApplicationRunner run() { return a -> { events(); System.exit(0); }; }
    public static void main(String[] a) { SpringApplication.run(Shop.class, a); }
}
