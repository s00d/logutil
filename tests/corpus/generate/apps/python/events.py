import logging, sys
def pay(n): raise RuntimeError(f'payment {n} declined')
def events(log): # log(level, message, fields, exc_info)
    for n in range(1, 51):
        f = dict(order=n, user='alice', customer=f'café №{n}', amount=n * 12.5, duration_ms=n * 3)
        if n % 10 == 0:
            try: pay(n)
            except RuntimeError: log('error', 'charge failed', f, True)
        elif n % 10 == 5: log('warning', f'stock is low: {n} left', f, False)
        elif n % 10 == 7: log('debug', f'cache miss key=order:{n}', f, False)
        elif n == 33: log('info', 'first line\nsecond line', f, False)
        else: log('info', f'order {n} created', f, False)
def std(name, fmt=None, formatter=None):
    l = logging.getLogger(name); l.setLevel(logging.DEBUG); l.propagate = False
    h = logging.FileHandler(f'/logs/{name}.log'); h.setFormatter(formatter or logging.Formatter(fmt)); l.addHandler(h)
    events(lambda lv, m, f, exc: getattr(l, lv)(m, extra=f if formatter else None, exc_info=exc))
std('python.logging', '%(asctime)s - %(name)s - %(levelname)s - %(message)s')
std('python.basic', logging.BASIC_FORMAT)
from pythonjsonlogger.json import JsonFormatter
std('python.json', formatter=JsonFormatter('%(asctime)s %(levelname)s %(name)s %(message)s'))
from loguru import logger
logger.remove(); logger.add('/logs/loguru.log', level='DEBUG'); events(lambda lv, m, f, exc: logger.opt(exception=exc).bind(**f).log(lv.upper(), m))
import structlog
def sl(name, *tail):
    l = structlog.wrap_logger(structlog.PrintLogger(open(f'/logs/{name}.log', 'w')), wrapper_class=structlog.BoundLogger,
        processors=[structlog.processors.add_log_level, structlog.processors.TimeStamper(fmt='iso'), *tail])
    events(lambda lv, m, f, exc: getattr(l, lv)(m, exc_info=exc, **f) if exc else getattr(l, lv)(m, **f))
sl('structlog.json', structlog.processors.format_exc_info, structlog.processors.JSONRenderer(ensure_ascii=False))
sl('structlog.console', structlog.dev.ConsoleRenderer(colors=False, exception_formatter=structlog.dev.plain_traceback))
sl('structlog.logfmt', structlog.processors.format_exc_info, structlog.processors.LogfmtRenderer(key_order=['timestamp', 'level', 'event']))
sl('structlog.colour', structlog.dev.ConsoleRenderer(colors=True, exception_formatter=structlog.dev.plain_traceback))
