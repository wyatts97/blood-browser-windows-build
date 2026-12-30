"""Compares a live page program with Chrome on the same Windows machine.

compare.py LIVEPAGE_EXE SPEEDOMETER_FOLDER WHAT [ROUNDS], where WHAT is speedometer, sites or typing.
Needs: pip install psutil adblock websocket-client
"""

import json
import os
import queue
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

import measure
import pages
import websocket

CHROME = os.path.expandvars(r"%ProgramFiles%\Google\Chrome\Application\chrome.exe")
KEY, KEYS = 7, 40
# A browser that has just started is still busy with itself.
SETTLE = 5
FIRST = """new Promise((done) => new PerformanceObserver((l) => {
    const e = l.getEntriesByName("first-contentful-paint")[0]; if (e) done(e.startTime) })
    .observe({ type: "paint", buffered: true }))"""


# How long the page is, how many files it asked for, and its title: whether both got the same page.
WHOLE = """[document.documentElement.scrollHeight, performance.getEntriesByType("resource").length,
    document.title.slice(0, 30)]"""


class Live(measure.Page):
    """A page of our program. Remembers when its pictures came and which was the first with something on it."""

    def __init__(self, program, number, address):
        self.pictures = queue.Queue()
        self.asked_at = time.perf_counter()
        super().__init__(program, number, address, True)

    def send(self, kind, body=b""):
        if kind == measure.SHOWN:
            now = time.perf_counter()
            start = body[0] * (measure.PICTURES // 2)
            self.pictures.put((now, self.memory[start : start + 1280 * 720 * 4]))
        super().send(kind, body)

    def first_content(self, until):
        while time.perf_counter() < until:
            try:
                at, pixels = self.pictures.get(timeout=0.2)
            except queue.Empty:
                continue
            if self.title and pixels != pixels[:4] * (len(pixels) // 4):
                return at
        return None

    def key(self, down, character):
        body = struct.pack("<BBBIB", down, 0, 0, ord(character.upper()), 0)
        code = f"Key{character.upper()}"
        self.send(KEY, body + b"".join(measure.text(t) for t in (character, code, character if down else "")))

    def close(self):
        self.process.kill()
        self.process.wait()


class Chrome:
    """Chrome with a new profile and a window as large as our page."""

    def __init__(self):
        self.folder = tempfile.mkdtemp()
        self.process = subprocess.Popen(
            [
                CHROME,
                f"--user-data-dir={self.folder}",
                "--remote-debugging-port=0",
                "--remote-allow-origins=*",
                "--no-first-run",
                "--no-default-browser-check",
                "--headless=new",
                "--window-size=1280,720",
                "about:blank",
            ],
            stderr=subprocess.DEVNULL,
        )
        self.number, self.events = 0, []
        ready = os.path.join(self.folder, "DevToolsActivePort")
        for _ in range(200):
            if os.path.exists(ready) and os.path.getsize(ready):
                break
            time.sleep(0.1)
        with open(ready, encoding="utf-8") as file:
            port = file.readline().strip()
        for _ in range(50):
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/json") as answer:
                tabs = [t for t in json.load(answer) if t["type"] == "page"]
            if tabs:
                break
            time.sleep(0.1)
        self.socket = websocket.create_connection(tabs[0]["webSocketDebuggerUrl"], timeout=60)
        self.ask("Page.enable")

    def ask(self, method, **parameters):
        self.number += 1
        self.socket.send(json.dumps({"id": self.number, "method": method, "params": parameters}))
        while True:
            message = json.loads(self.socket.recv())
            if message.get("id") == self.number:
                return message.get("result", {})
            self.events.append((time.perf_counter(), message.get("method")))

    def value(self, script):
        answer = self.ask("Runtime.evaluate", expression=script, awaitPromise=True, returnByValue=True)
        return answer.get("result", {}).get("value")

    def loaded(self, seconds):
        """When the page told that it has loaded."""
        end = time.perf_counter() + seconds
        while True:
            for at, name in self.events:
                if name == "Page.loadEventFired":
                    return at
            if time.perf_counter() > end:
                return None
            self.socket.settimeout(max(0.1, end - time.perf_counter()))
            try:
                message = json.loads(self.socket.recv())
            except websocket.WebSocketTimeoutException:
                return None
            finally:
                self.socket.settimeout(60)
            self.events.append((time.perf_counter(), message.get("method")))

    def close(self):
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(self.process.pid)], capture_output=True, check=False)


def speedometer(program, folder, rounds):
    """Each app in a page of its own, since ours stalls when it goes through many in one page."""
    with open(os.path.join(folder, "resources", "tests.mjs"), encoding="utf-8") as file:
        blocks = file.read().split("Suites.push(")[1:]
    # The apps of an ordinary run.
    apps = [
        re.search(r'name: "([^"]+)"', b)[1] for b in blocks if not re.search(r"^    disabled: true", b, re.MULTILINE)
    ]
    server = pages.serve(folder)
    results = {}
    for name in ("chrome", "ours"):
        found = results[name] = {}
        for app in apps:
            address = f"http://127.0.0.1:{server.server_port}/?startAutomatically&iterationCount={rounds}&suites={app}"
            if name == "chrome":
                page = Chrome()
                page.ask("Page.navigate", url=address)
            else:
                page = Live(program, len(found), address)
            while True:
                try:
                    _, what, value = server.heard.get(timeout=60)
                except queue.Empty:
                    what, value = "failed", f"{app}: no answer for a minute"
                if what in ("failed", "fault"):
                    print(name, what, value)
                if what == "suites":
                    found.update({k: v for k, v in value.items() if k == app})
                if what in ("failed", "suites"):
                    break
            page.close()
        if found:
            # As Speedometer does it: 1000 / the geometric mean of the milliseconds.
            score = 1000 / statistics.geometric_mean(found.values())
            print(f"== {name}: Speedometer 3.1 score {score:.3g}, {len(found)} of {len(apps)} apps, {rounds} rounds")
    for app in apps:
        ours, chrome = (results[name].get(app) for name in ("ours", "chrome"))
        if ours and chrome:
            print(f"{app:34} ours {ours:7.0f} ms   chrome {chrome:6.1f} ms   {ours / chrome:5.1f} times")


