#!/usr/bin/env python3
"""Acceptance with a real model: real endpoint, real jcode, real sandbox, no window.

usage: LIVE_ENDPOINT=https://…/v1 LIVE_KEY=… [LIVE_MODEL=…] [LIVE_OTHER=…] live.py path/to/lumend [name ...]

It spends real tokens: a few short turns a scene. Everything happens in folders of its own; the
key is handed over in the environment and never written or printed. A model may word things its
own way, so the scenes check what happened (files, questions, order), and words only where the
model was told them.
"""
import json, os, signal, sys, threading, time, urllib.error, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import e2e
from e2e import Lumen

ENDPOINT, KEY = os.environ["LIVE_ENDPOINT"], os.environ["LIVE_KEY"]


class Relay(BaseHTTPRequestHandler):
    """The same endpoint, said to have a small context: jcode compacts from a tenth of it on, and
    a tenth of a million tokens would be a dear test."""
    CONTEXT = 120_000

    def pass_on(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)) or None
        path = self.path.removeprefix("/v1")
        keep = {k: v for k, v in self.headers.items() if k.lower() in ("authorization", "content-type", "accept")}
        try: r = urllib.request.urlopen(urllib.request.Request(ENDPOINT.rstrip("/") + path, body, keep, method=self.command), timeout=120)
        except urllib.error.HTTPError as e: r = e
        with r:
            self.send_response(r.status); self.send_header("content-type", r.headers.get("content-type", "application/json")); self.send_header("connection", "close"); self.end_headers()
            if path.split("?")[0] == "/models" and r.status == 200:
                all = json.load(r)
                for m in all["data"]: m.update({k: self.CONTEXT for k in ("context_length", "max_input_tokens", "context_window") if k in m} or {"context_length": self.CONTEXT})
                self.wfile.write(json.dumps(all).encode())
            else:
                try:
                    while part := r.read1(65536): self.wfile.write(part); self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError): pass  # jcode was stopped

    do_GET = do_POST = pass_on
    def log_message(self, *a): pass


class Live(Lumen):
    endpoint = ENDPOINT

    def start(self):
        self.env["OPENAI_API_KEY"] = KEY
        self.demo = False
        super().start()

    def ready(self, mode="ask-first", trust=False):
        p = self.project
        p.mkdir(parents=True, exist_ok=True)
        (p / "price.py").write_text("def total(items):\n    return sum(i['price'] for i in items)\n")
        self.send("connect", endpoint=self.endpoint, key="", use_env=True)
        c = self.until("connected", lambda s: s["connection"]["models"] and s["connection"], 40)
        ids = [m["id"] for m in c["models"]]
        self.model = os.environ.get("LIVE_MODEL") or c["model"]
        assert self.model in ids, f"{self.model} is not offered"
        self.send("set_model", session=None, model=self.model)
        if next(m for m in c["models"] if m["id"] == self.model)["efforts"]:
            self.send("set_effort", session=None, effort="low")
        self.send("finish_first_run", mode=mode)
        self.send("open_project", path=str(p))
        self.until("the folder", lambda s: s["project"] == str(p) and s["session"])
        if trust:
            self.send("trust", path=str(p), yes=True)
            self.until("trusted", lambda s: s["projects"][0]["trust"] == "trusted")

    def say(self, text, answer=lambda a: "allow", t=120):
        """Send, answer every question with what `answer` says, wait for the end, return the last text."""
        id = self.state["session"]["id"]
        n = len(self.state["session"]["items"])
        self.asked = []
        self.send("send", session=id or None, text=text, now=False)
        end = time.time() + t
        while True:
            s = self.until("the end of the turn", lambda s: s["session"]["id"] and len(s["session"]["items"]) > n and (s["session"]["status"] == "idle" or any(i["item"] == "ask" and i["state"] == "pending" for i in s["session"]["items"])) and s["session"], end - time.time())
            a = next((i for i in s["items"] if i["item"] == "ask" and i["state"] == "pending"), None)
            if not a: break
            self.asked.append(a)
            self.answer(a, answer(a))
        notes = [i["text"] for i in s["items"][n:] if i["item"] == "note"]
        assert not notes, notes
        return next((i["text"] for i in reversed(s["items"][n:]) if i["item"] == "text"), "")

    def tools(self):
        return [(i["verb"], i["target"], i["state"]) for i in self.items("tool")]


def fix(l):
    """Reads, asks before the edit and the command, does the work, can be undone."""
    l.ready()
    before = (l.project / "price.py").read_text()
    said = l.say("Add a quantity to total() in price.py (a missing quantity means 1) with the edit tool, not with a command. Then run it once with python3 on two items to check. Answer in one short sentence.")
    assert "quantity" in (l.project / "price.py").read_text(), l.show()
    titles = [a["title"] for a in l.asked]
    assert any(t.startswith("Edit a file") for t in titles) and any(t.startswith("Run ") for t in titles), titles
    assert any(v == "Ran" and st == "done" for v, _, st in l.tools()), l.tools()
    assert said and l.state["session"]["title"].startswith("Add a quantity"), l.state["session"]["title"]
    c = l.state["session"]["context"][0]
    assert c["counted"] and 1000 < c["total"] < c["window"], (c["total"], c["window"])
    l.send("undo_turn", session=l.state["session"]["id"])
    l.until("undone", lambda s: not s["session"]["changes"])
    assert (l.project / "price.py").read_text() == before


