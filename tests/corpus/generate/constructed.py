"""Formats no container can produce. Every line is BUILT here from the vendor's documentation (URLs below), with the
requests of plan.tsv. These are not captured logs. Usage: constructed.py <plan.tsv> <output dir>"""
import hashlib, json, sys
from datetime import datetime, timedelta, timezone
from urllib.parse import quote
plan = [l.rstrip('\n').split('\t') for l in open(sys.argv[1], encoding='utf-8')]
out = sys.argv[2]
t0 = datetime(2026, 12, 30, 12, 0, 0, 123456, timezone.utc)
def rows():
    for i, (ip, method, path, ua, ref) in enumerate(plan):
        stem, _, query = path.partition('?')
        status = int(stem[8:]) if stem.startswith('/status/') else 200
        ms = 1100 if stem == '/slow' else 2 + i * 7 % 90
        yield dict(i=i, t=t0 + timedelta(milliseconds=731 * i), ip=ip, port=40000 + i, method=method, path=quote(path, safe="/?=&%.()'*,;:!~-_"), stem=quote(stem, safe="/%.-_()"),
                   query=quote(query, safe="=&%()'/-_."), ua=ua, ref=ref, status=status, ms=ms, size=0 if method == 'HEAD' else len(stem.encode()) * 10, id=hashlib.sha256(str(i).encode()).hexdigest())
def write(name, lines, header=()):
    with open(f'{out}/{name}.log', 'w', encoding='utf-8', newline='\n') as f: f.write('\n'.join([*header, *lines]) + '\n')
iso = lambda t: t.strftime('%Y-%m-%dT%H:%M:%S.%fZ')
q = lambda s: s.replace('"', '%22')  # both load balancers log the header "as is"; quotes are escaped by hand so that fields stay parseable
R = list(rows())

# https://learn.microsoft.com/en-us/windows/win32/http/w3c-logging , field set = IIS 10 defaults; spaces become '+'
dash = lambda s: s.replace(' ', '+') or '-'
write('iis-w3c', (f"{r['t']:%Y-%m-%d %H:%M:%S} 10.77.200.10 {r['method']} {r['stem']} {dash(r['query'])} 80 - {r['ip']} {dash(r['ua'])} {dash(r['ref'])} {r['status']} 0 0 {r['ms']}" for r in R),
      ['#Software: Microsoft Internet Information Services 10.0', '#Version: 1.0', f'#Date: {t0:%Y-%m-%d %H:%M:%S}',
       '#Fields: date time s-ip cs-method cs-uri-stem cs-uri-query s-port cs-username c-ip cs(User-Agent) cs(Referer) sc-status sc-substatus sc-win32-status time-taken'])
# https://learn.microsoft.com/en-us/previous-versions/iis/6.0-sdk/ms525807(v=vs.90) , the fixed "IIS log file format"
write('iis-native', (f"{r['ip']}, -, {r['t'].month}/{r['t'].day}/{r['t'].year}, {r['t'].hour}:{r['t']:%M:%S}, W3SVC2, SALES1, 10.77.200.10, {r['ms']}, 163, {r['size']}, {r['status']}, 0, {r['method']}, {r['stem']}, {r['query'] or '-'}, " for r in R[:200]))
# https://docs.aws.amazon.com/elasticloadbalancing/latest/application/load-balancer-access-logs.html
write('aws-alb', (f"https {iso(r['t'])} app/my-loadbalancer/50dc6c495c0c9188 {r['ip']}:{r['port']} 10.77.200.5:80 0.000 {r['ms'] / 1000:.3f} 0.000 {r['status']} {r['status']} {200 + len(r['ua'])} {r['size'] + 180} "
    f"\"{r['method']} https://shop.example:443{r['path']} HTTP/1.1\" \"{q(r['ua'])}\" ECDHE-RSA-AES128-GCM-SHA256 TLSv1.2 arn:aws:elasticloadbalancing:us-east-2:123456789012:targetgroup/my-targets/73e2d6bc24d8a067 "
    f"\"Root=1-{int(r['t'].timestamp()):x}-{r['id'][:24]}\" \"shop.example\" \"arn:aws:acm:us-east-2:123456789012:certificate/12345678-1234-1234-1234-123456789012\" 0 {iso(r['t'] - timedelta(milliseconds=r['ms']))} "
    f"\"forward\" \"-\" \"-\" \"10.77.200.5:80\" \"{r['status']}\" \"-\" \"-\" TID_{r['id'][:16]} \"-\" \"-\" \"-\"" for r in R[:200]))