def sites(program, _folder, rounds):
    """Milliseconds until something shows and until the page has loaded, each time with nothing kept from before."""

    def ms(at, start):
        return round((at - start) * 1000) if at else None

    rows = []
    for site in measure.SITES:
        results = {"ours": [], "chrome": []}
        for turn in range(rounds):
            # Taking turns, so a slow moment of the network doesn't fall on one of them only.
            for name in ("ours", "chrome") if turn % 2 else ("chrome", "ours"):
                if name == "chrome":
                    page = Chrome()
                    time.sleep(SETTLE)
                    page.value("1")
                    page.events.clear()
                    start = time.perf_counter()
                    page.ask("Page.navigate", url=site)
                    loaded = page.loaded(30)
                    shown = page.value(FIRST) if loaded else None
                    whole = page.value(WHOLE)
                    results[name].append((round(shown) if shown else None, ms(loaded, start), *(whole or [None])))
                else:
                    page = Live(program, len(rows) * 10 + turn, "about:blank")
                    time.sleep(SETTLE)
                    while not page.pictures.empty():
                        page.pictures.get()
                    page.title, page.loading = "", True
                    start = time.perf_counter()
                    page.send(measure.GO, measure.text(site))
                    shown = page.first_content(start + 30)
                    # Loaded once it stays so: a page may stop for a moment between two steps.
                    done = None
                    while time.perf_counter() < start + 30:
                        now = time.perf_counter()
                        if page.loading or not page.title:
                            done = None
                        elif done is None:
                            done = now
                        elif now - done > 1:
                            break
                        time.sleep(0.005)
                    results[name].append((ms(shown, start), ms(done, start), page.length, page.asked, page.title[:30]))
                page.close()
        rows.append(results)
        print(site, json.dumps(results), flush=True)
    for name in ("ours", "chrome"):
        for at, what in enumerate(("first content", "loaded")):
            middles = [statistics.median(good) for r in rows if (good := [t[at] for t in r[name] if t[at] is not None])]
            if middles:
                print(f"== {name}: {what}: {statistics.median(middles):.0f} ms in the middle of {len(middles)} sites")


def typing(program, folder, _rounds):
    """From a key press to the picture with its letter."""
    server = pages.serve(folder)
    address = f"http://127.0.0.1:{server.server_port}/typing"
    page = Live(program, 0, address)
    time.sleep(4)
    times = []
    for i in range(KEYS):
        # Not in step with the screen.
        time.sleep(0.2 + i * 0.0037)
        # What came until now, such as after the last key went up, isn't an answer to this one.
        while not page.pictures.empty():
            page.pictures.get()
        start = time.perf_counter()
        page.key(1, "a")
        try:
            times.append((page.pictures.get(timeout=2)[0] - start) * 1000)
        except queue.Empty:
            print("ours: a key without a picture")
        page.key(0, "a")
    time.sleep(1)
    page.close()
    print("in order:", " ".join(f"{t:.0f}" for t in times))
    tell_times("ours, until the picture is ready", times)
    tell_times("ours, by the page's own clock", heard_keys(server))

    page = Chrome()
    page.ask("Page.navigate", url=address)
    time.sleep(3)
    page.value("document.getElementById('i').focus()")
    for i in range(KEYS):
        time.sleep(0.2 + i * 0.0037)
        key = {"key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65}
        page.ask("Input.dispatchKeyEvent", type="keyDown", text="a", **key)
        page.ask("Input.dispatchKeyEvent", type="keyUp", **key)
    time.sleep(1)
    letters = page.value("document.getElementById('i').value.length")
    page.close()
    tell_times(f"chrome, by the page's own clock ({letters} letters)", heard_keys(server))


def heard_keys(server):
    times = []
    while not server.heard.empty():
        times.append(server.heard.get()[2])
    return times


def tell_times(name, times):
    if times:
        times = sorted(times)
        print(f"== {name}: {statistics.median(times):.0f} ms in the middle, {times[-1]:.0f} at most, {len(times)} keys")
    else:
        print(f"== {name}: nothing measured")


if __name__ == "__main__":
    program, folder, what = sys.argv[1:4]
    lists = []
    if what == "sites":
        lists = [urllib.request.urlopen(url, timeout=60).read().decode() for url in measure.LISTS]
    threading.Thread(target=measure.judge, args=(lists,), daemon=True).start()
    {"speedometer": speedometer, "sites": sites, "typing": typing}[what](
        os.path.abspath(program), folder, int(sys.argv[4]) if len(sys.argv) > 4 else 2
    )
