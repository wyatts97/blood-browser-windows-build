"""Where a live page's memory goes, on Windows: measure.py LIVEPAGE_EXE [ADDRESS ...]

Opens every address at once, each in a page process of its own, as a browser with that many tabs
does. Only the first is on screen, so only its pictures are taken.
"""

import ctypes
import mmap
import os
import queue
import re
import struct
import subprocess
import sys
import threading
import time
import urllib.request
from collections import Counter

import psutil

SITES = [
    "https://en.wikipedia.org/wiki/Web_browser",
    "https://news.ycombinator.com/",
    "https://www.bbc.com/news",
    "https://github.com/rust-lang/rust",
    "https://stackoverflow.com/questions",
    "https://www.rust-lang.org/",
    "https://developer.mozilla.org/en-US/docs/Web",
    "https://www.nasa.gov/",
    "https://www.gutenberg.org/",
    "https://archive.org/",
]
PICTURES = 3840 * 2160 * 4 * 2
MB = 1024 * 1024
HELLO, RESIZE, GO, QUIT, VISIBLE, TIDY, ANSWER, TAKEN = 0, 1, 2, 11, 12, 13, 17, 19
STRIP = 256
FRAME, STATUS, MEMORY, QUESTION = 1, 2, 6, 12

# Filter lists for "--block", by the EasyList authors (https://easylist.to), from the copy that uBlock Origin publishes.
LISTS = [f"https://ublockorigin.github.io/uAssets/thirdparties/{name}.txt" for name in ("easylist", "easyprivacy")]
KINDS = ["other", "subdocument", "stylesheet", "script", "image", "font", "media", "xmlhttprequest"]
questions = queue.Queue()


def judge(lists):
    """Answers what pages ask before a request leaves. The library wants one thread."""
    engine = None
    if lists:
        import adblock

        rules = adblock.FilterSet()
        for text_of_list in lists:
            rules.add_filter_list(text_of_list)
        engine = adblock.Engine(rules)
    while True:
        page, body = questions.get()
        kind, at, texts = KINDS[body[9]], 10, []
        for _ in range(3):
            size = struct.unpack_from("<I", body, at)[0]
            texts.append(body[at + 4 : at + 4 + size].decode())
            at += 4 + size
        refuse = bool(engine and engine.check_network_urls(texts[0], texts[1], kind).matched)
        page.asked += 1
        page.refused += refuse
        page.send(ANSWER, body[1:9] + bytes([refuse]))


class Region(ctypes.Structure):
    _fields_ = [
        ("base", ctypes.c_uint64),
        ("allocation", ctypes.c_uint64),
        ("first_protect", ctypes.c_uint32),
        ("partition", ctypes.c_uint32),
        ("size", ctypes.c_uint64),
        ("state", ctypes.c_uint32),
        ("protect", ctypes.c_uint32),
        ("type", ctypes.c_uint32),
        ("padding", ctypes.c_uint32),
    ]


def allocations(pid):
    """Committed private bytes of each allocation."""
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.restype = ctypes.c_void_p
    kernel.VirtualQueryEx.argtypes = [ctypes.c_void_p, ctypes.c_uint64, ctypes.c_void_p, ctypes.c_size_t]
    kernel.VirtualQueryEx.restype = ctypes.c_size_t
    kernel.CloseHandle.argtypes = [ctypes.c_void_p]
    process = kernel.OpenProcess(0x0410, False, pid)
    region, at, found = Region(), 0, Counter()
    while kernel.VirtualQueryEx(process, at, ctypes.byref(region), ctypes.sizeof(region)):
        if region.state == 0x1000 and region.type == 0x20000:
            found[region.allocation] += region.size
        at = region.base + region.size
    kernel.CloseHandle(process)
    return found


def version():
    """The version of the messages, as the program itself has it."""
    source = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "livepage", "wire.blood")
    with open(source, encoding="utf-8") as file:
        return int(re.search(r"VERSION: u32 = (\d+)", file.read())[1])


def text(value):
    data = value.encode()
    return struct.pack("<I", len(data)) + data


