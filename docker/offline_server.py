"""Offline translation server used by the Docker image.

It exposes the small part of the LibreTranslate API that subtra needs:
POST /translate {"q": [...], "source": "en", "target": "pb", "engine": "argos"}
  -> {"translatedText": [...]}
and GET /health. Everything runs on a plain CPU. Engines (all English ->
Brazilian Portuguese), from the lightest:
  argos       Argos Translate (default)
  opus-small  Opus-MT en-ROMANCE (Marian, CTranslate2 int8, ~75 MB)
  opus-big    Opus-MT tc-big-en-pt (Marian, CTranslate2 int8, ~230 MB)
  llm         Gemma 3 1B (GGUF 4-bit, llama.cpp), the slowest and experimental
Only one engine is kept in memory: choosing another one unloads the previous.
The server is single threaded on purpose so a low power CPU is never oversubscribed.
"""
import gc
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

MODELS = os.environ.get("MODELS_DIR", "/opt/models")
THREADS = os.cpu_count() or 2


class Argos:
    """Argos Translate engine (installed with its own en->pb package)."""

    def translate(self, texts, target):
        from argostranslate import translate
        return [translate.translate(t, "en", target) for t in texts]


class Marian:
    """Opus-MT (Marian) model converted to CTranslate2 at image build time."""

    def __init__(self, folder, lang_token):
        import ctranslate2
        import sentencepiece as spm
        path = os.path.join(MODELS, folder)
        self.token = lang_token
        self.translator = ctranslate2.Translator(
            path, device="cpu", intra_threads=THREADS, inter_threads=1)
        self.source = spm.SentencePieceProcessor(os.path.join(path, "source.spm"))
        self.target = spm.SentencePieceProcessor(os.path.join(path, "target.spm"))

    def translate(self, texts, target):
        require_brazilian(target)
        batch = [[self.token] + self.source.encode(t, out_type=str) + ["</s>"] for t in texts]
        results = self.translator.translate_batch(batch, beam_size=4, max_decoding_length=256)
        return [self.target.decode(r.hypotheses[0]) for r in results]


class Llm:
    """Tiny instruction-tuned LLM run by llama.cpp (one line per request)."""

    PROMPT = ("Translate this English subtitle to Brazilian Portuguese. "
              "Reply with only the translation, nothing else.\n\n{}")

    def __init__(self):
        from llama_cpp import Llama
        path = os.path.join(MODELS, "gemma-3-1b-it-Q4_K_M.gguf")
        self.model = Llama(model_path=path, n_ctx=1024, n_threads=THREADS, verbose=False)

    def translate(self, texts, target):
        require_brazilian(target)
        out = []
        for text in texts:
            reply = self.model.create_chat_completion(
                messages=[{"role": "user", "content": self.PROMPT.format(text)}],
                temperature=0, max_tokens=256)
            out.append(reply["choices"][0]["message"]["content"].strip())
        return out


def require_brazilian(target):
    """These engines only know Brazilian Portuguese ("pb")."""
    if target != "pb":
        raise ValueError(f"this engine only translates to pt-BR, not '{target}'")


ENGINES = {
    "argos": Argos,
    "opus-small": lambda: Marian("opus-small", ">>pt_br<<"),
    "opus-big": lambda: Marian("opus-big", ">>pob<<"),
    "llm": Llm,
}
current = {"name": None, "engine": None}


def get_engine(name):
    """Return the engine `name`, loading it (and unloading the old one) if needed."""
    if name not in ENGINES:
        raise ValueError(f"unknown engine '{name}', use one of {list(ENGINES)}")
    if current["name"] != name:
        current["engine"] = None
        gc.collect()
        print(f"loading engine {name}", flush=True)
        current["engine"], current["name"] = ENGINES[name](), name
    return current["engine"]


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
        """Translate every text in `q` with the chosen engine, keeping the order."""
        if self.path != "/translate":
            return self._reply(404, {"error": "not found"})
        try:
            length = int(self.headers.get("Content-Length", 0))
            body = json.loads(self.rfile.read(length))
            texts = body["q"] if isinstance(body["q"], list) else [body["q"]]
            engine = get_engine(body.get("engine") or "argos")
            out = engine.translate(texts, body.get("target", "pb"))
        except Exception as error:  # report any bad request or model failure
            return self._reply(400, {"error": str(error)})
        self._reply(200, {"translatedText": out})


if __name__ == "__main__":
    port = int(os.environ.get("OFFLINE_PORT", "5000"))
    print(f"offline translation server on 127.0.0.1:{port}", flush=True)
    HTTPServer(("127.0.0.1", port), Handler).serve_forever()