# https://docs.aws.amazon.com/elasticloadbalancing/latest/classic/access-log-collection.html
write('aws-elb-classic', (f"{iso(r['t'])} my-loadbalancer {r['ip']}:{r['port']} 10.77.200.5:80 0.000073 {r['ms'] / 1000:.6f} 0.000057 {r['status']} {r['status']} 0 {r['size']} \"{r['method']} http://shop.example:80{r['path']} HTTP/1.1\" \"{q(r['ua'])}\" - -" for r in R[:200]))
# https://docs.aws.amazon.com/AmazonCloudFront/latest/DeveloperGuide/standard-logs-reference.html
cf = 'date time x-edge-location sc-bytes c-ip cs-method cs(Host) cs-uri-stem sc-status cs(Referer) cs(User-Agent) cs-uri-query cs(Cookie) x-edge-result-type x-edge-request-id x-host-header cs-protocol cs-bytes time-taken x-forwarded-for ssl-protocol ssl-cipher x-edge-response-result-type cs-protocol-version fle-status fle-encrypted-fields c-port time-to-first-byte x-edge-detailed-result-type sc-content-type sc-content-len sc-range-start sc-range-end'
def cloudfront(r):
    kind = 'Error' if r['status'] >= 400 else 'Hit' if r['method'] == 'GET' and r['i'] % 3 else 'Miss'
    enc = lambda s: quote(s, safe="/:;,()+=?.*'!~-_#@&%<>") or '-'
    return '\t'.join(map(str, [f"{r['t']:%Y-%m-%d}", f"{r['t']:%H:%M:%S}", 'FRA56-P1', r['size'] + 392, r['ip'], r['method'], 'd111111abcdef8.cloudfront.net', r['stem'], r['status'], enc(r['ref']), enc(r['ua']), r['query'] or '-', '-', kind,
        r['id'][:54] + '==', 'shop.example', 'https', 230, f"{r['ms'] / 1000:.3f}", '-', 'TLSv1.3', 'TLS_AES_128_GCM_SHA256', kind, 'HTTP/2.0', '-', '-', r['port'], f"{r['ms'] / 1000:.3f}", kind, 'text/html', r['size'], '-', '-']))
write('aws-cloudfront', map(cloudfront, R[:200]), ['#Version: 1.0', '#Fields: ' + cf])
# https://docs.aws.amazon.com/AmazonS3/latest/userguide/LogFormat.html
owner = '79a59df900b949e55d96a1e698fbacedfd6e09d98eacf8f8d5218e7cd47ef2be'
def s3(r):
    err = {404: 'NoSuchKey', 500: 'InternalError'}.get(r['status'], '-'); key = r['stem'].lstrip('/') or '-'
    return (f"{owner} amzn-s3-demo-bucket1 [{r['t']:%d/%b/%Y:%H:%M:%S} +0000] {r['ip']} - {r['id'][:16].upper()} WEBSITE.{r['method']}.OBJECT {key} \"{r['method']} {r['path']} HTTP/1.1\" {r['status']} {err} {r['size'] or '-'} {r['size'] or '-'} {r['ms']} {r['ms'] - 1} "
            f"\"{r['ref']}\" \"{r['ua']}\" - {r['id'][:42]}= - - - shop.example.s3.us-west-1.amazonaws.com - - - -")
write('aws-s3', map(s3, R[:200]))
# https://docs.aws.amazon.com/vpc/latest/userguide/flow-log-records.html , default version 2 format; NODATA/SKIPDATA every 25 records
def vpc(r):
    s = int(r['t'].timestamp())
    if r['i'] % 25 == 24: return f"2 123456789010 eni-1235b8ca123456789 - - - - - - - {s} {s + 60} - {'NODATA' if r['i'] % 50 == 24 else 'SKIPDATA'}"
    return f"2 123456789010 eni-1235b8ca123456789 {r['ip']} 10.77.200.5 {r['port']} {[443, 22, 3389][0 if r['i'] % 5 else 1 + r['i'] % 2]} 6 {5 + r['i'] % 20} {r['size'] + 400} {s} {s + 60} {'ACCEPT' if r['i'] % 5 else 'REJECT'} OK"
write('aws-vpc-flow', map(vpc, R[:200]))
# https://developers.cloudflare.com/logs/logpush/logpush-job/datasets/zone/http_requests/
js = lambda o: json.dumps(o, ensure_ascii=False, separators=(',', ':'))
write('cloudflare-logpush', (js({'CacheCacheStatus': 'dynamic', 'ClientASN': 64500, 'ClientCountry': 'de', 'ClientDeviceType': 'desktop', 'ClientIP': r['ip'], 'ClientRequestBytes': 900, 'ClientRequestHost': 'shop.example', 'ClientRequestMethod': r['method'],
    'ClientRequestPath': r['stem'], 'ClientRequestProtocol': 'HTTP/2', 'ClientRequestReferer': '' if r['ref'] == '-' else r['ref'], 'ClientRequestURI': r['path'], 'ClientRequestUserAgent': r['ua'], 'ClientSSLProtocol': 'TLSv1.3', 'ClientSrcPort': r['port'],
    'EdgeColoCode': 'FRA', 'EdgeEndTimestamp': (r['t'] + timedelta(milliseconds=r['ms'])).strftime('%Y-%m-%dT%H:%M:%SZ'), 'EdgeResponseBytes': r['size'] + 500, 'EdgeResponseStatus': r['status'], 'EdgeStartTimestamp': r['t'].strftime('%Y-%m-%dT%H:%M:%SZ'),
    'EdgeTimeToFirstByteMs': r['ms'], 'OriginIP': '10.77.200.5', 'OriginResponseStatus': r['status'], 'OriginResponseDurationMs': r['ms'] - 1, 'RayID': r['id'][:16]}) for r in R[:200]))
