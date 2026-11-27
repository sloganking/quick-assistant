"""The smallest brain for Quick Assistant: it says back what you said.

    python examples/echo_brain.py            # serves http://127.0.0.1:8765, token "dev"
    quick-assistant --brain http ...         # with url / token in the config (README)

Standard library only. Replace `answer` with a call to your own agent.
"""
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN = "dev"


def answer(text):
    return "You said: %s" % text


class Brain(BaseHTTPRequestHandler):
    def _authorized(self):
        if self.headers.get("Authorization") == "Bearer " + TOKEN:
            return True
        self.send_response(401); self.end_headers()
        return False

    def _json(self, obj):
        body = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers(); self.wfile.write(body)

    def do_GET(self):
        if self._authorized() and self.path == "/v1/hello":
            self._json({"name": "echo brain", "contract": 1, "tools": False})

    def do_POST(self):
        if not self._authorized():
            return
        req = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        if self.path != "/v1/turn":  # /v1/tool_result and /v1/cancel
            return self._json({})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        reply = answer(req.get("text", ""))
        for name, data in (("delta", {"text": reply}), ("done", {"text": reply})):
            self.wfile.write(("event: %s\ndata: %s\n\n" % (name, json.dumps(data))).encode())
            self.wfile.flush()


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8765
    print("echo brain on http://127.0.0.1:%d (token %r)" % (port, TOKEN))
    ThreadingHTTPServer(("127.0.0.1", port), Brain).serve_forever()