class Page:
    def __init__(self, program, number, address, shown):
        self.address, self.shown = address, shown
        self.title, self.loading, self.frames, self.memory_text = "", True, 0, ""
        self.length = 0
        name = f"livepage-measure-{os.getpid()}-{number}"
        self.asked = self.refused = 0
        self.lock = threading.Lock()
        self.memory = mmap.mmap(-1, PICTURES, tagname=name)
        self.process = subprocess.Popen(
            [program, name, str(PICTURES)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        self.send(HELLO, struct.pack("<I", version()))
        self.send(RESIZE, struct.pack("<IIfB", 1280, 720, 1.0, 0))
        if not shown:
            self.send(VISIBLE, b"\0")
        if address != "about:blank":
            self.send(GO, text(address))
        threading.Thread(target=self.read, daemon=True).start()

    def send(self, kind, body=b""):
        with self.lock:
            if self.process.stdin.closed:
                return
            self.process.stdin.write(struct.pack("<IB", len(body) + 1, kind) + body)
            self.process.stdin.flush()

    def read(self):
        out = self.process.stdout
        while head := out.read(4):
            body = out.read(struct.unpack("<I", head)[0])
            if body[0] == FRAME:
                self.frames += 1
                epoch, width, places = self.strips(body)
                if self.shown:
                    self.drawn(width, places)
                    # Without this the page soon has no room left and stops drawing.
                    if places:
                        self.send(TAKEN, struct.pack(f"<I{len(places)}H", epoch, *places))
            elif body[0] == QUESTION:
                questions.put((self, body))
            elif body[0] == MEMORY:
                self.memory_text = body[5:].decode()
            elif body[0] == STATUS:
                at, texts = 1, []
                for _ in range(2):
                    size = struct.unpack_from("<I", body, at)[0]
                    texts.append(body[at + 4 : at + 4 + size].decode())
                    at += 4 + size
                self.title, self.loading = texts[1], bool(body[at])

    def strips(self, body):
        """Which strips a page is drawn on, and in which places of the shared memory the new ones are."""
        epoch, width, _, _, _, _, self.length = struct.unpack_from("<IIIIiff", body, 1)
        self.length = round(self.length)
        at = 30 + 4 + 17 * struct.unpack_from("<I", body, 30)[0]
        parts, places = struct.unpack_from("<I", body, at)[0], []
        at += 4
        for _ in range(parts):
            many = struct.unpack_from("<I", body, at + 13)[0]
            at += 17
            places += [place for _, place in struct.iter_unpack("<iI", body[at : at + 8 * many]) if place != 0xFFFFFFFF]
            at += 8 * many
        return epoch, width, places

    def drawn(self, width, places):
        """New strips are there."""

    def private(self):
        return psutil.Process(self.process.pid).memory_info().private


def main():
    program = os.path.abspath(sys.argv[1])
    block = "--block" in sys.argv
    sites = [a for a in sys.argv[2:] if a != "--block"] or SITES
    lists = [urllib.request.urlopen(url, timeout=60).read().decode() for url in LISTS] if block else []
    threading.Thread(target=judge, args=(lists,), daemon=True).start()
    print("Adverts and trackers are", "blocked" if block else "not blocked")
    pages = [Page(program, n, site, n == 1) for n, site in enumerate(sites)]
    started = time.time()
    print("Private MB of each page over time:")
    for moment in (2, 5, 10, 25):
        time.sleep(max(0, started + moment - time.time()))
        sizes = [page.private() / MB for page in pages]
        print(f"{moment:3} s  " + " ".join(f"{size:5.0f}" for size in sizes) + f"   total {sum(sizes):.0f}")
    before = [psutil.Process(p.process.pid).cpu_times() for p in pages]
    time.sleep(5)
    after = [psutil.Process(p.process.pid).cpu_times() for p in pages]
    for page, a, b in zip(pages, before, after):
        info = psutil.Process(page.process.pid).memory_info()
        busy = (b.user + b.system - a.user - a.system) / 5 * 100
        found = allocations(page.process.pid)
        big = sorted((size for size in found.values() if size >= MB), reverse=True)
        small = sum(size for size in found.values() if size < MB)
        helpers = sum(c.memory_info().private for c in psutil.Process(page.process.pid).children())
        print(
            f'\n{page.address}  "{page.title}"{" still loading" if page.loading else ""}\n'
            f"  private {info.private / MB:.0f} MB, in memory {info.rss / MB:.0f} MB, peak {info.peak_wset / MB:.0f} MB, "
            f"console helper {helpers / MB:.0f} MB, {page.frames} pictures, {busy:.0f}% of a processor at rest\n"
            f"  allocations: {sum(big) / MB:.0f} MB in {len(big)} of 1 MB or more, {small / MB:.0f} MB in smaller ones\n"
            f"  largest: " + " ".join(f"{size / MB:.1f}" for size in big[:16]) + "\n"
            f"  requests: {page.asked}, of which refused {page.refused}"
        )
    print("\nPrivate MB after each way to free memory:")
    for ways, name in ((0, "before"), (1, "garbage"), (2, "painted"), (4, "spare"), (8, "unused")):
        for page in pages:
            page.memory_text = ""
            page.send(TIDY, bytes([ways]))
        end = time.time() + 20
        while time.time() < end and not all(page.memory_text for page in pages):
            time.sleep(0.1)
        time.sleep(0.5)
        sizes = [page.private() / MB for page in pages]
        print(f"{name:8}" + " ".join(f"{size:5.0f}" for size in sizes) + f"   total {sum(sizes):.0f}")
        if ways in (0, 4):
            for page in pages:
                print(f"    {page.address[:40]}: {page.memory_text[:900]}")
    for page in pages:
        page.send(QUIT)
    for page in pages:
        page.process.wait(10)


if __name__ == "__main__":
    main()