# https://docs.cloud.google.com/load-balancing/docs/https/https-logging-monitoring + https://docs.cloud.google.com/logging/docs/reference/v2/rest/v2/LogEntry (HttpRequest)
write('gcp-http-lb', (js({'httpRequest': {k: v for k, v in {'latency': f"{r['ms'] / 1000:.6f}s", 'referer': None if r['ref'] == '-' else r['ref'], 'remoteIp': r['ip'], 'requestMethod': r['method'], 'requestSize': '230', 'requestUrl': 'https://shop.example' + r['path'],
    'responseSize': str(r['size'] + 200), 'serverIp': '10.77.200.5', 'status': r['status'], 'userAgent': r['ua']}.items() if v is not None}, 'insertId': r['id'][:13], 'jsonPayload': {'@type': 'type.googleapis.com/google.cloud.loadbalancing.type.LoadBalancerLogEntry',
    'statusDetails': 'response_sent_by_backend'}, 'logName': 'projects/my-project/logs/requests', 'receiveTimestamp': iso(r['t'] + timedelta(seconds=1)), 'resource': {'labels': {'backend_service_name': 'shop', 'forwarding_rule_name': 'shop-https', 'project_id': 'my-project',
    'target_proxy_name': 'shop-proxy', 'url_map_name': 'shop', 'zone': 'global'}, 'type': 'http_load_balancer'}, 'severity': 'WARNING' if r['status'] >= 400 else 'INFO', 'timestamp': iso(r['t'])}) for r in R[:200]))
# https://docs.gitlab.com/administration/logs/ (production_json.log)
write('gitlab-production-json', (js({'method': r['method'], 'path': r['stem'], 'format': 'html', 'controller': 'ShopController', 'action': 'show', 'status': r['status'], 'time': r['t'].strftime('%Y-%m-%dT%H:%M:%S.') + f"{r['t'].microsecond // 1000:03d}Z",
    'params': [{'key': k, 'value': v} for k, _, v in (p.partition('=') for p in r['query'].split('&') if p)], 'remote_ip': r['ip'], 'user_id': 1, 'username': 'alice', 'ua': r['ua'], 'correlation_id': r['id'][:26].upper(), 'pid': 12, 'worker_id': 'puma_0',
    'queue_duration_s': 0.001, 'cpu_s': 0.01, 'db_duration_s': 0.0005, 'view_duration_s': 0.0008, 'duration_s': r['ms'] / 1000}) for r in R[:200]))
# https://devcenter.heroku.com/articles/http-routing + https://devcenter.heroku.com/articles/error-codes (H12)
def heroku(r):
    e = 'at=error code=H12 desc="Request timeout"' if r['stem'] == '/slow' else 'at=info'
    return (f"{iso(r['t'])[:-1]}+00:00 heroku[router]: {e} method={r['method']} path=\"{r['path']}\" host=shop.example request_id={r['id'][:8]}-{r['id'][8:12]}-4{r['id'][13:16]}-8{r['id'][17:20]}-{r['id'][20:32]} fwd=\"{r['ip']}\" dyno=web.1 connect=0ms "
            f"service={30001 if e != 'at=info' else r['ms']}ms status={503 if e != 'at=info' else r['status']} bytes={0 if e != 'at=info' else r['size']} protocol=http1.1 tls=true tls_version=tls1.3")
write('heroku-router', map(heroku, R[:200]))
# https://kubernetes.io/docs/concepts/cluster-administration/logging/ + https://github.com/kubernetes/design-proposals-archive/blob/main/node/kubelet-cri-logging.md
# nginx "combined" inside the CRI envelope; every 10th line is split in two pieces: P (partial) then F (full)
def cri(r):
    line = f"{r['ip']} - - [{r['t']:%d/%b/%Y:%H:%M:%S} +0000] \"{r['method']} {r['path']} HTTP/1.1\" {r['status']} {r['size']} \"{r['ref']}\" \"{q(r['ua'])}\""
    head = f"{r['t']:%Y-%m-%dT%H:%M:%S.%f}789Z stdout"
    return f"{head} F {line}" if r['i'] % 10 else f"{head} P {line[:60]}\n{head} F {line[60:]}"
write('cri', map(cri, R[:100]))
