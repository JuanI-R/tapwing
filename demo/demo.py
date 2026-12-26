"""Shows the tablet screen with made-up data, no PC program or Discord needed.

    python demo/demo.py   ->   http://127.0.0.1:4180
"""
import http.server
import json
import pathlib
import urllib.parse

WEB = pathlib.Path(__file__).resolve().parent.parent / "pc" / "web"
TYPES = {".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".woff2": "font/woff2"}


def person(n, name, **more):
    return {"id": str(n), "name": name, "avatar": None, "muted": False, "local_mute": False,
            "speaking": False, "volume": 100, **more}


def song(name, by, n):
    return {"uri": f"demo:{n}", "in": None, "name": name, "by": by, "img": None}


GAMES = {"demo:nebula": ("Nebula Drift", "#1b1147", "#ff5fa8"), "demo:volcano": ("Volcano", "#3a0d08", "#ff8a3c"),
         "demo:tide": ("High Tide", "#04303d", "#3fe0d0"), "demo:woods": ("Deep Woods", "#0d2b16", "#a4e05a"),
         "demo:dune": ("Dune 9", "#3b2608", "#ffd15c")}
DATA = {
    "games": [{"id": i, "name": g[0], "running": i == "demo:nebula", "hero": True, "logo": True, "cover": False}
              for i, g in GAMES.items()],
    "discord": {
        "connected": True, "error": None, "me": "1", "ping": 24, "mute": False, "deaf": False, "camera": False,
        "sharing": None, "stream_access": True, "lobby": [],
        "room": {"id": "1", "name": "General", "guild_name": "The Usual Crew", "guild_icon": None, "people": [
            person(1, "You"), person(2, "Luna", speaking=True), person(3, "Theo", volume=80),
            person(4, "Vera", muted=True)]}},
    "sound": {"volume": 70, "muted": False, "outputs": [
        {"id": "a", "name": "Headphones", "current": True}, {"id": "b", "name": "Speakers", "current": False}],
        "apps": [{"id": k, "name": n, "kind": k, "volume": v, "muted": False} for k, n, v in
                 (("game", "Game", 55), ("discord", "Discord", 80), ("spotify", "Spotify", 35), ("browser", "Web", 45))]},
    "levels": {"master": 45, "apps": {"game": 60, "discord": 35, "spotify": 50, "browser": 0}},
    "media": {"title": "Southern Lights", "artist": "Made-Up Band", "playing": True, "position": 74,
              "duration": 201, "cover": "demo"},
    "spotify": True,
    "library": {"lists": [{"uri": f"demo:l{i}", "name": n, "img": None} for i, n in enumerate(
        ("Gaming", "Road trip", "Sunday", "Focus", "Barbecue", "Classics"))],
        "recent": [song("Southern Lights", "Made-Up Band", 1), song("Kilometre Zero", "Another Band", 2)]},
}
STUB = """<script>
const DEMO = %s; let step = 0;
window.WebSocket = class {
  constructor() { this.readyState = 1; setTimeout(() => { this.onopen(); for (const t in DEMO) this.push(t, DEMO[t]); this.stats(); setInterval(() => this.stats(), 1000); for (let i = 0; i < 39; i++) this.stats(); }, 50); }
  push(t, d) { this.onmessage({data: JSON.stringify({t, d})}); }
  stats() { step++; this.push('stats', {cpu: Math.round(28 + 14 * Math.sin(step / 3) + 6 * Math.sin(step)), cpu_temp: null, gpu: Math.round(62 + 12 * Math.sin(step / 5)), gpu_temp: 64, ram: {used_gb: 14, total_gb: 32, percent: 44}, disk: {percent: 58}}); }
  send() {} close() {}
};
</script>"""


def hero(game):
    name, dark, light = GAMES.get(game, ("", "#222", "#fff"))
    hills = "".join(f'<path d="M0 {y} Q300 {y - 190} 640 {y - 30} T1280 {y - 80} V620 H0Z" fill="{light}" opacity="{o}"/>'
                    for y, o in ((430, .18), (500, .3), (580, .5)))
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="620" viewBox="0 0 1280 620">'
            f'<defs><radialGradient id="g" cx=".7" cy=".3"><stop stop-color="{light}"/><stop offset=".5" stop-color="{dark}"/></radialGradient></defs>'
            f'<rect width="1280" height="620" fill="url(#g)"/><circle cx="900" cy="190" r="95" fill="{light}"/>{hills}</svg>')


def logo(game):
    name = GAMES.get(game, ("",))[0]
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="420" height="110" viewBox="0 0 420 110"><text x="210" y="74" '
            f'text-anchor="middle" font-family="Arial Black,Arial" font-weight="900" font-size="50" fill="#fff" '
            f'textLength="390" lengthAdjust="spacingAndGlyphs">{name}</text></svg>')


COVER = ('<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="#5a2a86"/>'
         '<circle cx="150" cy="170" r="85" fill="#ffb35c"/><path d="M0 200 Q80 160 150 205 T300 190 V300 H0Z" fill="#2a1450"/></svg>')


class Demo(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = urllib.parse.unquote(urllib.parse.urlsplit(self.path).path)
        kind = "image/svg+xml"
        if path == "/":
            kind = "text/html; charset=utf-8"
            page = (WEB / "index.html").read_text("utf-8")
            body = page.replace("<script", STUB % json.dumps(DATA) + "<script", 1)
        elif path.startswith("/art/"):
            _, _, game, what = path.split("/", 3)
            body = logo(game) if what == "logo" else hero(game)
        elif path.startswith("/cover/"):
            body = COVER
        else:
            name = pathlib.PurePosixPath(path).name
            f = WEB / (("red-hat-display-" + name) if name.endswith(".woff2") else name)
            if not path.startswith("/web/") or not f.is_file():
                return self.send_error(404)
            kind, body = TYPES.get(f.suffix, "application/octet-stream"), f.read_bytes()
        body = body if isinstance(body, bytes) else body.encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


if __name__ == "__main__":
    print("http://127.0.0.1:4180")
    http.server.ThreadingHTTPServer(("127.0.0.1", 4180), Demo).serve_forever()
