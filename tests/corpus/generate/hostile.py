"""Hostile inputs. Where a real program produces the mess, its captured output is used (hostile.nginx*.log, coloured loggers,
Docker's split records); the rest is real captured lines damaged the way it happens in life. Usage: hostile.py <raw dir> <output dir>"""
import gzip, json, random, re, sys
raw, out = sys.argv[1:]
def lines(name, n=None): return open(f'{raw}/{name}.log', 'rb').read().split(b'\n')[:-1][:n]
def write(name, data): open(f'{out}/{name}.log', 'wb').write(data)
join = lambda ls: b'\n'.join(ls) + b'\n'
ngx, caddy, traefik = lines('nginx.combined', 60), lines('caddy.json', 60), lines('traefik.json', 60)

write('nginx-bad-requests', join(lines('hostile.nginx')))
write('nginx-raw-bytes', join(lines('hostile.nginx-raw')))
write('ansi-colours', b''.join(join(lines(f, 60)) for f in ('morgan.dev', 'nest', 'structlog.colour')))
partial = lines('docker.json-pino'); write('docker-partial', join(partial[-8:]))
write('empty', b'')
write('no-final-newline', b'\n'.join(ngx[:5]))
write('crlf', b'\r\n'.join(ngx[:50]) + b'\r\n')
write('bom', b'\xef\xbb\xbf' + join(caddy[:10]))
write('utf16le', join(ngx[:20]).decode().encode('utf-16'))
# copytruncate rotation leaves a hole that reads as NULs, then the log goes on; and one NUL inside a line
write('nul-bytes', b'\0' * 4096 + join(ngx[:5]) + ngx[5].replace(b'Mozilla', b'Moz\0illa') + b'\n' + join(ngx[6:10]))
write('latin1', join(ngx[:3]) + ngx[3].replace(b'Mozilla', 'Müller Bräu'.encode('latin-1')) + b'\n' + join(ngx[4:6]))
big = json.loads(caddy[0]); big['request']['headers']['Cookie'] = ['x' * (1 << 20)]
write('long-line-1mb', caddy[0] + b'\n' + json.dumps(big).encode() + b'\n' + caddy[1] + b'\n')
write('truncated-json', join(caddy[:3]) + caddy[3][:200] + b'\n' + join(caddy[4:7]) + caddy[7][:-40])
write('deep-json', caddy[0] + b'\n' + b'{"msg":' + b'[' * 100000 + b']' * 100000 + b'}\n' + caddy[1] + b'\n')
write('weird-json', join([caddy[0], b'{}', b'[]', b'null', b'42', b'"just a string"', b'{"level":"info","level":"error","msg":"duplicate key"}', b'{"status":"200","duration":"1.5ms","msg":"numbers as strings","time":"2026-12-31T05:00:00Z"}',
    b'{"status":99999999999999999999,"duration":1e999,"msg":"out of range"}', b'{"msg":null,"level":null,"time":null}', b'{"msg":"escaped \\u0000 \\ud83d\\ude00 \\ud800 lone surrogate"}', b'{"msg":"trailing garbage"} tail', b"{'msg': 'python repr, not json'}", caddy[1]]))
def zone(l, z): return l.replace(b'+0000]', z + b']')
write('timezones', join([zone(l, z) for l, z in zip(ngx, [b'+0000', b'+0300', b'-0800', b'+0545', b'-0330', b'+1400', b'-1200', b'+0000'])]))
write('blank-lines', b'\n\n' + b'\n\n'.join(ngx[:5]) + b'\n   \n\t\n' + join(ngx[5:7]))
write('unordered', join(ngx[20:30] + ngx[:10] + ngx[:5]))
pg = lines('postgres'); i = next(i for i, l in enumerate(pg) if b'select count(*)' in l)
write('mixed-formats', join(sum(([a, b, c] for a, b, c in zip(ngx[:10], caddy[:10], traefik[:10])), []) + pg[i:i + 4] + lines('valkey')[-3:] + lines('php-fpm.access', 5) + ngx[10:15]))
# RFC 3164 has no year: real captured lines moved over New Year's Eve
sys_ = lines('syslog.rfc3164', 6); stamp = re.compile(rb'^\w{3} [ \d]\d \d\d:\d\d:\d\d')
write('syslog-new-year', join([stamp.sub(s, l) for s, l in zip([b'Dec 31 23:59:58', b'Dec 31 23:59:59', b'Dec 31 23:59:59', b'Jan  1 00:00:00', b'Jan  1 00:00:01', b'Jan  1 00:00:02'], sys_)]))
write('gzip', gzip.compress(join(ngx[:50]), mtime=0))
write('binary-garbage', bytes(random.Random(1).randrange(256) for _ in range(8192)))
