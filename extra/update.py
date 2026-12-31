#!/usr/bin/env python3
"""Renews extra/bots.toml and the last section of extra/attacks.toml from public lists. Runs once a day, see
.github/workflows/lists.yml. Needs Python 3.11 and nothing else. What it downloads is only data: it is never run."""

import io
import json
import re
import sys
import tarfile
import tomllib
import urllib.request
from pathlib import Path

HERE = Path(__file__).parent
CONFIG = HERE.parent / "config"
AI = "https://raw.githubusercontent.com/ai-robots-txt/ai.robots.txt/main/robots.json"
CRAWLERS = "https://raw.githubusercontent.com/monperrus/crawler-user-agents/master/crawler-user-agents.json"
EXPLOITED = "https://www.cisa.gov/sites/default/files/feeds/known_exploited_vulnerabilities.json"
TEMPLATES = "https://codeload.github.com/projectdiscovery/nuclei-templates/tar.gz/refs/heads/main"
MARK = "# --- Everything below is written by update.py ---\n"

# Words of these browsers and phones must never become a bot.
BROWSERS = """
Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0 OPR/120.0 YaBrowser/25.8 Vivaldi/7.5
Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 CriOS/140.0 FxiOS/143.0 Mobile/15E148 Safari/604.1 GSA/380.0 Instagram 390.0 [FBAN/FBIOS;FBAV/500.0]
Mozilla/5.0 (Linux; Android 16; CUBOT KINGKONG; SM-S938B Build/AP3A; wv) AppleWebKit/537.36 Version/4.0 Chrome/140.0 Mobile Safari/537.36 SamsungBrowser/28.0 MiuiBrowser/19 HuaweiBrowser/16 UCBrowser/16 DuckDuckGo/5 MicroMessenger/8 Telegram-Android/12
Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:143.0) Gecko/20100101 Firefox/143.0 Trident/7.0 MSIE Presto Dalvik/2.1.0 CrKey SmartTV Tizen Web0S PlayStation Nintendo Electron/38 Viber/26 Tumblr Pinterest Mail.Ru Snapchat Flipboard Goodreads Disqus Evernote Asana Nextcloud Dropbox
""".lower()

KINDS = {"ai": "AI", "search": "Search", "seo": "SEO", "social": "Preview", "feed": "Feed", "archiv": "Archive", "monitor": "Monitoring", "scan": "Survey", "secur": "Survey", "advert": "SEO", "http": "Script"}
# Pages that shops and wikis show to everybody, and made-up names of folders.
ORDINARY = re.compile(r"^/(customer|pages|rest|public|help|player|hax|jsonapi|forms|o)/")
# A last word like these says nothing: many sites have such a page.
COMMON = re.compile(r"(log-?[io]n\w*|sign_?(in|up|out)|register|index|default|home|main|version|status|users?|settings|config|admin\w*|upload|create|setup|install|readme|feed|graphql|token|refresh|session|search|webhooks?|ping|health|info|jobs|account)(\.\w+)?/?$")


def fetch(url, most):
    request = urllib.request.Request(url, headers={"User-Agent": "logutil-lists"})
    with urllib.request.urlopen(request, timeout=120) as answer:
        data = answer.read(most + 1)
    if len(data) > most:
        sys.exit(f"{url}: larger than {most} bytes")
    return data


def toml(word):
    return json.dumps(word, ensure_ascii=False)


def section(name, words):
    lines, line = [], ""
    for word in map(toml, words):
        if len(line) + len(word) > 125:
            lines, line = lines + [line.rstrip()], ""
        line += word + ", "
    return f"{toml(name)} = [\n" + "".join(f"    {line}\n" for line in [*lines, line.rstrip()]) + "]\n"


# A plain word alone (Operator, Cursor, Scout) is met in ordinary browsers too, so a name must look like a program's.
ROBOT = re.compile(r".(bot|crawl|spider|fetch|monitor|scan|check|scrap|preview|archiv|valid|uptime|agent)|(bot|crawler|spider|feed|rss|uptime|web|site|link)\w", re.I)


def is_word(word):
    special = ROBOT.search(word) or re.search(r"[a-z][A-Z]|\w[.-]\w", word)
    return bool(special) and 5 <= len(word) <= 60 and re.fullmatch(r"[\w .:/+()@&'-]+", word, re.A) is not None and word == word.strip()


