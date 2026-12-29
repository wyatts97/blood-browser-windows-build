"""The pages that compare.py gives to both browsers, and a server that hears their results.

pages.py FOLDER [PORT] serves them on their own. FOLDER holds Speedometer 3.1 (https://github.com/WebKit/Speedometer).
"""

import http.server
import json
import pathlib
import queue
import sys
import threading
import time

# Tells the server how each step went. Added after Speedometer's own code, which stays as it is otherwise.
REPORT = """
const tell = (what, value) => fetch("/tell", { method: "POST", body: JSON.stringify([what, value]) });
addEventListener("error", (e) => tell("fault", e.message));
const Client = MainBenchmarkClient.prototype;
const { willRunTest, didFinishLastIteration, handleError } = Client;
let suite = "";
Client.willRunTest = function (now, test) {
    if (now.name !== suite) tell("at", (suite = now.name));
    return willRunTest.call(this, now, test);
};
Client.didFinishLastIteration = function (metrics) {
    didFinishLastIteration.call(this, metrics);
    tell("suites", Object.fromEntries(Object.entries(metrics).map(([name, m]) => [name, m.mean])));
};
Client.handleError = function (error) {
    tell("failed", suite + ": " + error);
    return handleError.call(this, error);
};
"""

TYPING = b"""<!doctype html><title>Typing</title><body style="margin:0"><input id=i autofocus
style="position:absolute;left:0;top:0;width:600px;height:40px;font:24px sans-serif"><script>
// From the press until the frame with its letter is drawn: the first task after the next frame.
onkeydown = (e) => requestAnimationFrame(() => {
    const after = new MessageChannel();
    after.port1.onmessage = () => {
        const took = performance.now() - e.timeStamp;
        fetch("/tell", { method: "POST", body: JSON.stringify(["key", took]) });
    };
    after.port2.postMessage(0);
});
</script>"""


class Handler(http.server.SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def give(self, body, kind):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/typing":
            return self.give(TYPING, "text/html")
        if self.path == "/resources/main.mjs":
            code = pathlib.Path(self.directory, "resources/main.mjs").read_text(encoding="utf-8")
            return self.give((code + REPORT).encode(), "text/javascript")
        return super().do_GET()

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.give(b"", "text/plain")
        self.server.heard.put((time.perf_counter(), *json.loads(body)))


Handler.extensions_map = {**Handler.extensions_map, ".mjs": "text/javascript", ".js": "text/javascript"}


def serve(folder, port=0):
    """The server, which listens on this computer only. Results arrive in `heard`."""
    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", port), lambda *a, **k: Handler(*a, directory=str(folder), **k)
    )
    server.heard = queue.Queue()
    # A browser that is closed breaks its connections off.
    server.handle_error = lambda *_: None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


if __name__ == "__main__":
    running = serve(sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 0)
    print(f"http://127.0.0.1:{running.server_port}/", flush=True)
    while True:
        at, what, value = running.heard.get()
        print(f"{at:.1f} {what}: {json.dumps(value)}", flush=True)
