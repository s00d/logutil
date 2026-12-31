// One plain http server with every access logger attached, and fastify (which logs through pino) on :81.
const fs = require('fs'), http = require('http'), morgan = require('morgan'), pino = require('pino');
const answer = (url, end) => {
  const path = url.split('?')[0], status = Number((/^\/status\/(\d+)$/.exec(path) || [])[1] || 200);
  setTimeout(() => end(status, 'x'.repeat(path.length)), path === '/slow' ? 1100 : 0);
};
const file = n => ({ stream: fs.createWriteStream(`/logs/${n}.log`) });
const loggers = ['combined', 'common', 'short', 'tiny', 'dev'].map(f => morgan(f, { ...file(`morgan.${f}`), skip: q => q.url === '/healthz' }));
const pinoHttp = require('pino-http')({ autoLogging: { ignore: q => q.url === '/healthz' } }, pino.destination('/logs/pino-http.log'));
http.createServer((req, res) => {
  pinoHttp(req, res); loggers.forEach(l => l(req, res, () => {}));
  answer(req.url, (s, body) => { res.statusCode = s; res.setHeader('Content-Length', body.length); res.end(body); });
}).listen(80);
const f = require('fastify')({ logger: { file: '/logs/fastify.log' } });
f.route({ method: ['GET', 'HEAD', 'POST', 'DELETE'], url: '*', exposeHeadRoute: false, handler: (q, r) => answer(q.url, (s, b) => r.code(s).send(b)) });
f.addContentTypeParser('*', (q, p, done) => { p.resume(); done(null); });
f.listen({ port: 81, host: '0.0.0.0' });
