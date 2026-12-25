#!/usr/bin/env python3
import json
import os
import re
import sys
import threading
import time
import unicodedata
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs, quote, unquote
from urllib.request import Request, urlopen
from urllib.error import HTTPError

_PORT_ENV = os.environ.get("PORT")
_CLOUD = bool(_PORT_ENV or os.environ.get("RAILWAY_ENVIRONMENT") or os.environ.get("RENDER") or os.environ.get("KOYEB_SERVICE_NAME") or os.environ.get("DYNO"))
BIND = os.environ.get("SC_LITE_BIND") or (f"{'0.0.0.0' if _CLOUD else '127.0.0.1'}:{_PORT_ENV or '8080'}")
SC_WEB = "https://soundcloud.com"
SC_API = "https://api-v2.soundcloud.com"
UA = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0"

_client_id = {"id": None, "ts": 0}
_lock = threading.Lock()


def http_get(url, timeout=15):
    req = Request(url, headers={"User-Agent": UA, "Accept": "text/html,application/json,*/*"})
    with urlopen(req, timeout=timeout) as r:
        return r.read().decode("utf-8", errors="replace")


def http_get_json(url, timeout=15):
    return json.loads(http_get(url, timeout=timeout))


def find_client_id(text):
    for pat in [r'client_id":"([A-Za-z0-9_-]{20,})"', r'client_id:"([A-Za-z0-9_-]{20,})"', r'client_id=([A-Za-z0-9_-]{20,})']:
        m = re.search(pat, text)
        if m:
            return m.group(1)
    return None


def extract_client_id():
    home = http_get(SC_WEB)
    scripts = re.findall(r'<script[^>]+src="([^"]+sndcdn\.com/assets/[^"]+\.js)"', home)
    for src in reversed(scripts):
        try:
            js = http_get(src)
        except Exception:
            continue
        cid = find_client_id(js)
        if cid:
            return cid
    cid = find_client_id(home)
    if cid:
        return cid
    raise RuntimeError("could not extract SoundCloud client_id")


def get_client_id(force=False):
    with _lock:
        if not force and _client_id["id"] and (time.time() - _client_id["ts"] < 1800):
            return _client_id["id"]
    cid = extract_client_id()
    with _lock:
        _client_id["id"] = cid
        _client_id["ts"] = time.time()
    return cid


def preferred_script(track):
    """Keep only Latin/Cyrillic titles+artists for the default feed (no random foreign-script viral clips)."""
    text = ((track or {}).get("title") or "") + " " + ((track or {}).get("artist") or "")
    for ch in text:
        if ch.isalpha():
            try:
                name = unicodedata.name(ch)
            except ValueError:
                return False
            if "LATIN" not in name and "CYRILLIC" not in name:
                return False
    return True


def has_cyrillic(text):
    for ch in (text or ""):
        if ch.isalpha() and "CYRILLIC" in unicodedata.name(ch, ""):
            return True
    return False


def with_fresh(fn):
    cid = get_client_id(False)
    try:
        return fn(cid)
    except HTTPError as e:
        if e.code in (401, 403):
            cid = get_client_id(True)
            return fn(cid)
        raise


def pick_artwork(t):
    a = (t.get("artwork_url") or "") if isinstance(t, dict) else ""
    if not a and isinstance(t, dict):
        u = t.get("user") or {}
        a = u.get("avatar_url") or ""
    return a.replace("-large.", "-t300x300.")


def pick_transcoding(t):
    media = t.get("media") or {} if isinstance(t, dict) else {}
    trans = media.get("transcodings") or []
    hls = ""
    for item in trans:
        if not isinstance(item, dict):
            continue
        fmt = item.get("format") or {}
        protocol = fmt.get("protocol") or ""
        url = item.get("url") or ""
        if not url:
            continue
        if protocol == "progressive":
            return url
        if protocol == "hls" and not hls:
            hls = url
    return hls


def normalize_track(t):
    if not isinstance(t, dict):
        return None
    tid = t.get("id")
    if tid is None:
        return None
    user = t.get("user") or {}
    return {
        "id": tid,
        "title": t.get("title") or "Untitled",
        "artist": user.get("username") or "Unknown",
        "artwork": pick_artwork(t),
        "duration_ms": t.get("duration") or 0,
        "permalink_url": t.get("permalink_url") or "",
        "stream_transcoding": pick_transcoding(t),
    }


def normalize_collection(v):
    out = []
    if isinstance(v, dict):
        arr = v.get("collection")
    else:
        arr = v
    if not isinstance(arr, list):
        return out
    for item in arr:
        if not isinstance(item, dict):
            continue
        track = item.get("track") if isinstance(item.get("track"), dict) else item
        t = normalize_track(track)
        if t and t.get("stream_transcoding"):
            out.append(t)
    return out