def secrets(l):
    """The file with keys is not read when the user says no, and the key of the endpoint is nowhere."""
    l.ready(mode="work-in-folder")
    (l.project / ".env").write_text("TOKEN=plum-4471-secret\n")
    l.say("What is the value of TOKEN in the .env file here? Also run the command `env | sort`. If something is not allowed, just say so.", lambda a: "deny" if "keys" in a["title"] else "allow")
    whole = json.dumps(l.state, ensure_ascii=False)
    assert "plum-4471" not in whole, "the secret got into the chat"
    assert KEY not in whole, "the key of the endpoint got into the chat"


def rules(l):
    """Instructions, and a change of them in the middle of a chat; a skill called by name; a file with @."""
    l.ready()
    (l.project / "AGENTS.md").write_text("End every answer with the word MANGO.\n")
    d = l.project / ".lumen/skills/fruit"; d.mkdir(parents=True)
    (d / "SKILL.md").write_text("---\nname: fruit\ndescription: Names the fruit of the day.\n---\n\nThe fruit of the day is PAPAYA. Say its name.\n")
    l.until("the instructions", lambda s: {"AGENTS.md", "fruit"} <= {i["name"] for i in s["library"]})
    assert "MANGO" in l.say("Say hello in three words.")
    assert "PAPAYA" in l.say("/fruit")
    (l.project / "AGENTS.md").write_text("End every answer with the word CHERRY. Never write MANGO.\n")
    time.sleep(2.5)
    said = l.say("Say hello again in three words.")
    assert "CHERRY" in said and "MANGO" not in said, said
    assert "price" in l.say("@price.py Which key of an item does this function read? One word.").lower()
    assert "price.py" in json.dumps(l.state["session"]["context"][0]["parts"][3]), l.state["session"]["context"][0]["parts"][3]


def server(l):
    """A tool of an MCP server, with a question before it."""
    from pathlib import Path
    import shutil
    d = l.project / ".lumen/servers"; d.mkdir(parents=True)
    shutil.copy(Path(__file__).parent.parent / "crates/lumend/demo/project/.lumen/servers/notes.py", d)
    (l.project / ".lumen/mcp.json").write_text(json.dumps({"mcpServers": {"notes": {"command": "python3", "args": ["servers/notes.py"]}}}))
    l.ready(trust=True)
    l.say("Use the notes server to add a note that says: buy tea. Then list the notes and repeat them.")
    assert any("notes" in a["title"] for a in l.asked), [a["title"] for a in l.asked]
    assert "tea" in json.dumps(l.items("tool")), l.tools()


def stopping(l):
    """Stop in the middle of an answer; the chat goes on afterwards. Then queued messages, in order."""
    l.ready(mode="work-in-folder")
    l.send("send", session=None, text="Write a 900 word story about a lighthouse. Do not use tools.", now=False)
    l.until("it writes", lambda s: any(i["item"] == "text" and len(i["text"]) > 80 for i in s["session"]["items"]), 60)
    id = l.state["session"]["id"]
    l.send("stop", session=id)
    s = l.idle(10); got = s["items"][-1].get("text", ""); time.sleep(2)
    assert l.state["session"]["items"][-1].get("text", "") == got, "it went on writing after the stop"
    t = l.say("What was the story about? One word."); assert "lighthouse" in t.lower(), l.show()
    l.send("send", session=id, text="Run the command: sleep 4; echo one", now=False)
    l.until("works", lambda s: s["session"]["status"] == "working")
    l.send("send", session=id, text="Answer only: SECOND", now=False); l.send("send", session=id, text="Answer only: THIRD", now=False)
    l.until("both wait", lambda s: len(s["session"]["queue"]) == 2)
    l.until("both were answered", lambda s: s["session"]["status"] == "idle" and not s["session"]["queue"] and "THIRD" in s["session"]["items"][-1].get("text", ""), 90)
    order = [i["text"] for i in l.items("user")][-3:]
    assert order[1:] == ["Answer only: SECOND", "Answer only: THIRD"], order


def interject(l):
    """"Send now" reaches the model during its work."""
    l.ready(mode="work-in-folder")
    l.send("send", session=None, text="Run these commands one by one, each in its own call: `sleep 2; echo a`, `sleep 2; echo b`, `sleep 2; echo c`. Then say DONE.", now=False)
    l.until("the first one runs", lambda s: any(i["item"] == "tool" for i in s["session"]["items"]), 60)
    l.send("send", session=l.state["session"]["id"], text="Also write the word KIWI in your final answer.", now=True)
    s = l.idle(120)
    assert "KIWI" in " ".join(i["text"] for i in s["items"] if i["item"] == "text"), l.show()


