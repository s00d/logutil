"""Deterministic traffic plan: every server gets exactly these requests, so tests know the right answers."""
import random
r = random.Random(20261230)
UA = {
 'chrome': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
 'safari': 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1',
 'google': 'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)',
 'bing': 'Mozilla/5.0 (compatible; bingbot/2.0; +http://www.bing.com/bingbot.htm)',
 'sqlmap': 'sqlmap/1.8.11#stable (https://sqlmap.org)',
 'quoted': 'Weird "quoted" agent \\ backslash',
}
rows = []
def add(n, ip, method, path, ua='chrome', ref='-'):
    rows.extend([(ip, method, path, UA[ua], ref)] * n)
add(120, '10.77.1.1', 'GET', '/')
add(60, '10.77.1.2', 'GET', '/api/users?page=1', 'safari', 'https://shop.example/catalog?x=1')
add(40, '10.77.1.2', 'GET', '/api/users?page=2', 'safari')
add(30, '10.77.1.3', 'POST', '/api/orders')
add(25, '10.77.1.4', 'GET', '/status/404')
add(12, '10.77.1.4', 'GET', '/status/500')
add(8, '10.77.1.5', 'GET', '/status/301')
add(20, '10.77.1.6', 'GET', '/robots.txt', 'google')
add(10, '10.77.1.7', 'GET', '/robots.txt', 'bing')
add(15, '10.77.1.8', 'POST', '/wp-admin/login')
add(5, '10.77.1.9', 'GET', "/search?q=1%27%20union%20select%20password%20from%20users--", 'sqlmap')
add(4, '10.77.1.9', 'GET', '/search?q=%3Cscript%3Ealert(1)%3C/script%3E', 'sqlmap')
add(3, '10.77.1.9', 'GET', '/files/..%2f..%2fetc/passwd', 'sqlmap')
add(4, '10.77.1.10', 'GET', '/slow?ms=1100')
add(6, '10.77.1.11', 'GET', '/товары/чай?q=зелёный')
add(6, '10.77.1.12', 'GET', '/quoted', 'quoted', 'https://ref.example/"q"')
add(5, '10.77.1.13', 'DELETE', '/api/users/7')
add(5, '10.77.1.13', 'HEAD', '/')
for i in range(120):
    add(1, f'10.77.2.{i + 1}', 'GET', f'/item/{i % 40}')
r.shuffle(rows)
print('\n'.join('\t'.join(x) for x in rows))
