"""Loads pages with the page program alone and as the window runs it: in a cage, with the network in another process.

Usage: python locked.py FOLDER, with livepage.exe and cage.exe in it."""

import http.server
import os
import sys
import threading
import time

import psutil

from measure import GO, QUIT, Page, judge, text

HOME = b"""<!DOCTYPE html><title>none</title><canvas id=c></canvas><p style="font:16px Georgia">words</p><script>
document.cookie = 'theme=grey';
const d = new Date(2027, 6, 1), x = c.getContext('2d'), w = f => { x.font = '40px ' + f; return Math.round(x.measureText('Wide words').width) };
crypto.randomUUID();
const fixed = [d.getTimezoneOffset(), Intl.DateTimeFormat().resolvedOptions().timeZone, navigator.language, navigator.hardwareConcurrency,
  w('Arial'), w('Georgia'), w('Consolas'), x.measureText('\\u4e2d\\u6587').width > 0, isSecureContext, navigator.cookieEnabled, document.cookie].join(' ');
fetch('/big').then(r => r.arrayBuffer()).then(b => { document.title = 'done ' + b.byteLength + ' ' + fixed });
</script>"""
WHO = b"<title>none</title><script>document.title='who '+(document.cookie||'nobody')</script>"
BIG = os.urandom(20_000_000)
seen = []


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        body = {"/": HOME, "/big": BIG, "/who": WHO}.get(self.path, b"")
        seen.append((self.path, self.headers.get("cookie")))
        self.send_response(200)
        self.send_header("content-type", "text/html" if self.path != "/big" else "application/octet-stream")
        self.send_header("content-length", str(len(body)))
        if self.path == "/":
            self.send_header("set-cookie", "secret=1; HttpOnly")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def load(program, number, address, starts):
    began = time.time()
    page = Page(program, number, address, True)
    while time.time() - began < 25 and page.process.poll() is None:
        if page.title.startswith(starts) and not page.loading:
            break
        time.sleep(0.002)
    return page, page.title, time.time() - began


def wait(page, starts, began):
    while time.time() - began < 25 and page.process.poll() is None:
        if page.title.startswith(starts) and not page.loading:
            break
        time.sleep(0.002)
    return time.time() - began


def ready(program, site):
    """How much sooner a page is there whose process was started ahead of time, and what such a process takes."""
    os.environ["CAGE"] = "on"
    for turn in range(4):
        for address, starts in ((site + "/who", "who"), ("https://en.wikipedia.org/wiki/Cat", "Cat")):
            times = []
            for ahead in (False, True):
                number = 1000 + turn * 10 + ahead + (5 if starts == "Cat" else 0)
                began = time.time()
                page = Page(program, number, "about:blank" if ahead else address, True)
                if ahead:
                    time.sleep(1.5)
                    own = psutil.Process(page.process.pid)
                    sizes = [p.memory_info().private / 2**20 for p in own.children() if p.name() == "livepage.exe"]
                    began = time.time()
                    page.send(GO, text(address))
                times.append(wait(page, starts, began))
                page.send(QUIT)
                page.process.wait(8)
            print(f"{starts}: started for it {times[0]:.3f} s, ready before {times[1]:.3f} s; waiting takes MB", [round(s) for s in sizes])


def main():
    folder = os.path.abspath(sys.argv[1])
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    threading.Thread(target=judge, args=([],), daemon=True).start()
    site = f"http://127.0.0.1:{server.server_port}"
    titles, number = {}, 0
    for turn in range(3):
        for way, name, cage in (("alone", "livepage.exe", ""), ("split", "cage.exe", "off"), ("caged", "cage.exe", "on")):
            os.environ["CAGE"] = cage
            for address, starts in ((site + "/", "done"), ("https://en.wikipedia.org/wiki/Cat", "Cat")):
                number += 1
                page, title, took = load(os.path.join(folder, name), number, address, starts)
                time.sleep(0.5)
                sizes = []
                if page.process.poll() is None:
                    own = psutil.Process(page.process.pid)
                    for p in [own, *own.children(recursive=True)]:
                        if p.name() == "livepage.exe":
                            sizes.append(f"{p.memory_info().private / 2**20:.0f}")
                print(f"{way}: {took:6.3f} s, {page.frames} pictures, MB {'+'.join(sizes):8} {title[:110]!r} {page.process.poll() or ''}")
                titles.setdefault(address, set()).add(title)
                page.send(QUIT)
                with page.lock:
                    page.process.stdin.close()
                try:
                    page.process.wait(5)
                except Exception:
                    print("  it doesn't end")
                    titles["ends"] = {1, 2}
                    page.process.kill()
    ready(os.path.join(folder, "cage.exe"), site)
    bad = [t for t in titles.values() if len(t) != 1] or [t for t in titles.values() if not next(iter(t)).startswith(("done", "Cat"))]
    bad += [t for t in titles[site + "/"] if "true true theme=grey" not in t]
    print("FAILED: " + str(bad) if bad else "All ways give the same page.")
    return 1 if bad else 0


sys.exit(main())
