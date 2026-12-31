"""Raw captures -> tests/corpus: logs/*.log (whole lines only, never edited), manifest.tsv, README.md. Checks every file
against plan.tsv on the way and fails if one is wrong. Usage: collect.py <raw dir>"""
import json, os, re, subprocess, sys
from urllib.parse import unquote
from files import FILES
raw = sys.argv[1]; here = os.path.dirname(os.path.abspath(__file__)); dest = os.path.dirname(here)
plan = [l.rstrip('\n').split('\t') for l in open(f'{here}/plan.tsv', encoding='utf-8')]
versions = {}
for l in open(f'{raw}/versions.tsv', encoding='utf-8'):
    k, _, v = l.rstrip('\n').partition('\t'); versions[k] = v
problems = []
JSON_START = r'^\{'

def plain(b):
    """One spelling for every way a logger escapes a path: \\xNN, \\uNNNN, \\NNN, %NN, backslash-quoted."""
    b = re.sub(rb'\\x([0-9A-Fa-f]{2})', lambda m: bytes([int(m[1], 16)]), b)
    b = re.sub(rb'\\u00([0-9A-Fa-f]{2})|\\u([0-9A-Fa-f]{4})', lambda m: chr(int(m[1] or m[2], 16)).encode('utf-8', 'surrogatepass'), b)
    b = re.sub(rb'\\([0-3][0-7]{2})', lambda m: bytes([int(m[1], 8)]), b).replace(b'\\/', b'/')
    s = b.decode('utf-8', 'replace')
    for _ in range(3): s = unquote(s)
    return s
def path_in(line, path):
    p = plain(path.encode()); stem, _, query = p.partition('?')
    mojibake = stem.encode().decode('latin-1')
    i = max(line.find(stem), line.find(mojibake))
    # some formats keep the query elsewhere (CloudFront, IIS) or drop it (Serilog, GitLab): the path alone decides then
    return i >= 0 and (stem != '/' or re.search(r'(^|[\s"\'=\]])((https?://)?[\w.:-]+)?/([\s"\'?,\\\\]|$)', line) is not None)

def collect(f):
    data = open(f"{raw}/{f['raw']}.log", 'rb').read(); lines = data.split(b'\n')
    if lines[-1] == b'': lines.pop()
    if f['keep']: rx = re.compile(f['keep'].encode()); lines = [l for l in lines if rx.search(l)]
    if f['kind'] == 'access': lines = [l for l in lines if b'healthz' not in l]
    return lines

def odd(row): return 'dotdot' if '..' in row[2] else 'utf8' if not row[2].isascii() else None
def refused(line, row):
    """The server answered 400 and logged the line without the path: only for the rows a strict server refuses."""
    return odd(row) and re.search(r'(?<![\d.])400(?![\d.])', line)

def check_access(f, lines):
    """Finds the line of every plan row. Neighbours may be swapped (Traefik logs after answering), so the search
    looks a few lines around. Returns the rows found, how many of them were logged without their request, and the lines kept."""
    text = [plain(l) for l in lines]
    used, n, bare, start = {}, 0, set(), 0
    for row in plan[:f['rows']]:
        if f['unlogged'] and odd(row) == f['unlogged']: n += 1; continue
        span = [i for i in range(max(0, start - 8), min(len(lines), start + 60)) if i not in used]
        i = next((i for i in span if path_in(text[i], row[2])), None)
        if i is None:
            i = next((i for i in span if refused(text[i], row)), None); bare |= {odd(row)} if i is not None else set()
        if i is None: problems.append(f"{f['name']}: plan row {n + 1} {row[1:3]} not found near line {start + 1}"); break
        used[i] = row; n += 1; start = max(start, i + 1)
    if f['rows'] == len(plan): return n, bare, lines  # full files keep the broken requests at the end
    later = plan[f['rows']:f['rows'] + 10]; cut = max(used, default=-1) + 1
    return n, bare, [l for i, l in enumerate(lines[:cut]) if i in used or not any(path_in(text[i], r[2]) for r in later)]

manifest = []
os.makedirs(f'{dest}/logs', exist_ok=True)
for old in os.listdir(f'{dest}/logs'):
    if old.endswith('.log'): os.remove(f'{dest}/logs/{old}')