def bots():
    built_in = tomllib.loads((CONFIG / "bots.toml").read_text())["bots"]
    known = [w.lower() for bots in built_in.values() for bot in bots for w in ([bot] if isinstance(bot, str) else bot["find"])]
    found = {}

    def add(word, kind, agents):
        low = word.lower()
        if is_word(word) and low not in BROWSERS and not any(k in low for k in known) and not any(k in a.lower() for a in agents for k in known):
            found.setdefault(low, (kind, word))

    for name in json.loads(fetch(AI, 5 << 20)):
        if not name.startswith("__"):
            add(name, "AI", [])
    for entry in json.loads(fetch(CRAWLERS, 20 << 20)):
        # only plain words: a pattern with choices or classes cannot be written as one
        word = entry["pattern"].replace("(^| )", "").replace("\\/", "/").replace("\\.", ".").replace("\\-", "-").strip().rstrip("/")
        agents = entry.get("instances", [])
        if agents and not re.search(r"[\\^$*+?\[\]{}|()]", word) and any(word in a for a in agents):
            tags = " ".join(entry.get("tags", []))
            add(word, next((kind for tag, kind in KINDS.items() if re.search(rf"\b{tag}", tags)), "Crawler"), agents)
    # a word inside another one is enough
    words = sorted((w for w in found if not any(o != w and o in w for o in found)))
    kinds = {}
    for word in words:
        kind, name = found[word]
        kinds.setdefault(kind, []).append(name)
    if len(words) < 200:
        sys.exit(f"only {len(words)} bots: a source has changed its form")
    head = (
        "# The long list of bots: what is not in the built-in config/bots.toml. Without it such a bot is still shown under its own\n"
        "# name; this file only tells its kind.\n#\n"
        "# To use it, copy this file to your log folder or your home folder as .logutil.toml. If you already have that file, copy the\n"
        "# lines you need into its [bots] section.\n#\n"
        "# Written by update.py every day from ai-robots-txt/ai.robots.txt and monperrus/crawler-user-agents (both MIT): do not edit.\n\n[bots]\n"
    )
    (HERE / "bots.toml").write_text(head + "".join(section(kind, kinds[kind]) for kind in sorted(kinds)))
    print("bots:", {kind: len(words) for kind, words in sorted(kinds.items())})


def attacks():
    file = HERE / "attacks.toml"
    own = file.read_text().split(MARK)[0].rstrip() + "\n"
    lists = [tomllib.loads(text)["attacks"] for text in ((CONFIG / "attacks.toml").read_text(), own)]
    known = [sign.lower() for signs in lists for words in signs.values() for sign in words]
    exploited = {v["cveID"].lower() for v in json.loads(fetch(EXPLOITED, 20 << 20))["vulnerabilities"]}
    found = set()
    with tarfile.open(fileobj=io.BytesIO(fetch(TEMPLATES, 300 << 20)), mode="r:gz") as archive:
        for member in archive:
            name = re.search(r"/http/cves/\d+/(cve-\d+-\d+)\.yaml$", member.name.lower())
            if not member.isfile() or member.size > 1 << 20 or not name or name[1] not in exploited:
                continue
            text = archive.extractfile(member).read().decode("utf-8", "replace")
            asked = re.findall(r"\{\{(?:BaseURL|RootURL)\}\}(/[^\s\"'?#]*)", text) + re.findall(r"^\s*(?:GET|POST|PUT) (/[^\s?#]*)", text, re.M)
            for path in {path.lower().rstrip("/") for path in asked}:
                # two parts or more, one of them rare: `/users/sign_in` is a page of many sites
                rare = re.search(r"\.(cgi|jsp|jspx|do|action|asmx|ashx|svc|cfm|cfc|ccp|dll|xhtml|esp|vm)$", path) or len(path) >= 28
                if re.fullmatch(r"/[\w./+:;!~-]{11,79}", path, re.A) and path.count("/") >= 2 and rare and not COMMON.search(path) and not ORDINARY.search(path) and "wp-content" not in path:
                    if not any(all(part in path for part in sign.split("*")) for sign in known):
                        found.add(path)
    signs = sorted(p for p in found if not any(o != p and o in p for o in found))
    if len(signs) < 30:
        sys.exit(f"only {len(signs)} addresses of holes: a source has changed its form")
    note = "# Addresses of holes that are being used in real attacks: the CISA list, addresses from nuclei-templates (MIT).\n"
    file.write_text(own + "\n" + MARK + note + section("Exploited holes", signs))
    print("addresses of exploited holes:", len(signs))


bots()
attacks()
for file in ("bots.toml", "attacks.toml"):
    tomllib.loads((HERE / file).read_text())
