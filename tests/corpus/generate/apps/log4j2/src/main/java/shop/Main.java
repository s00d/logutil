package shop;

import org.apache.logging.log4j.*;

public class Main {
    static final Logger log = LogManager.getLogger(Main.class);
    static void pay(int n) { throw new IllegalStateException("payment " + n + " declined", new java.io.IOException("connection reset")); }
    public static void main(String[] a) {
        for (int n = 1; n <= 50; n++) {
            if (n % 10 == 0) { try { pay(n); } catch (RuntimeException e) { log.error("charge failed", e); } }
            else if (n % 10 == 5) log.warn("stock is low: {} left", n);
            else if (n % 10 == 7) log.debug("cache miss key=order:{}", n);
            else if (n == 33) log.info("first line\nsecond line");
            else log.info("order {} created for café №{}", n, n);
        }
    }
}