for f in FILES:
    try: lines = collect(f)
    except FileNotFoundError: problems.append(f"{f['name']}: not captured"); continue
    rows = bare = ''
    if f['kind'] == 'access':
        rows, bare, lines = check_access(f, lines); records = len(lines)
        records -= sum(bool(re.match(rb'#|"?time[\t,"]', l)) for l in lines[:6]) # W3C, CSV and TSV headers
    else:
        rx = re.compile(f['start'].encode()); starts = [i for i, l in enumerate(lines) if rx.search(l)]
        if len(lines) > f['limit']: # cut at a record boundary
            end = max([i for i in starts if i <= f['limit']] or [f['limit']]); lines = lines[:end]; starts = [i for i in starts if i < end]
        records = len(starts)
        if not records: problems.append(f"{f['name']}: no record matches {f['start']}")
        if f['expect'] and records != f['expect']: problems.append(f"{f['name']}: {records} records, expected {f['expect']}")
    if f['start'] == JSON_START:
        for l in lines:
            if l[:1] == b'{': json.loads(l)
    if not lines: problems.append(f"{f['name']}: empty"); continue
    with open(f"{dest}/logs/{f['name']}.log", 'wb') as o: o.write(b'\n'.join(lines) + b'\n')
    constructed = f['software'].startswith('https://')
    manifest.append([f['name'] + '.log', f['kind'], f['preset'], f['wrapper'], len(lines), records, rows, '+'.join(sorted(bare)) or '-', f.get('unlogged') or '-', int(bool(f['unit'])), f['unit'] or '-', f['ua'], f['status'], 'constructed' if constructed else 'captured'])
    f['done'] = 'constructed from ' + f['software'] if constructed else 'captured'
    key = f['software'].split(' ', 1)[-1] if f['software'].split(' ')[0] in ('npm', 'pip', 'go', 'crate') else f['software']
    f['version'] = '-' if constructed else f"{key} {versions.get(f['software'], '')}"
    if not constructed and f['software'] not in versions: problems.append(f"{f['name']}: version of {f['software']} unknown")
head = ['file', 'kind', 'preset', 'wrapper', 'lines', 'records', 'plan_rows', 'refused', 'unlogged', 'has_duration', 'unit', 'has_ua', 'has_status', 'origin']
with open(f'{dest}/manifest.tsv', 'w', encoding='utf-8') as o:
    for r in [head, *manifest]: o.write('\t'.join(map(str, r)) + '\n')
esc = lambda s: s.replace('|', '\\|').replace('\n', ' ')
table = '\n'.join(f"| `{f['name']}.log` | {esc(f['version'])[:90]} | {f['done']} | {'' if not f['fmt'] else '`' + esc(f['fmt'].replace('`', '')) + '`'} | {esc(f['notes'])}{' ' if f['notes'] else ''}{'**' + f['unit'] + '**' if f['unit'] else ''} |" for f in FILES if 'done' in f)
readme = open(f'{here}/README.in.md', encoding='utf-8').read().replace('{{TABLE}}', table)
open(f'{dest}/README.md', 'w', encoding='utf-8').write(readme)
os.makedirs(f'{dest}/logs/hostile', exist_ok=True)
subprocess.run([sys.executable, f'{here}/hostile.py', raw, f'{dest}/logs/hostile']).returncode and problems.append('hostile.py failed')
private = re.compile(rb's00d|/Users/|packeges|[Kk]uzmin')
ips = re.compile(rb'(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])')
seen = {}
for d, _, names in os.walk(f'{dest}/logs'):
    for n in names:
        b = open(f'{d}/{n}', 'rb').read()
        if private.search(b): problems.append(f'{n}: private data {private.search(b)[0]!r}')
        for ip in set(ips.findall(b)):
            if not re.match(rb'10\.77\.|127\.|0\.0\.0\.0|192\.0\.2\.|255\.', ip): seen.setdefault(ip.decode(), set()).add(n)
print('other addresses:', {k: sorted(v)[:3] for k, v in seen.items()})
print(len(manifest), 'files')
print('\n'.join(problems) or 'no problems'); sys.exit(bool(problems))
