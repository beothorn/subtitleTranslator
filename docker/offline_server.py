"""Tiny offline translation server used by the Docker image.

It exposes the small part of the LibreTranslate API that subtra needs:
POST /translate {"q": [...], "source": "en", "target": "pt"}
  -> {"translatedText": [...]}
and GET /health. Translation is done by Argos Translate (CTranslate2), which
runs on a plain CPU. The server is single threaded on purpose: requests are
served one at a time so a low power CPU is never oversubscribed.
"""
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

from argostranslate import translate


class Handler(BaseHTTPRequestHandler):
    """Handles /translate and /health."""

    def _reply(self, status, payload):
        """Send `payload` as a JSON reply with the given HTTP status."""
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        """Health check used by the entrypoint to know the server is ready."""
        if self.path == "/health":
            return self._reply(200, {"status": "ok"})
        self._reply(404, {"error": "not found"})

    def do_POST(self):
        """Translate every text in `q`, keeping the same order."""
        if self.path != "/translate":
            return self._reply(404, {"error": "not found"})
        try:
            length = int(self.headers.get("Content-Length", 0))
            body = json.loads(self.rfile.read(length))
            texts = body["q"] if isinstance(body["q"], list) else [body["q"]]
            source, target = body.get("source", "en"), body.get("target", "pb")
            out = [translate.translate(t, source, target) for t in texts]
        except Exception as error:  # report any bad request or model failure
            return self._reply(400, {"error": str(error)})
        self._reply(200, {"translatedText": out})


if __name__ == "__main__":
    port = int(os.environ.get("OFFLINE_PORT", "5000"))
    print(f"offline translation server on 127.0.0.1:{port}", flush=True)
    HTTPServer(("127.0.0.1", port), Handler).serve_forever()
