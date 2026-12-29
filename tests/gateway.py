"""A small OpenAI-compatible endpoint with a long list of models, for the tests. It answers every
chat with one line and remembers what it was asked."""
import json, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TIERS = ["none", "low", "medium", "high", "xhigh", "max"]


def model(id, tiers=None, **k):
    return {"id": id, "object": "model", "context_length": 1000000, "output_modalities": ["text"], "capabilities": {"tool_calling": True, "effort_tiers": tiers}, **k}


def models():
    out = [model(f"auto/{n}") for n in ("best-coding", "best-fast", "cheap", "coding", "coding:fast", "gemini", "gpt", "kimi", "smart", "vision")]
    for who in ("cc", "claude"):
        for name in ("sonnet-5-6", "opus-5-6", "fable-5-2", "opus-5-5"):
            out += [model(f"{who}/claude-{name}{end}", TIERS) for end in ("", "-low", "-medium", "-high", "-xhigh")]
    out += [model("cx/gpt-6.3-astra", TIERS), model("cx/gpt-6.3-astra-high"), model("no-think/cc/claude-opus-5-6")]
    out += [model("codex/draw", output_modalities=["image"]), model("free/film", capabilities={"tool_calling": False})]
    return out


class Gateway:
    def __init__(self, port=0, list=models, say=None, usage=None):
        self.asked = asked = []

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a): pass
            def do_GET(self):
                self.reply("application/json", json.dumps({"object": "list", "data": list()}))
            def do_POST(self):
                b = json.loads(self.rfile.read(int(self.headers["content-length"])))
                asked.append(b)
                part = lambda d, end=None, u=None: "data: " + json.dumps({"id": "g", "object": "chat.completion.chunk", "model": b["model"], "choices": [{"index": 0, "delta": d, "finish_reason": end}], **({"usage": u} if u else {})}) + "\n\n"
                # A scene's own script: a text, or (tool, arguments) to call one.
                s = say(b) if say else f"{b['model']} at {b.get('reasoning_effort', 'its own')} effort"
                if isinstance(s, str):
                    body = part({"content": s}) + part({}, "stop", usage)
                else:
                    call = {"index": 0, "id": f"call_{len(asked)}", "type": "function", "function": {"name": s[0], "arguments": json.dumps(s[1])}}
                    body = part({"tool_calls": [call]}) + part({}, "tool_calls", usage)
                self.reply("text/event-stream", body + "data: [DONE]\n\n")
            def reply(self, kind, text):
                t = text.encode(); self.send_response(200); self.send_header("content-type", kind); self.send_header("content-length", str(len(t))); self.end_headers(); self.wfile.write(t)
        self.http = ThreadingHTTPServer(("127.0.0.1", port), H)
        self.url = f"http://127.0.0.1:{self.http.server_port}/v1"
        threading.Thread(target=self.http.serve_forever, daemon=True).start()