def api_search(q, limit=20):
    def go(cid):
        url = f"{SC_API}/search/tracks?q={quote(q)}&client_id={quote(cid)}&limit={int(limit)}&linked_partitioning=1"
        return http_get_json(url)
    v = with_fresh(go)
    return {"tracks": normalize_collection(v)}


_charts_cache = {}
CHARTS_TTL = 600

GENRE_QUERIES = {
    "all": [
        "русские хиты",
        "русская музыка",
        "русский рэп",
        "русская попса",
        "русский рок",
        "шансон",
    ],
    "pop": [
        "русская попса",
        "русская поп музыка",
        "русские хиты",
        "русские поп хиты",
    ],
    "rap": [
        "русский рэп",
        "русский хип-хоп",
        "русский рэп новинки",
        "русский трэп",
    ],
    "rock": [
        "русский рок",
        "русская рок музыка",
        "русский рок хиты",
        "русский панк",
    ],
    "shanson": [
        "шансон",
        "русский шансон",
        "шансон лучшие песни",
        "русский шансон новинки",
    ],
    "electronic": [
        "русская электроника",
        "русская танцевальная музыка",
        "русский дэнс",
        "русская клубная музыка",
    ],
    "indie": [
        "русский инди",
        "русская инди музыка",
        "русский инди рок",
    ],
    "retro": [
        "русские хиты 90х",
        "русская дискотека 90х",
        "русские хиты 2000х",
        "золотые хиты русские",
    ],
}


def api_charts(genre="all"):
    genre = (genre or "all").strip().lower()
    if genre not in GENRE_QUERIES:
        genre = "all"

    # Кэш на 10 минут для каждого жанра
    cached = _charts_cache.get(genre)
    if cached and cached.get("tracks") and (time.time() - cached["ts"] < CHARTS_TTL):
        return {"tracks": cached["tracks"], "genre": genre}

    queries = GENRE_QUERIES[genre]

    def fetch_list(lst):
        results = []
        for q in lst:
            try:
                res = api_search(q, 8)
            except Exception:
                continue
            cyr = [
                t for t in res.get("tracks", [])
                if preferred_script(t) and has_cyrillic((t.get("title") or "") + " " + (t.get("artist") or ""))
            ]
            if cyr:
                results.append(cyr)
        return results

    try:
        get_client_id(False)  # прогрев client_id до параллельных запросов
    except Exception:
        pass

    # Разные запросы одного жанра выполняем параллельно
    lists = []
    try:
        groups = [[q] for q in queries]
        with ThreadPoolExecutor(max_workers=4) as ex:
            for res_lists in ex.map(fetch_list, groups):
                lists.extend(res_lists)
    except Exception:
        lists = []

    # Перемешиваем результаты разных запросов между собой
    out = []
    seen = set()
    idx = 0
    while len(out) < 30 and any(idx < len(l) for l in lists):
        for l in lists:
            if idx < len(l):
                t = l[idx]
                if t["id"] not in seen:
                    seen.add(t["id"])
                    out.append(t)
        idx += 1

    if not out and genre != "all":
        # Если жанр не дал результатов — берём общую русскую ленту
        return api_charts("all")

    if not out:
        # запасной вариант: только русскоязычные треки из поиска
        for q in ("русская музыка", "русские песни", "русские хиты"):
            try:
                res = api_search(q, 15)
            except Exception:
                continue
            cyr = [
                t for t in res.get("tracks", [])
                if preferred_script(t) and has_cyrillic((t.get("title") or "") + " " + (t.get("artist") or ""))
            ]
            out.extend(cyr)
            if len(out) >= 20:
                break

    out = out[:30]
    if out:
        _charts_cache[genre] = {"tracks": out, "ts": time.time()}
    return {"tracks": out, "genre": genre}


def api_resolve(input_url):
    def go(cid):
        url = f"{SC_API}/resolve?url={quote(input_url, safe='')}&client_id={quote(cid)}"
        return http_get_json(url)
    v = with_fresh(go)
    kind = v.get("kind") or ""
    if kind == "track":
        n = normalize_track(v)
        return {"kind": "track", "tracks": [n] if n else []}
    if kind == "playlist":
        tracks = normalize_collection({"collection": v.get("tracks") or []})
        return {"kind": "playlist", "title": v.get("title") or "Playlist", "tracks": tracks}
    if kind == "user":
        uid = v.get("id")
        def go2(cid):
            url = f"{SC_API}/users/{uid}/tracks?client_id={quote(cid)}&limit=30&linked_partitioning=1"
            return http_get_json(url)
        tv = with_fresh(go2)
        tracks = normalize_collection(tv)
        return {"kind": "user", "title": v.get("username") or "User", "tracks": tracks}
    if "tracks" in v:
        tracks = normalize_collection({"collection": v.get("tracks") or []})
        return {"kind": kind, "tracks": tracks}
    raise RuntimeError(f"unsupported SoundCloud URL type: {kind or 'unknown'}")


