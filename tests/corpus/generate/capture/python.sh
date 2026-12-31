run python -e PYTHONUNBUFFERED=1 alpine sh -c 'apk add -q --no-cache python3 && python3 -m venv /v && . /v/bin/activate && pip install -q gunicorn uvicorn flask django aiohttp structlog loguru python-json-logger && cp /gen/apps/python/*.py /srv && cd /srv &&
  python events.py &&
  { gunicorn -b :80 -w 2 --capture-output --access-logfile /logs/gunicorn.access.log --error-logfile /logs/gunicorn.error.log server:wsgi &
    uvicorn --host 0.0.0.0 --port 81 server:asgi > /logs/uvicorn.log 2>&1 &
    flask --app server:flask_app run -h 0.0.0.0 -p 82 > /logs/werkzeug.log 2>&1 &
    python server.py django > /logs/django.runserver.log 2>&1 &
    python server.py aiohttp & wait; }'
replay python:80 python:81 python:82 python:83 python:84
ver python in_ python python3 --version; in_ python /v/bin/pip list --format freeze | sed 's/\(.*\)==\(.*\)/pip \1	\2/' >> "$OUT/versions.tsv"
finish python
