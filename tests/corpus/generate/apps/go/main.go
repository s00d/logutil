package main

import (
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"log/slog"
	"net/http"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/gin-gonic/gin"
	"github.com/go-chi/chi/v5/middleware"
	"github.com/labstack/echo/v4"
	emw "github.com/labstack/echo/v4/middleware"
	"github.com/rs/zerolog"
	"github.com/sirupsen/logrus"
	"go.uber.org/zap"
	"go.uber.org/zap/zapcore"
	"k8s.io/klog/v2"
)

func file(name string) *os.File {
	f, err := os.Create("/logs/" + name + ".log")
	if err != nil {
		panic(err)
	}
	return f
}

type event struct {
	level, msg string
	order      int
	err        error
}

func events(log func(event)) {
	for n := 1; n <= 50; n++ {
		switch {
		case n%10 == 0:
			log(event{"error", "charge failed", n, fmt.Errorf("charge: %w", errors.New("payment declined"))})
		case n%10 == 5:
			log(event{"warn", fmt.Sprintf("stock is low: %d left", n), n, nil})
		case n%10 == 7:
			log(event{"debug", fmt.Sprintf("cache miss key=order:%d", n), n, nil})
		case n == 33:
			log(event{"info", "first line\nsecond line", n, nil})
		default:
			log(event{"info", fmt.Sprintf("order %d created", n), n, nil})
		}
	}
}
func customer(n int) string    { return fmt.Sprintf("café №%d", n) }
func took(n int) time.Duration { return time.Duration(n) * 3 * time.Millisecond }

func loggers() {
	std := log.New(file("go"), "", log.LstdFlags|log.Lshortfile)
	events(func(e event) { std.Printf("%s: %s err=%v", strings.ToUpper(e.level), e.msg, e.err) })

	levels := map[string]slog.Level{"debug": slog.LevelDebug, "info": slog.LevelInfo, "warn": slog.LevelWarn, "error": slog.LevelError}
	opt := &slog.HandlerOptions{Level: slog.LevelDebug}
	for _, h := range []slog.Handler{slog.NewTextHandler(file("slog.text"), opt), slog.NewJSONHandler(file("slog.json"), opt)} {
		l := slog.New(h)
		events(func(e event) {
			a := []any{"order", e.order, "customer", customer(e.order), "duration", took(e.order)}
			if e.err != nil {
				a = append(a, "err", e.err)
			}
			l.Log(nil, levels[e.level], e.msg, a...)
		})
	}

	zl := map[string]zapcore.Level{"debug": zap.DebugLevel, "info": zap.InfoLevel, "warn": zap.WarnLevel, "error": zap.ErrorLevel}
	prod, dev := zap.NewProductionConfig(), zap.NewDevelopmentConfig()
	prod.Level, prod.Sampling = zap.NewAtomicLevelAt(zap.DebugLevel), nil
	prod.OutputPaths, dev.OutputPaths = []string{"/logs/zap.json.log"}, []string{"/logs/zap.console.log"}
	for _, c := range []zap.Config{prod, dev} {
		l, err := c.Build()
		if err != nil {
			panic(err)
		}
		events(func(e event) {
			a := []zap.Field{zap.Int("order", e.order), zap.String("customer", customer(e.order)), zap.Duration("duration", took(e.order))}
			if e.err != nil {
				a = append(a, zap.Error(e.err))
			}
			l.Log(zl[e.level], e.msg, a...)
		})
		l.Sync()
	}

	for name, f := range map[string]logrus.Formatter{"logrus.text": &logrus.TextFormatter{}, "logrus.json": &logrus.JSONFormatter{}} {
		l := logrus.New()
		l.Out, l.Formatter, l.Level = file(name), f, logrus.DebugLevel
		events(func(e event) {
			en := l.WithFields(logrus.Fields{"order": e.order, "customer": customer(e.order), "duration": took(e.order)})
			if e.err != nil {
				en = en.WithError(e.err)
			}
			lv, _ := logrus.ParseLevel(e.level)
			en.Log(lv, e.msg)
		})
	}

	for name, w := range map[string]func(io.Writer) io.Writer{
		"zerolog.json": func(w io.Writer) io.Writer { return w },
		"zerolog.console": func(w io.Writer) io.Writer {
			return zerolog.ConsoleWriter{Out: w, NoColor: true, TimeFormat: time.RFC3339}
		},
	} {
		l := zerolog.New(w(file(name))).With().Timestamp().Logger()
		events(func(e event) {
			lv, _ := zerolog.ParseLevel(e.level)
			l.WithLevel(lv).Err(e.err).Int("order", e.order).Str("customer", customer(e.order)).Dur("duration", took(e.order)).Msg(e.msg)
		})
	}

	fs := flag.NewFlagSet("", flag.PanicOnError)
	klog.InitFlags(fs)
	fs.Parse([]string{"-logtostderr=false", "-alsologtostderr=false", "-stderrthreshold=FATAL", "-v=4", "-log_file=/logs/klog.log"})
	events(func(e event) {
		switch e.level {
		case "error":
			klog.ErrorS(e.err, "Charge failed", "order", e.order, "pod", klog.KRef("shop", "worker-0"))
		case "warn":
			klog.Warning(e.msg)
		case "debug":
			klog.V(4).InfoS("Cache miss", "order", e.order, "duration", took(e.order))
		default:
			klog.Info(e.msg)
		}
	})
	klog.Flush()
}

func answer(path string) int {
	if s, ok := strings.CutPrefix(path, "/status/"); ok {
		if n, err := strconv.Atoi(s); err == nil {
			return n
		}
	}
	if path == "/slow" {
		time.Sleep(1100 * time.Millisecond)
	}
	return 200
}

func main() {
	loggers()
	h := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(answer(r.URL.Path))
		io.WriteString(w, "ok")
	})
	gin.SetMode(gin.ReleaseMode)
	g := gin.New()
	g.Use(gin.LoggerWithWriter(file("gin")))
	g.NoRoute(func(c *gin.Context) { c.String(answer(c.Request.URL.Path), "ok") })
	go http.ListenAndServe(":80", g)
	e := echo.New()
	e.Use(emw.LoggerWithConfig(emw.LoggerConfig{Output: file("echo")}))
	e.Any("/*", echo.WrapHandler(h))
	go http.ListenAndServe(":81", e)
	middleware.DefaultLogger = middleware.RequestLogger(&middleware.DefaultLogFormatter{Logger: log.New(file("chi"), "", log.LstdFlags), NoColor: true})
	panic(http.ListenAndServe(":82", middleware.Logger(h)))
}