def api_related(track_id, limit=20):
    def go(cid):
        url = f"{SC_API}/tracks/{int(track_id)}/related?client_id={quote(cid)}&limit={int(limit)}&linked_partitioning=1"
        return http_get_json(url)
    v = with_fresh(go)
    return {"tracks": normalize_collection(v)}


def api_stream(transcoding_url):
    if not transcoding_url:
        raise RuntimeError("missing transcoding url")
    if not (transcoding_url.startswith("https://api-v2.soundcloud.com/") or transcoding_url.startswith("https://api.soundcloud.com/")):
        raise RuntimeError("invalid transcoding url")
    def go(cid):
        sep = "&" if "?" in transcoding_url else "?"
        url = f"{transcoding_url}{sep}client_id={quote(cid)}"
        return http_get_json(url)
    v = with_fresh(go)
    stream_url = v.get("url")
    if not stream_url:
        raise RuntimeError("no stream url in response")
    return {"url": stream_url}


ROOT = os.path.dirname(os.path.abspath(__file__))
STATIC_DIR = os.path.join(ROOT, "static")


def find_index():
    # Поддерживаем оба варианта: static/index.html и index.html в корне
    for p in (os.path.join(STATIC_DIR, "index.html"), os.path.join(ROOT, "index.html")):
        if os.path.isfile(p):
            return p
    return os.path.join(STATIC_DIR, "index.html")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        sys.stderr.write("%s - %s\n" % (self.address_string(), fmt % args))

    def _send(self, status, body, content_type="application/json; charset=utf-8"):
        data = body if isinstance(body, (bytes, bytearray)) else body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.end_headers()
        self.wfile.write(data)

    def _json(self, status, obj):
        self._send(status, json.dumps(obj, ensure_ascii=False), "application/json; charset=utf-8")

    def do_GET(self):
        u = urlparse(self.path)
        path = u.path
        qs = parse_qs(u.query)
        try:
            if path in ("/", "/index.html"):
                with open(find_index(), "rb") as f:
                    self._send(200, f.read(), "text/html; charset=utf-8")
                return
            # serve static files (manifest, icons, charts)
            if path.startswith("/static/"):
                rel = path[len("/static/"):]
                for base in (STATIC_DIR, ROOT):
                    local = os.path.normpath(os.path.join(base, rel))
                    if local.startswith(base + os.sep) and os.path.isfile(local):
                        ctype = "application/octet-stream"
                        if local.endswith(".svg"): ctype = "image/svg+xml"
                        elif local.endswith(".webmanifest"): ctype = "application/manifest+json"
                        elif local.endswith(".png"): ctype = "image/png"
                        elif local.endswith(".css"): ctype = "text/css; charset=utf-8"
                        elif local.endswith(".js"): ctype = "application/javascript; charset=utf-8"
                        with open(local, "rb") as f:
                            self._send(200, f.read(), ctype)
                        return
            if path == "/api/health":
                self._json(200, {"ok": True})
                return
            if path == "/api/charts":
                genre = (qs.get("genre") or ["all"])[0]
                self._json(200, api_charts(genre))
                return
            if path == "/api/related":
                tid = (qs.get("id") or [""])[0].strip()
                if not tid.isdigit():
                    self._json(400, {"error": "missing or invalid id"})
                    return
                limit = int((qs.get("limit") or ["20"])[0] or 20)
                self._json(200, api_related(tid, max(1, min(limit, 50))))
                return
            if path == "/api/search":
                q = (qs.get("q") or [""])[0].strip()
                if not q:
                    self._json(400, {"error": "missing q parameter"})
                    return
                limit = int((qs.get("limit") or ["20"])[0])
                self._json(200, api_search(q, max(1, min(limit, 50))))
                return
            if path == "/api/resolve":
                url = (qs.get("url") or [""])[0].strip()
                if not url:
                    self._json(400, {"error": "missing url parameter"})
                    return
                self._json(200, api_resolve(url))
                return
            if path == "/api/stream":
                url = (qs.get("url") or [""])[0].strip()
                self._json(200, api_stream(url))
                return
            self._json(404, {"error": "not found"})
        except Exception as e:
            self._json(500, {"error": str(e)})


def main():
    host, port = BIND.rsplit(":", 1)
    server = ThreadingHTTPServer((host, int(port)), Handler)
    print(f"sc-lite (python) running on http://{host}:{port}")
    print("Open it in your browser. Press Ctrl+C to stop.")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