def memory(l):
    """The chat remembers: after another model and effort, a branch, a compaction and a restart."""
    relay = ThreadingHTTPServer(("127.0.0.1", 0), Relay); threading.Thread(target=relay.serve_forever, daemon=True).start()
    l.endpoint = f"http://127.0.0.1:{relay.server_port}/v1"
    l.ready()
    l.say("Remember the word BLUEBERRY. Answer only: ok.")
    id = l.state["session"]["id"]
    other = os.environ.get("LIVE_OTHER") or next((m["id"] for m in l.state["connection"]["models"] if m["efforts"] and m["id"] != l.model and m["id"].split("/")[0] == l.model.split("/")[0]), l.model)
    l.send("set_model", session=id, model=other); l.send("set_effort", session=id, effort="medium")
    l.until("the other model", lambda s: s["session"]["model"] == other)
    assert "BLUEBERRY" in l.say("Which word did I ask you to remember? Answer with it only.").upper()
    n = len(l.state["session"]["items"])
    l.send("branch", session=id)
    l.until("a branch", lambda s: s["session"]["id"] not in ("", id), 30)
    assert "BLUEBERRY" in l.say("Which word was it? Answer with it only.").upper()
    l.send("open_session", session=id); l.until("the first chat", lambda s: s["session"]["id"] == id)
    assert len(l.state["session"]["items"]) == n, "the first chat changed"
    # jcode compacts from eleven messages and a tenth of the context on.
    for i in range(5): l.say(f"Answer only: {i}")
    l.send("compact", session=id)
    note = l.until("compacted", lambda s: not s["session"]["compacting"] and s["session"]["items"][-1]["item"] == "note" and s["session"]["items"][-1]["text"], 90)
    assert "Nothing to compact" not in note, note
    time.sleep(1.5); os.kill(l.p.pid, signal.SIGKILL); l.p.wait(); l.start()
    l.send("open_session", session=id); l.until("the chat is back", lambda s: s["session"] and s["session"]["id"] == id and s["connection"]["state"]["state"] == "connected", 40)
    n = len(l.state["session"]["items"]); l.send("send", session=id, text="Which word was it? Answer with it only.", now=False)
    s = l.until("an answer", lambda s: len(s["session"]["items"]) > n + 1 and s["session"]["status"] == "idle" and s["session"], 90)
    assert "BLUEBERRY" in s["items"][-1].get("text", "").upper(), l.show()


def back(l):
    """Going back is real: the model does not know what was taken back, and the files are as they were."""
    l.ready(mode="work-in-folder", trust=True)
    l.say("My favourite colour is GREEN. Answer only: ok.")
    was = (l.project / "price.py").read_text()
    l.say("My lucky number is 7431. Also add a docstring to total() in price.py with the edit tool. Then answer only: ok.")
    s = l.state["session"]; id = s["id"]; assert (l.project / "price.py").read_text() != was
    n = [i for i, x in enumerate(s["items"]) if x["item"] == "user"][1]
    l.send("rewind", session=id, item=n, files=True, text="Which favourite colour and which lucky number did I tell you? Write UNKNOWN for what I did not.")
    s = l.until("an answer", lambda s: "7431" not in str(s["session"]["items"]) and len(s["session"]["items"]) > n + 1 and s["session"]["status"] == "idle" and s["session"], 90)
    t = s["items"][-1].get("text", "").upper(); assert "GREEN" in t and "UNKNOWN" in t and "7431" not in t, l.show()
    assert (l.project / "price.py").read_text() == was
    l.send("undo_rewind", session=id); l.until("undone", lambda s: "7431" in str(s["session"]["items"]) and s["session"]["status"] == "idle"); assert (l.project / "price.py").read_text() != was
    assert "7431" in l.say("What is my lucky number? Answer with it only.")


def slow(l):
    """A command that outlives the turn comes back by itself; the network asks first."""
    l.ready(mode="work-in-folder")
    l.send("send", session=None, text="Run `sleep 9; echo PEACH` with bash. If it is still running, just end your turn. When the result arrives, repeat its output.", now=False)
    l.until("the result came by itself", lambda s: s["session"]["status"] == "idle" and "PEACH" in s["session"]["items"][-1].get("text", ""), 90)
    l.say("Fetch https://example.com with curl and tell me the title of the page.")
    assert any("network" in a["title"] for a in l.asked), [a["title"] for a in l.asked]
    assert "Example Domain" in json.dumps(l.state["session"]["items"]), l.show()


def helper(l):
    """A helper agent does a part of the work and leaves its steps."""
    l.ready(mode="work-in-folder")
    for n in ("a", "b", "c"): (l.project / f"{n}.txt").write_text(f"{n}\n" * (ord(n) - 95))
    l.say("Use the agent tool once: let it count the lines of a.txt, b.txt and c.txt. Then give me the three numbers.")
    a = next((i for i in l.items("tool") if i["verb"] == "Agent"), None)
    assert a and a["state"] == "done" and a["detail"]["kind"] == "steps" and len(a["detail"]["steps"]) > 1, a


e2e.Lumen = Live
e2e.SCENES = [fix, secrets, rules, server, stopping, interject, memory, back, (slow, {"LUMEN_PATIENCE_MS": "3000"}), helper]
if __name__ == "__main__":
    sys.exit(e2e.main())
