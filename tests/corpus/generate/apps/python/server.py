# The same tiny app for WSGI (gunicorn, werkzeug, django) and ASGI (uvicorn).
import asyncio, re, sys, time
def answer(path): m = re.fullmatch(r'/status/(\d+)', path); return int(m[1]) if m else 200
def wsgi(env, start):
    p = env['PATH_INFO']
    if p == '/slow': time.sleep(1.1)
    s = answer(p); start(f'{s} X', [('Content-Type', 'text/plain'), ('Content-Length', str(len(p)))]); return [b'x' * len(p)]
async def asgi(scope, receive, send):
    if scope['type'] != 'http': return
    if scope['path'] == '/slow': await asyncio.sleep(1.1)
    await send({'type': 'http.response.start', 'status': answer(scope['path']), 'headers': [(b'content-type', b'text/plain')]})
    await send({'type': 'http.response.body', 'body': b'ok'})
def flask_app():
    from flask import Flask, request
    app = Flask('shop')
    @app.route('/', defaults={'p': ''}, methods=['GET', 'POST', 'DELETE'])
    @app.route('/<path:p>', methods=['GET', 'POST', 'DELETE'])
    def all(p):
        if p == 'slow': time.sleep(1.1)
        return 'ok', answer('/' + p)
    return app
if __name__ == '__main__' and sys.argv[1] == 'django':
    from django.conf import settings
    from django.core.management import execute_from_command_line
    from django.http import HttpResponse
    from django.urls import re_path
    def view(request, **_):
        if request.path == '/slow': time.sleep(1.1)
        if request.path == '/item/7': raise ValueError('item 7 is cursed')
        return HttpResponse('ok', status=answer(request.path))
    urlpatterns = [re_path('^.*$', view)]
    settings.configure(DEBUG=False, ALLOWED_HOSTS=['*'], ROOT_URLCONF=__name__, SECRET_KEY='corpus', MIDDLEWARE=[], INSTALLED_APPS=[])
    execute_from_command_line(['x', 'runserver', '--noreload', '0.0.0.0:83'])
if __name__ == '__main__' and sys.argv[1] == 'aiohttp':
    import logging; from aiohttp import web
    async def h(r):
        if r.path == '/slow': await asyncio.sleep(1.1)
        return web.Response(text='ok', status=answer(r.path))
    logging.basicConfig(level=logging.INFO, filename='/logs/aiohttp.log', format='%(message)s')
    a = web.Application(); a.router.add_route('*', '/{p:.*}', h); web.run_app(a, port=84)
