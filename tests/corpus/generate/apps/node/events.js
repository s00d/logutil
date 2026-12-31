const fs = require('fs'), pino = require('pino'), winston = require('winston'), bunyan = require('bunyan'), log4js = require('log4js');
const pay = n => { throw new Error(`payment ${n} declined`); };
function events(log) { // log(level, message, fields, error)
  for (let n = 1; n <= 50; n++) {
    const fields = { order: n, user: 'alice', customer: `café №${n}`, amount: n * 12.5, duration_ms: n * 3 };
    if (n % 10 === 0) { try { pay(n); } catch (e) { log('error', 'charge failed', fields, e); } }
    else if (n % 10 === 5) log('warn', `stock is low: ${n} left`, fields);
    else if (n % 10 === 7) log('debug', `cache miss key=order:${n}`, fields);
    else if (n === 33) log('info', 'first line\nsecond line', fields);
    else log('info', `order ${n} created`, fields);
  }
}
const viaPino = l => events((lv, m, f, err) => l[lv](err ? { ...f, err } : f, m));
viaPino(pino({ level: 'debug' }, pino.destination({ dest: '/logs/pino.log', sync: true })));
viaPino(pino({ level: 'debug' }, require('pino-pretty')({ colorize: false, sync: true, destination: '/logs/pino-pretty.log' })));
const { combine, timestamp, json, errors, printf, simple } = winston.format;
const w = (name, format) => { const l = winston.createLogger({ level: 'debug', format, transports: [new winston.transports.File({ filename: `/logs/${name}.log` })] }); events((lv, m, f, err) => l.log(lv, m, err ? { ...f, stack: err.stack } : f)); };
w('winston.json', combine(timestamp(), json()));
w('winston.simple', simple());
w('winston.printf', combine(timestamp({ format: 'YYYY-MM-DD HH:mm:ss' }), printf(i => `${i.timestamp} [${i.level}]: ${i.message}${i.stack ? '\n' + i.stack : ''}`)));
const b = bunyan.createLogger({ name: 'shop', level: 'debug', streams: [{ level: 'debug', path: '/logs/bunyan.log' }] });
events((lv, m, f, err) => b[lv](err ? { ...f, err } : f, m));
log4js.configure({ appenders: { f: { type: 'file', filename: '/logs/log4js.log' } }, categories: { default: { appenders: ['f'], level: 'debug' } } });
const l4 = log4js.getLogger('shop'); events((lv, m, f, err) => err ? l4[lv](m, err) : l4[lv](m)); log4js.shutdown(() => {});
const { ConsoleLogger } = require('@nestjs/common'); // coloured, to stdout, as in every Nest container
const n = new ConsoleLogger('OrdersService', { logLevels: ['log', 'error', 'warn', 'debug'], colors: true });
events((lv, m, f, err) => err ? n.error(m, err.stack) : n[lv === 'info' ? 'log' : lv](m));
