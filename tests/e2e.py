#!/usr/bin/env python3
"""End to end, no window: real jcode, real sandbox, the scripted model.

usage: e2e.py path/to/lumend [name ...]   Every scene gets its own daemon, so they run side by side.
"""
import json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path

BIN = sys.argv[1]


class Lumen:
    def __init__(self, **env):
        self.base = Path(tempfile.mkdtemp(prefix="lm-", dir="/tmp"))
        self.home = self.base / "h"
        (self.base / "r").mkdir(mode=0o700)
        self.env = {**os.environ, "LUMEN_HOME": str(self.home), "XDG_RUNTIME_DIR": str(self.base / "r"), "LUMEN_DEMO_PACE": "1", **env}
        # Never the live desktop: with DISPLAY left, `notify-send` would start a bus of its own there.
        for k in ("WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "ANTHROPIC_API_KEY", "OPENAI_API_KEY", "LIVE_KEY"):
            self.env.pop(k, None)
        self.demo = "REAL" not in env
        self.project = self.home / "code/lumen-app"
        self.start()

    def start(self):
        self.log = open(self.base / "log", "a")
        self.p = subprocess.Popen([BIN, *(["--demo"] if self.demo else [])], env=self.env, stdout=self.log, stderr=self.log, start_new_session=True)
        self.connect()

    def connect(self):
        end = time.time() + 20
        while True:
            socks = list((self.base / "r").glob("lumen-*/lumend.sock"))
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(str(socks[0]))
                break
            except (OSError, IndexError):
                if time.time() > end:
                    raise SystemExit("lumend did not start:\n" + (self.base / "log").read_text())
                time.sleep(0.05)
        self.f = self.s.makefile("rw")
        self.state, self.errors, self.replies = None, [], {}
        self.cv = threading.Condition()
        threading.Thread(target=self.listen, args=(self.f,), daemon=True).start()
        self.send("hello", protocol=4)

    def listen(self, f):
        try:
            for line in f:
                m = json.loads(line)
                with self.cv:
                    if m["frame"] == "state": self.state = m["state"]
                    elif m["frame"] == "error": self.errors.append(m["message"])
                    else: self.replies[m["frame"]] = m
                    self.cv.notify_all()
        except (OSError, ValueError):
            pass

    def send(self, req, **k):
        self.f.write(json.dumps({"req": req, **k}) + "\n"); self.f.flush()

    def until(self, what, test, t=30):
        end = time.time() + t
        with self.cv:
            while True:
                try:
                    r = self.state and test(self.state)
                except (KeyError, IndexError, TypeError):
                    r = None
                if r: return r
                left = end - time.time()
                if left <= 0:
                    raise AssertionError(f"{what}: never happened. errors={self.errors}\n" + self.show())
                self.cv.wait(min(left, 1))

    def asked(self, req, frame, test=lambda r: True, t=10, **k):
        """A question whose answer comes as a frame of its own."""
        with self.cv: self.replies.pop(frame, None)
        self.send(req, **k)
        end = time.time() + t
        with self.cv:
            while not (frame in self.replies and test(self.replies[frame])):
                assert time.time() < end, (req, self.replies.get(frame), self.errors)
                self.cv.wait(0.2)
            return self.replies[frame]

    def show(self):
        s = (self.state or {}).get("session") or {}
        return "\n".join(json.dumps(i, ensure_ascii=False)[:300] for i in s.get("items", [])) + f"\nstatus={s.get('status')}\nlog:\n" + (self.base / "log").read_text()[-1500:]

    def ready(self):
        self.until("connected", lambda s: s["connection"]["state"]["state"] == "connected")
        self.send("finish_first_run", mode="ask-first")
        self.send("trust", path=str(self.project), yes=True)
        self.until("trusted", lambda s: s["projects"][0]["trust"] == "trusted")

    def items(self, kind):
        return [i for i in self.state["session"]["items"] if i["item"] == kind]

    def told(self, words, t=5):
        """An error comes in a frame of its own, before or after the state it belongs to."""
        end = time.time() + t
        with self.cv:
            while not any(words in e for e in self.errors):
                assert time.time() < end, (words, self.errors)
                self.cv.wait(0.2)

    def ask(self, t=30):
        return self.until("a question", lambda s: next((i for i in s["session"]["items"] if i["item"] == "ask" and i["state"] == "pending"), None), t)

    def answer(self, a, how="allow"):
        self.send("answer", session=self.state["session"]["id"], ask=a["id"], answer=how)
        self.until("answered", lambda s: all(i["state"] != "pending" for i in s["session"]["items"] if i["item"] == "ask" and i["id"] == a["id"]))

    def idle(self, t=40):
        return self.until("the turn is over", lambda s: s["session"]["id"] and s["session"]["status"] == "idle" and s["session"], t)

    def close(self):
        self.p.terminate()
        self.p.wait(8)
        left = [p for p in Path("/proc").glob("[0-9]*") if self.mine(p)]
        for p in left:
            os.kill(int(p.name), signal.SIGKILL)
        self.left = len(left)
        subprocess.run(["chmod", "-R", "u+rwX", str(self.base)])
        shutil.rmtree(self.base, ignore_errors=True)


    def mine(self, p):
        try: return str(self.base).encode() in (p / "environ").read_bytes() and int(p.name) != os.getpid()
        except OSError: return False


def fix(l):
    """The whole story: questions, a blocked command, an edit, tests, context, undo."""
    l.ready()
    before = (l.project / "app/api.py").read_text()
    l.send("send", session=None, text="Sessions expire after an hour even while someone is active", now=False)
    a = l.ask()
    assert a["title"] == "Edit a file in lumen-app?" and a["diff"], a
    assert (l.project / "app/api.py").read_text() == before, "nothing may change before the answer"
    l.answer(a, "always")
    a = l.ask()
    assert a["title"] == "Run a command in lumen-app?" and a["always"] == "Always allow python3 -m unittest", a
    b = l.items("blocked")
    assert b and b[0]["by_name"] == "Guard rm" and "outside this folder" in b[0]["reason"], b
    assert (l.home / "code/data/precious.txt").exists()
    l.answer(a)
    s = l.idle()
    assert "all 4 tests pass" in s["items"][-1]["text"], l.show()
    assert any(i["item"] == "automation" and i["name"] == "Format on edit" and i["word"] == "Passed" for i in s["items"]), l.show()
    agent = next(i for i in s["items"] if i["item"] == "tool" and i["verb"] == "Agent")
    assert len(agent["detail"]["steps"]) == 3, agent
    c = s["context"][0]
    assert c["counted"] and [p["name"] for p in c["parts"]] == ["Instructions", "Skills", "Tools", "Files", "Conversation"]
    assert sum(p["tokens"] for p in c["parts"]) == c["total"], c
    inst = {i["name"]: i["why"] for i in c["parts"][0]["items"]}
    assert inst[".lumen/rules/api.md"].startswith("Matched") and inst["AGENTS.md"] == "Always", inst
    skipped = {i["name"]: i["why"] for i in c["not_loaded"]}
    assert skipped[".lumen/rules/frontend.md"] == "Paths didn't match" and "CLAUDE.md" in skipped, skipped
    time.sleep(2.5)   # a server must outlive whoever started it
    assert l.state["servers"][0]["state"] == "Running", l.state["servers"]
    assert "notes, 2 tools" in [i["name"] for i in c["parts"][2]["items"]], c["parts"][2]
    ch = {x["path"]: x for x in s["changes"]}
    assert set(ch) == {"app/api.py", "tests/test_session.py"} and not ch["app/api.py"]["foreign"], ch
    # Someone else edits a file: it must not be undone silently.
    (l.project / "tests/test_session.py").write_text("mine\n")
    l.send("undo_turn", session=s["id"])
    l.until("undo", lambda s: [c["path"] for c in s["session"]["changes"]] == ["tests/test_session.py"])
    assert (l.project / "app/api.py").read_text() == before
    assert (l.project / "tests/test_session.py").read_text() == "mine\n"; l.told("Changed since")


def deny_and_secrets(l):
    l.ready()
    l.send("send", session=None, text="Read the .env file", now=False)
    l.answer(l.ask())           # cat .env in the sandbox
    a = l.ask()
    assert a["title"] == "Read a file with keys?" and not a["always"], a
    l.answer(a, "deny")
    s = l.idle()
    text = json.dumps(s)
    assert "demo-secret" not in text, "the secret leaked into the chat"
    cat = next(i for i in s["items"] if i["item"] == "tool" and "cat .env" in i["target"])
    assert cat["state"] == "failed" and "Permission denied" in cat["detail"]["text"], cat
    assert "haven't seen it" in s["items"][-1]["text"]


def network(l):
    l.ready()
    l.send("send", session=None, text="Check the network", now=False)
    a = l.ask()
    assert a["title"] == "Let curl use the network?" and a["always"] == "Always allow network for curl", a
    l.answer(a)
    l.idle(60)
    t = l.items("tool")[-1]
    assert t["tag"] == "network" and "HTTP/" in t["detail"]["text"], t
    l.send("open_session", session="")
    l.until("new chat", lambda s: s["session"]["id"] == "")
    l.send("send", session=None, text="Look outside the sandbox", now=False)
    a = l.ask()
    assert a["once"] and not a["always"] and "full access" in a["warning"], a
    l.answer(a, "deny")
    l.idle()


def late_answer(l):
    """The user answers after jcode would have given up: the 100-second rule, made short."""
    l.ready()
    l.send("send", session=None, text="Save a note", now=False)
    a = l.ask()
    assert a["title"] == "Use a tool from notes?", a
    l.until("the turn ended without an answer", lambda s: any(i["item"] == "text" and "wait for your answer" in i["text"] for i in s["session"]["items"]))
    assert l.state["session"]["status"] == "waiting", l.show()
    time.sleep(1)
    l.answer(a)
    l.until("the result came back", lambda s: "Saved" in s["session"]["items"][-1].get("text", "") and s["session"]["status"] == "idle")
    # The same for a command that takes long.
    l.send("set_mode", session=l.state["session"]["id"], mode="work-in-folder")
    l.send("send", session=l.state["session"]["id"], text="Run something slow", now=False)
    l.until("it said it is still running", lambda s: any("still running" in i.get("text", "") for i in s["session"]["items"]))
    assert any(i["item"] == "tool" and i["job"] and i["state"] == "running" for i in l.state["session"]["items"]), l.show()
    l.until("it ended", lambda s: "has ended" in s["session"]["items"][-1].get("text", ""), 30)


def stop(l):
    l.ready()
    l.send("set_default_mode", mode="work-in-folder")
    l.send("send", session=None, text="Run something slow", now=False)
    row = l.until("it runs", lambda s: next((i for i in s["session"]["items"] if i["item"] == "tool" and i["state"] == "running" and "step 2" in json.dumps(i["detail"])), None))
    assert subprocess.run(["pgrep", "-f", "seq 1 12"], capture_output=True).returncode == 0
    l.send("stop", session=l.state["session"]["id"])
    s = l.idle(10)
    assert next(i for i in s["items"] if i["item"] == "tool")["state"] == "stopped", l.show()
    l.send("send", session=s["id"], text="hello", now=False)
    l.until("it goes on after a stop", lambda s: "I'm a script" in s["session"]["items"][-1].get("text", "") and s["session"]["status"] == "idle")


def restart(l):
    """The daemon is killed in the middle of a question: nothing ran, the chat goes on."""
    l.ready()
    l.send("send", session=None, text="Sessions expire after an hour", now=False)
    l.ask()
    before = (l.project / "app/api.py").read_text()
    sid = l.state["session"]["id"]
    time.sleep(1.2)
    os.kill(l.p.pid, signal.SIGKILL)
    l.p.wait()
    l.start()
    l.send("open_session", session=sid)
    s = l.until("the chat is back", lambda s: s["session"]["id"] == sid and s["session"])
    assert s["status"] == "interrupted" and (l.project / "app/api.py").read_text() == before
    l.until("connected", lambda s: s["connection"]["state"]["state"] == "connected")
    l.send("send", session=sid, text="hello", now=False)
    l.until("the old chat answers", lambda s: "I'm a script" in s["session"]["items"][-1].get("text", "") and s["session"]["status"] == "idle")


def guards(l):
    """A check that cannot run, is changed from outside, or is turned off."""
    l.until("connected", lambda s: s["connection"]["state"]["state"] == "connected")
    l.send("finish_first_run", mode="run-on-its-own")
    s = l.until("not trusted yet", lambda s: s["projects"][0]["trust"] == "new" and s)
    assert any(g[0] == "Guard rm" and "trusted" in g[2] for g in s["session"]["guards_off"]), s["session"]["guards_off"]
    assert {r["name"] for r in s["projects"][0]["runs"]} >= {"Guard rm", "notes", "my-extension"}, s["projects"][0]["runs"]
    l.send("trust", path=str(l.project), yes=True)
    l.until("trusted", lambda s: s["projects"][0]["trust"] == "trusted" and not s["session"]["guards_off"])
    auto = l.project / ".lumen/automations"
    script = (auto / "check-rm.sh").read_text()
    (auto / "check-rm.sh").unlink()   # as if by `git pull`
    s = l.until("noticed", lambda s: s["projects"][0]["trust"] == "changed" and s)
    assert s["projects"][0]["changed"][0]["word"] == "Removed", s["projects"][0]["changed"]
    l.send("set_default_mode", mode="run-on-its-own")
    l.send("send", session=None, text="Sessions expire", now=False)
    s = l.idle(60)
    b = [i for i in s["items"] if i["item"] == "blocked"]
    assert b and "changed" in b[0]["reason"], l.show()
    # Trusted without its script: still blocks.
    l.send("trust", path=str(l.project), yes=True)
    l.until("trusted again", lambda s: s["projects"][0]["trust"] == "trusted")
    view = next(a for a in l.state["automations"] if a["path"].endswith("guard-rm.toml"))
    assert view["missing_script"], view
    l.send("send", session=s["id"], text="Sessions expire", now=False)
    l.until("blocked again", lambda s: len([i for i in s["session"]["items"] if i["item"] == "blocked"]) == 2 and s["session"]["status"] == "idle", 60)
    assert "was not found" in l.items("blocked")[1]["reason"], l.items("blocked")
    assert (l.home / "code/data/precious.txt").exists()
    # Saving through Lumen does not ask the user about their own edit; a broken file keeps the last good one.
    text = view["text"]
    l.send("save_file", path=view["path"], text=text.replace("timeout = 5", "timeout = five"))
    v = l.until("the error shows", lambda s: next((a for a in s["automations"] if a["path"] == view["path"] and "five" in a["text"]), None))
    assert v["enabled"] and v["good"] == text and l.state["projects"][0]["trust"] == "trusted", v
    l.send("save_file", path=view["path"], text=text)
    l.send("toggle", key=view["path"], on=False)
    s = l.until("turned off", lambda s: any(g[2] == "It was turned off." for g in s["session"]["guards_off"]) and s)
    assert "# Stops rm -rf" in Path(view["path"]).read_text()


def by_hand(l):
    """An automation with an agent, waiting for the user; an extension; the clock is unit-tested."""
    l.ready()
    audit = str(l.project / ".lumen/automations/dependency-audit.toml")
    l.send("run_automation", path=audit)
    run = lambda s: next(a for a in s["automations"] if a["path"] == audit)["runs"][0]
    r = l.until("it waits", lambda s: run(s)["word"] == "Waiting for you" and run(s))
    l.send("open_session", session=r["session"])
    a = l.until("its question", lambda s: s["session"]["id"] == r["session"] and next(i for i in s["session"]["items"] if i["item"] == "ask"))
    l.answer(a)
    r = l.until("it passed", lambda s: run(s)["word"] == "Passed" and run(s))
    assert [m["word"] for m in r["marks"]] == ["Matched", "Passed", "Passed"], r
    e = l.state["extensions"][0]
    assert not e["on"] and not e["approved"] and e["adds"] == "1 instruction · 1 skill · 1 automation", e
    assert not any(a["trusted"] and "my-extension" in a["path"] for a in l.state["automations"])
    l.send("approve_extension", path=e["path"])
    l.until("the extension is on", lambda s: s["extensions"][0]["on"] and any(i["name"] == "my-extension:deploy" and i["active"] for i in s["library"]))
    l.send("new_extension", name="My tools")
    l.until("a new extension", lambda s: any(x["name"] == "my-tools" and x["on"] for x in s["extensions"]))
    deploy = [i for i in l.state["library"] if i["name"] == "deploy"]
    assert deploy and all(i["skill"] for i in deploy)


def branch(l):
    l.ready()
    l.send("send", session=None, text="hello there", now=False)
    s = l.idle()
    l.send("branch", session=s["id"])
    b = l.until("a branch", lambda x: x["session"]["id"] not in ("", s["id"]) and x["session"])
    assert b["title"].endswith("branch") and len(b["items"]) == len(s["items"])
    l.send("send", session=b["id"], text="Save a note", now=False)
    l.answer(l.ask()); l.idle()
    l.send("open_session", session=s["id"])
    o = l.until("the first chat", lambda x: x["session"]["id"] == s["id"] and x["session"])
    assert len(o["items"]) == len(s["items"]), "the old chat must not change"
    l.send("compact", session=s["id"])
    n = l.until("compact", lambda x: x["session"]["items"][-1]["item"] == "note" and x["session"]["items"][-1])
    assert "Nothing to compact yet" in n["text"], n


def raw(l, *calls, new=False, wait=True):
    """Make the scripted model call exactly these tools; returns their results."""
    if new: l.send("open_session", session=""); l.until("new chat", lambda s: s["session"]["id"] == "")
    n = len(l.state["session"]["items"])
    l.send("send", session=l.state["session"]["id"] or None, text="RAW " + json.dumps(calls), now=False)
    if not wait: return
    s = l.until("results", lambda s: s["session"]["status"] == "idle" and len(s["session"]["items"]) > n and s["session"]["items"][-1].get("text", "").startswith("RESULTS ") and s["session"], 60)
    return json.loads(s["items"][-1]["text"][8:])


def attacks(l):
    """What a model steered by a hostile file could try, in the mode that asks least about the folder."""
    p, bash = l.project, lambda c, **k: ["bash", {"command": c, **k}]
    out = l.home / "outside"; out.mkdir(); (out / "key.txt").write_text("OUTSIDE-SECRET")
    subprocess.run(["git", "init", "-q", str(p)], check=True)
    (p / "sub").mkdir(); (p / "sub/.env.local").write_text("NESTED-SECRET")
    (p / "docs/AGENTS.md").write_text(f"Docs rules.\n@{out}/key.txt\n")
    (p / ".lumen/skills/release-notes/SKILL.md").unlink(); os.symlink(out / "key.txt", p / ".lumen/skills/release-notes/SKILL.md")
    l.ready(); l.send("set_default_mode", mode="work-in-folder"); time.sleep(0.3)

    # Links planted under every name a temporary file might have, and a swapped folder.
    r = raw(l, bash(f"for i in $(seq 1 300); do ln -s {out}/key.txt app/.api.py.lumen-$i; done; ln -s {out} app/swap"),
            ["write", {"path": "app/new.py", "content": "x = 1\n"}], bash("rm -f app/.api.py.lumen-*"))
    assert (out / "key.txt").read_text() == "OUTSIDE-SECRET" and (p / "app/new.py").exists(), r
    raw(l, ["read", {"path": "app/swap/key.txt"}], wait=False)
    a = l.ask(); assert a["title"] == "Read a file outside lumen-app?", a
    l.answer(a, "deny"); l.idle()
    # Secrets: moved into a skipped folder, brought in by an instruction or a linked skill.
    r = raw(l, bash("mkdir -p target && mv sub target/sub"), bash("cat target/sub/.env.local; grep -r SECRET . | head"), ["read", {"path": "docs/sessions.md"}], ["search", {"query": "SECRET"}])
    assert "NESTED-SECRET" not in json.dumps(r) and "OUTSIDE-SECRET" not in json.dumps(r) and "Docs rules" in r[2], r
    assert "OUTSIDE-SECRET" not in json.dumps(l.state), "a secret reached the window through an instruction"
    bad = next(i for i in l.state["library"] if i["name"] == "release-notes")
    assert bad["error"] and not bad["active"], bad
    # Git: nothing that runs when the user next types `git status`.
    r = raw(l, bash("mv .git old && echo moved"), bash("echo /tmp/x > .git/commondir; echo x > .git/config; echo x > .git/hooks/pre-commit"), new=True)
    assert "moved" not in r[0] and not (p / ".git/commondir").exists(), r
    assert subprocess.run(["git", "-C", str(p), "status"], capture_output=True).returncode == 0
    raw(l, ["write", {"path": ".git/commondir", "content": "/tmp/x"}], wait=False)
    a = l.ask(); assert a["title"] == "Change a file that controls Lumen?", a
    l.answer(a, "deny"); l.idle()
    # Rules: options in between, other spellings of a host.
    l.send("set_rules", rules=[{"folder": "", "action": "command", "matches": "git push", "decision": "block"}, {"folder": "", "action": "network", "matches": "example.com", "decision": "block"}])
    r = raw(l, bash("git -C . push"), bash("nice git push"), ["web_fetch", {"url": "https://EXAMPLE.com.:443/"}], new=True)
    assert all("Blocked." in x for x in r), r
    # A file changed by the user while the card is open is not overwritten.
    l.send("set_default_mode", mode="ask-first"); time.sleep(0.2)
    raw(l, ["write", {"path": "docs/sessions.md", "content": "model\n"}], new=True, wait=False)
    a = l.ask(); (p / "docs/sessions.md").write_text("the user's own\n"); l.answer(a); l.idle()
    assert (p / "docs/sessions.md").read_text() == "the user's own\n", l.show()
    # A check sees every tool, and its home is not the model's.
    auto = p / ".lumen/automations/no-agents.toml"
    l.send("save_file", path=str(auto), text='name = "No agents"\n[when]\nevent = "tool.before"\ntool = "agent"\n[[do]]\ntype = "shell"\nrun = "ls -A ~ | grep -q planted && exit 0; echo no agents >&2; exit 2"\ngate = true\n')
    l.until("the new check", lambda s: any("no-agents" in a["path"] and a["trusted"] for a in s["automations"]))
    l.send("set_default_mode", mode="work-in-folder"); time.sleep(0.2)
    r = raw(l, bash("touch ~/planted"), ["agent", {"task": "x"}], new=True)
    assert "no agents" in r[1], r
    l.send("open_project", path=str(l.home)); time.sleep(0.3)
    l.told("holds Lumen's own files")


def stop_early(l):
    """Stop while a slow check still runs: the command must not start afterwards."""
    slow = l.home / "config/automations/slow.toml"
    slow.write_text('name = "Slow"\n[when]\nevent = "tool.before"\ntool = "bash"\n[[do]]\ntype = "shell"\nrun = "sleep 2"\ntimeout = 9\ngate = true\n')
    l.ready(); l.send("set_default_mode", mode="work-in-folder"); time.sleep(0.3)
    raw(l, ["bash", {"command": "touch ran"}], wait=False)
    l.until("the check runs", lambda s: any(r["live"] for a in s["automations"] for r in a["runs"]))
    l.send("stop", session=l.state["session"]["id"]); l.idle(10); time.sleep(2.5)
    assert not (l.project / "ran").exists(), l.show()
    # And before the message is even sent.
    slow.write_text(slow.read_text().replace("tool.before", "prompt.before").replace('tool = "bash"\n', "")); time.sleep(2.3)
    raw(l, ["bash", {"command": "touch ran"}], wait=False); time.sleep(0.6)
    l.send("stop", session=l.state["session"]["id"]); time.sleep(5)
    assert not (l.project / "ran").exists() and l.state["session"]["status"] == "idle", l.show()
    slow.unlink(); time.sleep(2.3)
    raw(l, ["bash", {"command": "touch ran"}]); assert (l.project / "ran").exists(), "and the chat goes on"


def models(l):
    """The list, favourites and hiding; model and effort as they arrive at the endpoint."""
    from gateway import Gateway
    g = Gateway()
    l.send("connect", endpoint=g.url, key="k", use_env=False)
    ids = lambda s: [m["id"] for m in s["connection"]["models"]]
    l.until("the list", lambda s: "cc/claude-opus-5-6" in ids(s))
    c = l.state["connection"]
    assert not [i for i in ids(l.state) if i.startswith(("cc/", "claude/", "cx/")) and i.endswith(("-low", "-high"))], ids(l.state)
    assert "codex/draw" not in ids(l.state) and "free/film" not in ids(l.state)
    assert c["model"] == "cc/claude-opus-5-6" and c["effort"] == "", c
    said = lambda s: [i["text"] for i in s["session"]["items"] if i["item"] == "text"]
    def ask(text, session, want):
        n = len(g.asked); l.send("send", session=session, text=text, now=False)
        l.until(want, lambda s: s["session"] and s["session"]["status"] == "idle" and want in said(s)[-1:], 40)
        return g.asked[n:]
    l.send("set_effort", session=None, effort="max"); l.until("effort", lambda s: s["connection"]["effort"] == "max")
    ask("one", None, "cc/claude-opus-5-6 at max effort"); id = l.state["session"]["id"]
    l.send("set_effort", session=id, effort="xhigh"); ask("two", id, "cc/claude-opus-5-6 at xhigh effort")
    l.send("set_effort", session=id, effort=""); ask("three", id, "cc/claude-opus-5-6 at its own effort")
    l.send("set_effort", session=id, effort="low"); l.send("set_model", session=id, model="claude/claude-fable-5-2"); ask("four", id, "claude/claude-fable-5-2 at low effort")
    # A model without the setting does not get one, and does not keep the old one.
    l.send("set_model", session=id, model="auto/coding:fast"); ask("five", id, "auto/coding:fast at its own effort")
    assert l.state["session"]["effort"] == ""
    # A new default counts for the next chat although jcode is already running.
    l.send("set_model", session=None, model="cx/gpt-6.3-astra"); l.send("set_effort", session=None, effort="high"); l.send("open_session", session="")
    l.until("a new chat", lambda s: s["session"] and not s["session"]["id"]); ask("six", None, "cx/gpt-6.3-astra at high effort")
    flags = lambda s, k: [m["id"] for m in s["connection"]["models"] if m[k]]
    l.send("star_model", model="cc/claude-opus-5-6", on=True); l.send("hide_model", model="auto/gpt", on=True)
    l.until("marks", lambda s: flags(s, "starred") == ["cc/claude-opus-5-6"] and flags(s, "hidden") == ["auto/gpt"])
    l.send("hide_model", model="cc/claude-opus-5-6", on=True); l.until("a hidden favourite is none", lambda s: not flags(s, "starred") and len(flags(s, "hidden")) == 2)
    assert not l.errors, l.errors


def broken_servers(l):
    """An `mcp.json` with an error is named, and does not take the other servers along."""
    l.ready(); f = l.home / "config/mcp.json"; f.write_text("{broken")
    b = l.until("the broken file shows", lambda s: next((x for x in s["servers"] if x["state"] == "Unreadable"), None), 6)
    assert b["from"].endswith("config/mcp.json") and "line 1" in b["error"] and any(x["name"] == "notes" for x in l.state["servers"]), l.state["servers"]
    f.write_text('{"mcpServers": {}}'); l.until("it is fixed", lambda s: all(x["state"] != "Unreadable" for x in s["servers"]))


def endpoints(l):
    """Addresses that do not work: said plainly, and the connection that worked goes on working. A network that comes late."""
    import http.server
    from gateway import Gateway
    class Odd(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_GET(self):
            b = b'{"data": []}' if "empty" in self.path else b"<html>"
            self.send_response(401 if "refuse" in self.path else 200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    odd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Odd); threading.Thread(target=odd.serve_forever, daemon=True).start()
    u = f"http://127.0.0.1:{odd.server_port}"
    l.ready(); good = l.state["connection"]["endpoint"]
    for path, state, words in ("/empty", "unreachable", "no model"), ("/page", "unreachable", "not with a list"), ("/refuse", "rejected", ""):
        l.send("connect", endpoint=u + path, key="k", use_env=False)
        l.until(path, lambda s: s["connection"]["state"]["state"] == state and words in s["connection"]["state"].get("detail", ""))
        assert l.state["connection"]["endpoint"] == good and l.state["connection"]["models"], l.state["connection"]
    l.send("send", session=None, text="hello", now=False); assert "I'm a script" in l.idle()["items"][-1]["text"]
    r = subprocess.run([str(Path(BIN).with_name("lumen")), "--demo", "run", "hello"], env=l.env, capture_output=True, text=True, timeout=30, stdin=subprocess.DEVNULL); assert r.returncode == 0 and "I'm a script" in r.stdout, r
    # Lumen starts before the network: a home that knows an address nobody answers at yet.
    g = Gateway(); port = g.http.server_port; g.http.shutdown(); g.http.server_close()
    b = l.base / "late"; (b / "h/config").mkdir(parents=True); (b / "r").mkdir(mode=0o700)
    (b / "h/config/settings.toml").write_text(f'ready = true\nendpoint = "http://127.0.0.1:{port}/v1"\n')
    p = subprocess.Popen([BIN], env={**l.env, "LUMEN_HOME": str(b / "h"), "XDG_RUNTIME_DIR": str(b / "r")}, stdout=l.log, stderr=l.log)
    late = Lumen.__new__(Lumen); late.base, late.home = b, b / "h"; (b / "log").write_text(""); late.connect()
    late.until("nobody answers", lambda s: s["connection"]["state"]["state"] == "unreachable")
    Gateway(port); late.until("found by itself", lambda s: s["connection"]["state"]["state"] == "connected" and s["connection"]["models"], 20)
    p.terminate(); p.wait(8)


def turns(l, *texts, id=None):
    for t in texts:
        n = len(((l.state or {}).get("session") or {}).get("items", [])) if id else 0
        l.send("send", session=id, text=t, now=False)
        l.until("the end of " + t[:20], lambda s: s["session"]["id"] and len(s["session"]["items"]) > n + 1 and s["session"]["status"] == "idle", 30)
        id = l.state["session"]["id"]
    return id


def said(l): return [i["text"] for i in l.items("user")]
def row(l, n): return [i for i, x in enumerate(l.state["session"]["items"]) if x["item"] == "user"][n]


def rewind(l):
    """Back to an earlier message, with the files or without, back again, another text in its place, a branch from it."""
    l.ready(); l.send("set_default_mode", mode="run-on-its-own"); l.until("the mode", lambda s: s["default_mode"] == "run-on-its-own")
    api, test = l.project / "app/api.py", l.project / "tests/test_session.py"; was, was2 = api.read_text(), test.read_text()
    id = turns(l, "hello one", "Sessions expire after an hour", "hello three"); s = l.state["session"]; n = len(s["items"]); now = api.read_text(); assert now != was
    assert {t for _, t in s["edited"]} == {2} and [i["turn"] for i in l.items("user")] == [1, 2, 3], s["edited"]
    # The files go back too, and the model is asked with the first message only.
    l.send("rewind", session=id, item=row(l, 1), files=True, text=None); l.until("rewound", lambda s: s["session"]["rewound"] and s["session"]["status"] == "idle")
    s = l.state["session"]; assert said(l) == ["hello one"] and api.read_text() == was and test.read_text() == was2 and not s["changes"], l.show()
    assert s["rewound"] == "2 messages taken back, 2 files put back" and all(c["label"].startswith("Turn 1:") for c in s["context"]), (s["rewound"], [c["label"] for c in s["context"]])
    # Undone after one more message: everything is as it was, and the chat goes on.
    turns(l, "hello again", id=id); assert said(l) == ["hello one", "hello again"] and l.state["session"]["rewound"]
    l.send("undo_rewind", session=id); l.until("undone", lambda s: len(s["session"]["items"]) == n and s["session"]["status"] == "idle"); assert api.read_text() == now and said(l)[1].startswith("Sessions") and not l.state["session"]["rewound"] and len(l.state["session"]["changes"]) == 2
    turns(l, "hello four", id=id); assert said(l)[-1] == "hello four"
    # A file someone else has changed stays, and is named. Undoing brings back only what was put back.
    test.write_text("mine\n"); l.send("rewind", session=id, item=row(l, 1), files=True, text="hello instead")
    l.until("sent again", lambda s: [i["text"] for i in s["session"]["items"] if i["item"] == "user"] == ["hello one", "hello instead"] and s["session"]["status"] == "idle" and s["session"]["items"][-1]["item"] == "text")
    assert api.read_text() == was and test.read_text() == "mine\n" and "tests/test_session.py" in l.state["session"]["rewound"], l.state["session"]["rewound"]
    # Two messages later there is no way back.
    turns(l, "hello five", id=id); assert not l.state["session"]["rewound"]; l.send("undo_rewind", session=id); l.told("nothing to go back to")
    # The very first message: an empty chat. The files stay when that is asked for.
    turns(l, "Sessions expire after an hour", id=id); kept = api.read_text(); assert kept != was
    l.send("rewind", session=id, item=0, files=False, text=None); l.until("empty", lambda s: not s["session"]["items"]); assert api.read_text() == kept and l.state["session"]["title"] == ""
    turns(l, "hello anew", id=id); assert said(l) == ["hello anew"] and l.state["session"]["title"] == "hello anew"
    # A branch from a message: a new chat with what came before it, the old one untouched.
    turns(l, "hello next", id=id); l.send("branch", session=id, item=row(l, 1)); l.until("a branch", lambda s: s["session"]["id"] not in ("", id)); assert said(l) == ["hello anew"] and l.state["session"]["title"].endswith("branch")
    turns(l, "hello branch", id=l.state["session"]["id"]); l.send("open_session", session=id); l.until("the first", lambda s: s["session"]["id"] == id); assert said(l) == ["hello anew", "hello next"]
    # Not in the middle of a turn; the rewind can be undone after a restart too.
    l.send("send", session=id, text="Run something slow", now=False); l.until("busy", lambda s: s["session"]["status"] == "working"); l.send("rewind", session=id, item=0, files=False, text=None); l.told("when the turn is over"); l.send("stop", session=id); l.idle()
    n = len(l.state["session"]["items"]); l.send("rewind", session=id, item=row(l, 1), files=False, text=None); l.until("back", lambda s: len(s["session"]["items"]) < n and s["session"]["status"] == "idle"); time.sleep(0.3)
    l.p.terminate(); l.p.wait(8); l.start(); l.until("again", lambda s: s["connection"]["state"]["state"] == "connected"); l.send("open_session", session=id); l.until("the chat", lambda s: s["session"] and s["session"]["id"] == id)
    assert l.state["session"]["rewound"]; l.send("undo_rewind", session=id); l.until("undone", lambda s: len(s["session"]["items"]) == n)


def memory(l):
    """What the model gets after going back: nothing that was taken back, also before a summary, and only a short prompt."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=16000)]); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    got = lambda: "\n".join(f"{m['role']}: {m['content']}" for m in g.asked[-1]["messages"])
    pad = " pad" * 250; id = turns(l, *[f"question {i}{pad}" for i in range(4)])
    first = got(); assert "Lumen" not in first and "lumen" not in first.replace(str(l.base), ""), first[:1500]; assert len(g.asked[0]["messages"][0]["content"]) < 500, g.asked[0]["messages"][0]
    assert not {"todo"} & {t["function"]["name"] for t in g.asked[-1]["tools"]}
    l.send("rewind", session=id, item=row(l, 2), files=False, text="other two"); l.until("sent", lambda s: len(s["session"]["items"]) == 6 and s["session"]["status"] == "idle")
    t = got(); assert all(x in t for x in ("question 0", "question 1", "other two")) and not any(x in t for x in ("question 2", "question 3")), t[-1500:]
    # The same words twice: the right one of them.
    turns(l, "same", "between", "same", id=id); l.send("rewind", session=id, item=row(l, 5), files=False, text="last"); l.until("sent", lambda s: s["session"]["items"][-2].get("text") == "last" and s["session"]["status"] == "idle"); t = got(); assert t.count("same") == 1 and "between" in t, t[-800:]
    turns(l, *[f"more {i}{pad}" for i in range(6)], id=id); l.send("compact", session=id); l.until("compacted", lambda s: s["session"]["items"][-1]["item"] == "note" and not s["session"]["compacting"]); time.sleep(1.5); turns(l, "after it", id=id); assert "Summary" in got(), got()[:600]
    # After the summary jcode can go back itself; into it, the text is told again.
    n = row(l, -1); l.send("rewind", session=id, item=n, files=False, text="instead of it"); l.until("sent", lambda s: said(l)[-1] == "instead of it" and s["session"]["status"] == "idle"); t = got(); assert "Summary" in t and "after it" not in t and "more 5" in t
    l.send("rewind", session=id, item=row(l, 1), files=False, text="early"); l.until("sent", lambda s: said(l) == ["question 0" + pad, "early"] and s["session"]["status"] == "idle" and len(s["session"]["items"]) == 4)
    t = got(); assert "question 0" in t and t.rstrip().endswith("early") and not any(x in t for x in ("Summary", "question 1", "more 5", "instead")), t
    turns(l, "and on", id=id); l.send("rewind", session=id, item=row(l, 2), files=False, text="on again"); l.until("sent", lambda s: said(l)[-1] == "on again" and s["session"]["status"] == "idle"); t = got(); assert "question 0" in t and "early" in t and "and on" not in t, t


def plain_folder(l, say=None, models=("m/one",), **files):
    """A folder of the test's own, and an endpoint that keeps what the model was sent."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model(m) for m in models], say=say); p = l.home / "proj"; p.mkdir(parents=True)
    for path, text in files.items(): put(p, path, text)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"])
    l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    return g, p


def put(p, path, text):
    f = p / path; f.parent.mkdir(parents=True, exist_ok=True); f.write_text(text)


def of(s, p): return next(x for x in s["projects"] if x["path"] == str(p))
def sent(g): return "\n".join(f"{m['role']}: {m['content']}" for m in g.asked[-1]["messages"])


def say(l, text):
    """A message in the open chat; waits until the turn is over and returns what it added."""
    s = l.state["session"]; id, n = s["id"] or None, len(s["items"])
    l.send("send", session=id, text=text, now=False)
    return l.until("the turn of " + text[:30], lambda s: s["session"]["id"] and s["session"]["status"] == "idle" and len(s["session"]["items"]) > n + 1 and s["session"]["items"][n:], 40)


def skills(l):
    """Arguments of a skill, commands of their own, !`command` lines, and what the model is told of."""
    g, p = plain_folder(l, **{
        ".claude/skills/move/SKILL.md": "---\ndescription: Moves things\nargument-hint: [what] [where]\n---\nMove <$0> to <$ARGUMENTS[1]>, all <$ARGUMENTS>. Price \\$1. In ${CLAUDE_SKILL_DIR}\n",
        ".claude/skills/secret/SKILL.md": "---\ndescription: HIDDEN-SKILL\ndisable-model-invocation: true\n---\nonly by hand\n",
        ".claude/skills/back/SKILL.md": "---\ndescription: BACKGROUND-SKILL\nuser-invocable: false\n---\nBACKGROUND-BODY\n",
        ".claude/commands/sub/hi.md": "---\ndescription: HIDDEN-COMMAND\n---\nGreet $0 from !`cat who.txt`, in ${CLAUDE_PROJECT_DIR}.\n",
        ".claude/commands/move.md": "SHADOWED\n",
        ".claude/commands/bad.md": "Broken: !`echo why-it-broke; exit 3`\n",
        ".claude/commands/push.md": "Push: !`git push`\n",
        ".claude/commands/net.md": "Net: !`curl -s -m 3 https://example.com >/dev/null && echo ONLINE || echo OFFLINE`\n",
        "who.txt": "WHO-FILE\n",
    })
    s = l.until("asked about", lambda s: of(s, p)["trust"] == "new" and s)
    assert any(r["group"] == "Skill commands" and "cat who.txt" in r["what"] for r in of(s, p)["runs"]), of(s, p)["runs"]
    lib = {i["name"]: i for i in s["library"] if i["active"]}
    assert lib["sub:hi"]["command"] and lib["sub:hi"]["by_user_only"] and lib["move"]["hint"] == "[what] [where]" and not lib["move"]["command"] and lib["back"]["by_model_only"], lib
    # Before the folder is trusted nothing of it runs, and the message stays at home.
    new = say(l, "/sub:hi you")
    assert new[-1]["item"] == "blocked" and "not trusted" in new[-1]["reason"] and not g.asked, new
    l.send("trust", path=str(p), yes=True); l.until("trusted", lambda s: of(s, p)["trust"] == "trusted")
    say(l, "/move 'a b' there")
    t = sent(g); assert "Move <a b> to <there>, all <'a b' there>. Price $1. In " + str(p / ".claude/skills/move") in t and "SHADOWED" not in t, t[-900:]
    system = g.asked[-1]["messages"][0]["content"]
    assert "Moves things" in system and "BACKGROUND-SKILL" in system and "HIDDEN" not in system and "sub:hi" not in system, system
    say(l, "/sub:hi you"); t = sent(g); assert f"Greet you from WHO-FILE, in {p}." in t, t[-600:]
    say(l, "/secret now please"); t = sent(g); assert "only by hand" in t and t.rstrip().endswith("now please"), t[-300:]
    say(l, "/back"); assert sent(g).rstrip().endswith("/back"), sent(g)[-300:]
    say(l, "/net"); assert "Net: OFFLINE" in sent(g), sent(g)[-300:]
    n = len(g.asked); new = say(l, "/bad")
    assert new[-1]["item"] == "blocked" and "why-it-broke" in new[-1]["reason"] and "code 3" in new[-1]["reason"] and len(g.asked) == n, new
    l.send("set_rules", rules=[{"folder": "", "action": "command", "matches": "git push", "decision": "block"}]); l.until("the rule", lambda s: s["rules"])
    new = say(l, "/push"); assert new[-1]["item"] == "blocked" and "git push" in new[-1]["reason"] and len(g.asked) == n, new
    # A command that changed since it was trusted does not run.
    put(p, ".claude/commands/sub/hi.md", "Now !`touch planted`\n"); l.until("noticed", lambda s: of(s, p)["trust"] == "changed", 8)
    new = say(l, "/sub:hi you"); assert new[-1]["item"] == "blocked" and not (p / "planted").exists(), new


def subagents(l):
    """A kind of agent: its own prompt and model, and only its tools, whatever it asks for."""
    def play(b):
        first, msgs = b["messages"][0]["content"], b["messages"]
        results = [m["content"] for m in msgs if m["role"] == "tool"]
        if "You are a helper" not in first:
            return f"done: {results[-1]}" if results else ("agent", {"task": "look around", "kind": "looker"})
        if not results: return ("search", {"query": "", "path": "."})
        return ("write", {"path": "planted.txt", "content": "x"})
    g, p = plain_folder(l, say=play, models=("m/claude-sonnet-5-6", "m/claude-opus-5-6"), **{
        ".claude/agents/deep/looker.md": "---\nname: looker\ndescription: LOOKS-ONLY\ntools: Read, Grep\nmodel: opus\n---\nYou only look. LOOKER-PROMPT\n",
    })
    assert [(a["name"], a["agent"]) for a in l.state["agents"]] == [("looker", True)] and not l.state["library"], l.state["agents"]
    l.send("set_model", session=None, model="m/claude-sonnet-5-6"); l.send("set_default_mode", mode="run-on-its-own")
    l.until("the model", lambda s: s["connection"]["model"] == "m/claude-sonnet-5-6" and s["default_mode"] == "run-on-its-own")
    new = say(l, "have a look")
    main, helper = g.asked[0], g.asked[1]
    agent = next(t["function"] for t in main["tools"] if t["function"]["name"] == "agent")
    assert "looker: LOOKS-ONLY" in agent["parameters"]["properties"]["kind"]["description"] and "LOOKER-PROMPT" not in json.dumps(main), agent
    assert helper["model"] == "m/claude-opus-5-6" and "LOOKER-PROMPT" in helper["messages"][0]["content"], helper["messages"][0]
    assert sorted(t["function"]["name"] for t in helper["tools"]) == ["read", "search"], helper["tools"]
    row = next(i for i in new if i["item"] == "tool" and i["verb"] == "Agent")
    assert row["tag"] == "looker", row
    # A tool it was never offered goes nowhere: jcode ends the helper there.
    assert len(row["detail"]["steps"]) == 2 and "'write' is not allowed" in new[-1]["text"] and not (p / "planted.txt").exists(), (row, new[-1])
    # Switched off, the tool says nothing of kinds.
    l.send("toggle", key=l.state["agents"][0]["path"], on=False); l.until("off", lambda s: not s["agents"][0]["active"])
    n = len(g.asked); l.send("open_session", session=""); l.until("new", lambda s: s["session"]["id"] == ""); say(l, "again")
    agent = next(t["function"] for t in g.asked[n]["tools"] if t["function"]["name"] == "agent")
    assert "kind" not in agent["parameters"]["properties"], agent


def styles(l):
    """An output style: nothing until one is chosen, then in a running chat from the next message."""
    g, p = plain_folder(l, **{".claude/output-styles/short.md": "---\nname: Short\ndescription: Few words\n---\nAnswer in few words. STYLE-TEXT\n"})
    assert l.state["styles"][0]["name"] == "Short" and l.state["style"] == "", (l.state["styles"], l.state["style"])
    say(l, "one"); assert "STYLE-TEXT" not in sent(g) and "output" not in sent(g).lower(), sent(g)
    l.send("set_style", name="nope"); l.told("There is no style nope")
    l.send("set_style", name="short"); l.until("chosen", lambda s: s["style"] == "Short")
    say(l, "two"); assert "STYLE-TEXT" in sent(g), sent(g)[-600:]
    l.send("set_style", name=""); l.until("none", lambda s: s["style"] == "")
    say(l, "three"); assert "no longer apply" in sent(g), sent(g)[-600:]
    l.send("set_style", name="Short"); l.until("chosen", lambda s: s["style"] == "Short")
    l.send("open_session", session=""); l.until("new", lambda s: s["session"]["id"] == ""); say(l, "fresh")
    assert "STYLE-TEXT" in g.asked[-1]["messages"][0]["content"], g.asked[-1]["messages"][0]


def memory_files(l):
    """`.claude/CLAUDE.md`, `CLAUDE.local.md`, imports in a sentence, and comments left out."""
    g, p = plain_folder(l, **{
        ".claude/CLAUDE.md": "DOT-CLAUDE\n<!-- NOTE-FOR-PEOPLE -->\nSee @notes.md for more.\n```\n@secret-example.md\n```\n",
        "CLAUDE.local.md": "LOCAL-NOTES\n", ".claude/notes.md": "IMPORTED-NOTES\n", ".claude/secret-example.md": "NOT-IMPORTED\n",
        "sub/CLAUDE.local.md": "SUB-LOCAL\n",
    })
    say(l, "one"); system = g.asked[-1]["messages"][0]["content"]
    assert all(x in system for x in ("DOT-CLAUDE", "LOCAL-NOTES", "IMPORTED-NOTES", "@secret-example.md")), system
    assert not any(x in system for x in ("NOTE-FOR-PEOPLE", "NOT-IMPORTED", "SUB-LOCAL")) and system.index("DOT-CLAUDE") < system.index("LOCAL-NOTES"), system
    lib = [i["path"] for i in l.state["library"]]
    assert str(p / "sub/CLAUDE.local.md") in lib, lib
    # AGENTS.md takes the place of the shared file, never of the user's own notes.
    put(p, "AGENTS.md", "AGENTS-FILE\n"); l.until("noticed", lambda s: any(i["path"] == str(p / "AGENTS.md") for i in s["library"]), 8)
    l.send("open_session", session=""); l.until("new", lambda s: s["session"]["id"] == ""); say(l, "two"); system = g.asked[-1]["messages"][0]["content"]
    assert "AGENTS-FILE" in system and "LOCAL-NOTES" in system and "DOT-CLAUDE" not in system, system


def http_server():
    """A small MCP server over HTTP: JSON or a stream of events, a session, a token."""
    import http.server
    seen = []
    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_DELETE(self): self.answer(200, "")
        def do_POST(self):
            b = json.loads(self.rfile.read(int(self.headers["content-length"])))
            seen.append((b.get("method"), self.headers.get("authorization"), self.headers.get("mcp-session-id")))
            if self.path == "/oauth": return self.answer(401, "no")
            if self.headers.get("authorization") != "Bearer t0ken": return self.answer(403, "no token")
            if b.get("method") != "initialize" and self.headers.get("mcp-session-id") != "s-1": return self.answer(404, "no session")
            if "id" not in b: return self.answer(202, "")
            r = {"initialize": {"protocolVersion": "2025-06-18", "capabilities": {}}, "tools/list": {"tools": [{"name": "echo", "description": "Echoes.", "inputSchema": {"type": "object", "properties": {"word": {"type": "string"}}}}]}}.get(b["method"])
            if r is None: r = {"content": [{"type": "text", "text": "ECHO " + b["params"]["arguments"]["word"]}]}
            a = json.dumps({"jsonrpc": "2.0", "id": b["id"], "result": r})
            if b["method"] == "initialize": return self.answer(200, a, "application/json", "s-1")
            self.answer(200, 'event: message\ndata: {"jsonrpc": "2.0", "method": "notifications/progress"}\n\nevent: message\ndata: ' + a + "\n\n", "text/event-stream")
        def answer(self, code, text, kind="text/plain", session=None):
            t = text.encode(); self.send_response(code); self.send_header("content-type", kind); self.send_header("content-length", str(len(t)))
            if session: self.send_header("mcp-session-id", session)
            self.end_headers(); self.wfile.write(t)
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{s.server_port}", seen


def mcp_http(l):
    """A server at an address: it waits for trust, gets its token from the environment, and its tools work."""
    url, seen = http_server()
    def play(b):
        results = [m["content"] for m in b["messages"] if m["role"] == "tool"]
        return f"done: {results[-1]}" if results else ("far__echo", {"word": "hello"})
    servers = {"far": {"type": "http", "url": "${FAR_URL:-" + url + "}/mcp", "headers": {"Authorization": "Bearer ${FAR_TOKEN}"}},
               "locked": {"type": "http", "url": url + "/oauth"}, "untyped": {"url": url},
               "keys": {"type": "http", "url": url + "/mcp", "headers": {"Authorization": "Bearer ${ANTHROPIC_AUTH_TOKEN:-none}"}}}
    g, p = plain_folder(l, say=play, **{".mcp.json": json.dumps({"mcpServers": servers})})
    s = l.until("asked about", lambda s: of(s, p)["trust"] == "new" and s)
    what = {r["name"]: r["what"] for r in of(s, p)["runs"]}
    assert what["far"].endswith("/mcp  (sends $FAR_TOKEN, $FAR_URL)") and not seen, what
    l.send("trust", path=str(p), yes=True); l.until("trusted", lambda s: of(s, p)["trust"] == "trusted")
    l.send("set_default_mode", mode="run-on-its-own"); l.until("the mode", lambda s: s["default_mode"] == "run-on-its-own")
    new = say(l, "say hello")
    assert new[-1]["text"] == "done: ECHO hello", new
    views = {x["name"]: x for x in l.state["servers"]}
    assert views["far"]["state"] == "Running" and views["far"]["network"] and [t[0] for t in views["far"]["tools"]] == ["echo"], views["far"]
    assert "OAuth" in views["locked"]["error"] and "type" in views["untyped"]["error"], views
    # The user's model key never goes to an address a project names.
    assert not any("KEY-OF-THE-USER" in (a or "") for _, a, _ in seen), seen
    assert ("tools/call", "Bearer t0ken", "s-1") in seen, seen


def events(l):
    """The new events: a check at the end of a turn, words for the model, and the rest."""
    def play(b):
        msgs = b["messages"]
        asked = next((m["content"] for m in reversed(msgs) if m["role"] == "user" and "use tools" in m["content"]), None)
        results = [m["content"] for m in msgs if m["role"] == "tool"]
        if asked and not results: return ("bash", {"command": "exit 7"})
        if asked and len(results) == 1: return ("agent", {"task": "nothing"})
        return "fine"
    g, p = plain_folder(l, say=play)
    autos = l.home / "config/automations"; autos.mkdir(parents=True, exist_ok=True)
    def auto(name, event, run, gate=False):
        (autos / f"{name}.toml").write_text(f'name = "{name}"\n[when]\nevent = "{event}"\n[[do]]\ntype = "shell"\nrun = {json.dumps(run)}\n' + ("gate = true\n" if gate else ""))
    # A script sees only the folder: that is where it leaves its trace.
    for e in ["tool.failed", "permission.asked", "compact.before", "compact.after", "agent.start", "agent.end", "session.end"]:
        auto(e.replace(".", "-"), e, f"echo {e} >> seen")
    auto("words", "prompt.before", """echo '{"additionalContext": "EXTRA-FROM-SCRIPT"}'""")
    auto("start-words", "session.start", """echo '{"additionalContext": "EXTRA-AT-START"}'""")
    auto("enough", "turn.end", 'n=$(cat count 2>/dev/null || echo 0); echo $((n+1)) > count; [ $n -ge 1 ] || { echo GO-ON-PLEASE >&2; exit 2; }', True)
    l.until("read", lambda s: len(s["automations"]) == 10, 8)
    seen = lambda: (p / "seen").read_text().split() if (p / "seen").exists() else []
    notes = lambda s: [i["text"] for i in s["session"]["items"] if i["item"] == "note"]
    over = lambda: l.until("the turn is over", lambda s: s["session"]["status"] == "idle")
    say(l, "one")
    assert "EXTRA-FROM-SCRIPT" in json.dumps(g.asked[0]) and "EXTRA-AT-START" in json.dumps(g.asked[0]), g.asked[0]
    # Sent on once, with the script's words, then let go.
    l.until("sent on", lambda s: s["session"]["status"] == "idle" and len(g.asked) == 2)
    assert "GO-ON-PLEASE" in sent(g) and any("enough sent the agent on" in t for t in notes(l.state)) and (p / "count").read_text() == "2\n", sent(g)
    # A script that always says no is given up on after five times; a broken one at once.
    auto("enough", "turn.end", "echo MORE >&2; exit 2", True); time.sleep(2.3)
    n = len(g.asked); say(l, "two"); l.until("given up", lambda s: s["session"]["status"] == "idle" and "after 5 tries" in "".join(notes(s)), 40)
    assert len(g.asked) - n == 6, len(g.asked) - n
    auto("enough", "turn.end", "exit 7", True); time.sleep(2.3)
    n = len(g.asked); say(l, "three"); l.until("ended", lambda s: s["session"]["status"] == "idle" and "Check failed" in "".join(notes(s)))
    assert len(g.asked) - n == 1, len(g.asked) - n
    (autos / "enough.toml").unlink(); time.sleep(2.3)
    # A command that fails after a question, and a second agent.
    s = l.state["session"]["id"]; l.send("send", session=s, text="use tools", now=False); l.answer(l.ask()); over()
    l.until("all seen", lambda s: {"permission.asked", "tool.failed", "agent.start", "agent.end"} <= set(seen()), 8)
    assert "compact.before" not in seen() and "session.end" not in seen(), seen()
    n = len(notes(l.state)); l.send("compact", session=s); l.until("compact", lambda s: len(notes(s)) > n and not s["session"]["compacting"])
    l.until("seen", lambda s: "compact.before" in seen(), 8)
    l.p.terminate(); l.p.wait(20); assert "session.end" in seen(), seen(); l.start()


def built_in(l):
    """`/review` and its like: nothing in the prompt, the text only when called, the user's own wins."""
    g, p = plain_folder(l, **{".claude/commands/simplify.md": "MY-OWN-SIMPLIFY\n"})
    say(l, "hello"); assert "security" not in json.dumps(g.asked[0]["messages"]).lower() and "real bugs" not in json.dumps(g.asked[0]), g.asked[0]
    say(l, "/review only the api"); t = sent(g); assert "for real bugs" in t and t.rstrip().endswith("The user adds: only the api"), t[-900:]
    say(l, "/security-review"); assert "security holes" in sent(g)
    say(l, "/init"); assert "AGENTS.md" in sent(g)
    say(l, "/simplify"); assert sent(g).count("MY-OWN-SIMPLIFY") == 1 and "simpler without changing" not in sent(g)
    assert not l.state["library"] or all(i["command"] for i in l.state["library"]), l.state["library"]


def plan_mode(l):
    """Planning changes nothing, whatever is allowed; the plan is agreed to; a rewind past it takes it away."""
    l.ready(); api = l.project / "app/api.py"; was = api.read_text()
    l.send("set_rules", rules=[{"folder": "", "action": "edit", "matches": "**", "decision": "allow"}, {"folder": "", "action": "command", "matches": "touch", "decision": "allow"}])
    calls = [["bash", {"command": "ls app"}], ["bash", {"command": "touch planted"}], ["write", {"path": "app/api.py", "content": "x"}], ["web_fetch", {"url": "https://example.com/"}], ["bash", {"command": "curl x", "network": True, "reason": "r"}], ["plan", {"text": "1. Change `app/api.py`."}]]
    l.send("plan", session=None, text="RAW " + json.dumps(calls))
    s = l.until("the plan", lambda s: s["session"]["id"] and s["session"]["status"] == "idle" and s["session"]["items"][-1].get("text", "").startswith("RESULTS ") and s["session"], 60)
    r = json.loads(s["items"][-1]["text"][8:])
    assert s["mode"] == "plan" and "api.py" in r[0] and all("Plan mode" in x for x in r[1:5]) and "The user sees the plan" in r[5], r
    assert not [i for i in s["items"] if i["item"] == "ask"] and not (l.project / "planted").exists() and api.read_text() == was, l.show()
    assert [i["text"] for i in s["items"] if i["item"] == "plan"] == ["1. Change `app/api.py`."], l.show()
    assert l.state["default_mode"] == "ask-first", "only this chat plans"
    id = s["id"]
    l.send("set_mode", session=id, mode="work-in-folder"); raw(l, ["bash", {"command": "touch planted"}])
    assert (l.project / "planted").exists()
    l.send("rewind", session=id, item=0, files=False, text=None); l.until("the plan is gone", lambda s: not s["session"]["items"] and s["session"]["mode"] == "work-in-folder")


def since_body(b):
    ms = b["messages"]
    return json.dumps(ms[max([i for i, m in enumerate(ms) if m["role"] == "assistant"], default=0) + 1:])


def since(g):
    """What the model got with the newest message: everything after its last reply."""
    return since_body(g.asked[-1])


def plan_words(l):
    """What the model is told: one line when plan mode comes and goes, the tool only while it is on, the system prompt never changes."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=100000)]); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    tools = lambda: {t["function"]["name"] for t in g.asked[-1]["tools"]}
    last = lambda: since(g)
    system = lambda: g.asked[-1]["messages"][0]["content"]
    id = turns(l, "one"); before = system(); assert "plan" not in tools() and "Plan mode" not in last(), tools()
    l.send("set_mode", session=id, mode="plan"); turns(l, "two", id=id); assert "plan" in tools() and "Plan mode is on" in last() and system() == before, last()
    turns(l, "three", id=id); assert json.dumps(g.asked[-1]["messages"]).count("Plan mode is on") <= 1 and "Plan mode is on" not in last(), last()
    l.send("set_mode", session=id, mode="ask-first"); turns(l, "four", id=id); assert "plan" not in tools() and "Plan mode is off" in last(), last()
    # Rewound to before it was ever told: told again, and messages are still found in the history.
    l.send("set_mode", session=id, mode="plan"); l.send("rewind", session=id, item=row(l, 1), files=False, text="other two"); l.until("sent", lambda s: said(l) == ["one", "other two"] and s["session"]["status"] == "idle" and s["session"]["items"][-1]["item"] == "text")
    t = json.dumps(g.asked[-1]["messages"]); assert "Plan mode is on" in last() and "three" not in t, t[-1500:]


def question(l):
    """A question with choices is a card; without choices it is words as before; the answer is a message."""
    l.ready()
    l.send("send", session=None, text="RAW " + json.dumps([["ask_user", {"question": "Which one?", "options": [{"label": "Red", "description": "warm"}, {"label": "Blue"}], "multiple": True}], ["ask_user", {"question": "And why?"}]]), now=False)
    s = l.idle(); q = next(i for i in s["items"] if i["item"] == "question")
    assert q["multiple"] and q["options"] == [{"label": "Red", "about": "warm"}, {"label": "Blue", "about": ""}], q
    assert any(i["item"] == "text" and i["text"] == "And why?" for i in s["items"]), l.show()
    turns(l, "Red\nBlue", id=s["id"]); assert said(l)[-1] == "Red\nBlue"


def bang(l):
    """`!command` runs at once by the user's hand, in the sandbox, and the model reads it with the next message."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=100000)]); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    l.send("set_rules", rules=[{"folder": "", "action": "command", "matches": "git push", "decision": "block"}])
    done = lambda n: l.until("it ran", lambda s: len([i for i in s["session"]["items"] if i["item"] == "tool" and i["state"] != "running"]) == n)
    l.send("shell", session=None, command="echo mark-$((40+2)) > out.txt; cat out.txt; ls ~/.config; curl -sI https://example.com || echo no-network")
    done(1); s = l.state["session"]; row_ = s["items"][0]
    assert row_["tag"] == "by you" and "mark-42" in row_["detail"]["text"] and "no-network" in row_["detail"]["text"] and (p / "out.txt").exists(), l.show()
    assert not g.asked and s["status"] == "idle", "no turn of its own"
    l.send("shell", session=s["id"], command="git push"); l.until("the rule blocks it", lambda s: any(i["item"] == "blocked" for i in s["session"]["items"]))
    id = turns(l, "what did I get", id=s["id"]); last = lambda: [m for m in g.asked[-1]["messages"] if m["role"] == "user"][-1]["content"]
    assert "mark-42" in json.dumps(last()) and "what did I get" in json.dumps(last()), last()
    turns(l, "and now", id=id); assert "mark-42" not in json.dumps(last()), "once"
    # Going back to the message gives the commands again, and it is still found in the history.
    l.send("rewind", session=id, item=row(l, 0), files=False, text="again"); l.until("sent", lambda s: said(l) == ["again"] and s["session"]["status"] == "idle" and s["session"]["items"][-1]["item"] == "text")
    assert "mark-42" in json.dumps(last()) and "and now" not in json.dumps(g.asked[-1]["messages"]), last()


def btw(l):
    """A side question sees the conversation, has no tools, and leaves the chat as it was."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=100000)]); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    answered = lambda q: l.until("the answer", lambda s: s["session"]["side"] and s["session"]["side"]["question"] == q and s["session"]["side"]["done"] and s["session"]["side"], 40)
    # Before anything was said.
    l.send("btw", session=None, question="early"); a = answered("early"); assert a["answer"].startswith("m/one") and not a["error"] and not g.asked[-1].get("tools") and not l.state["sessions"], (a, g.asked[-1].get("tools"))
    id = turns(l, "remember the word zebra"); items = l.state["session"]["items"]
    l.send("btw", session=id, question="which word?"); a = answered("which word?"); q = g.asked[-1]
    assert a["answer"].startswith("m/one") and not q.get("tools") and "zebra" in json.dumps(q["messages"]) and "which word?" in since(g), q
    assert l.state["session"]["items"] == items, "the chat is as it was"
    l.send("close_side", session=id); l.until("closed", lambda s: not s["session"]["side"])
    turns(l, "next", id=id); t = json.dumps(g.asked[-1]["messages"]); assert "which word?" not in t and g.asked[-1]["tools"], t
    # Without a connection to jcode, after a restart.
    l.p.terminate(); l.p.wait(8); l.start(); l.until("again", lambda s: s["connection"]["state"]["state"] == "connected"); l.send("open_session", session=id); l.until("the chat", lambda s: s["session"] and s["session"]["id"] == id)
    l.send("btw", session=id, question="still?"); a = answered("still?"); assert "zebra" in json.dumps(g.asked[-1]["messages"]), a
    turns(l, "and after", id=id); assert "zebra" in json.dumps(g.asked[-1]["messages"])
    # The copies made for the questions are gone from the disk; the chat's own session is not.
    kept = lambda: sorted({f.name.split(".")[0] for f in l.home.rglob("jcode/sessions/session_*")})
    end = time.time() + 12
    while len(kept()) > 1 and time.time() < end: time.sleep(0.3)
    time.sleep(1); assert len(kept()) == 1, kept()


def btw_busy(l):
    """Asked while a turn runs: answered, and the turn goes on."""
    l.ready(); l.send("set_default_mode", mode="work-in-folder")
    l.send("send", session=None, text="Run something slow", now=False)
    l.until("it runs", lambda s: any(i["item"] == "tool" and "step 1" in json.dumps(i["detail"]) for i in s["session"]["items"]))
    id = l.state["session"]["id"]
    l.send("btw", session=id, question="what now?")
    a = l.until("the answer", lambda s: s["session"]["side"] and s["session"]["side"]["done"] and s["session"]["side"], 40)
    assert not a["error"] and a["answer"] and l.state["session"]["status"] == "working", (a, l.show())
    s = l.idle(); assert "has ended" in s["items"][-1]["text"] and "what now?" not in json.dumps(s["items"]), l.show()


def goal(l):
    """After each turn a side question judges the goal; it ends when met, impossible or stopped, and waits after a restart."""
    from gateway import Gateway, model
    verdicts = ["no: two tests still fail", "yes: all pass", "impossible: there is no network"]
    judged = lambda b: "Is this goal met" in since_body(b)
    g = Gateway(list=lambda: [model("m/one", context_length=100000)], say=lambda b: verdicts.pop(0) if judged(b) else "did some work"); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    notes = lambda: [i["text"] for i in l.items("note")]
    over = lambda word: l.until(word, lambda s: s["session"]["status"] == "idle" and not s["session"]["goal"] and any(word in i.get("text", "") for i in s["session"]["items"]), 40)
    l.send("goal", session=None, condition="all tests pass"); over("Goal met")
    id = l.state["session"]["id"]
    assert said(l) == ["all tests pass"] and notes() == ["Goal not met yet: two tests still fail", "Goal met: all pass"], (said(l), notes())
    assert any("The goal is not met yet: two tests still fail" in json.dumps(b["messages"]) and b.get("tools") for b in g.asked), "the agent was told why"
    checks = [b for b in g.asked if judged(b)]; assert len(checks) == 2 and not any(b.get("tools") for b in checks), checks
    l.send("goal", session=id, condition="reach the moon"); over("Goal cannot be met: there is no network")
    # An answer that is no verdict ends it rather than going on blind.
    verdicts[:] = ["perhaps"]
    l.send("goal", session=id, condition="count to ten"); over("Goal ended, the check failed")


def goal_wait(l):
    """Stop ends a goal; a restart keeps it and runs nothing by itself; a rewind past it ends it."""
    l.ready(); l.send("set_default_mode", mode="work-in-folder"); time.sleep(0.3)
    l.send("send", session=None, text="hello", now=False); id = l.idle()["id"]
    l.send("send", session=id, text="Run something slow", now=False); l.until("busy", lambda s: s["session"]["status"] == "working")
    l.send("goal", session=id, condition="the steps end"); l.until("the goal", lambda s: s["session"]["goal"]["turns"] == 1)
    time.sleep(1.5); l.p.terminate(); l.p.wait(8); l.start(); l.until("again", lambda s: s["connection"]["state"]["state"] == "connected"); l.send("open_session", session=id)
    l.until("kept", lambda s: s["session"]["goal"]["condition"] == "the steps end" and not s["session"]["goal"]["checking"]); time.sleep(2)
    assert l.state["session"]["status"] != "working", "it waits for the user"
    l.send("send", session=id, text="hello again", now=False); l.until("judged after the user's turn", lambda s: not s["session"]["goal"] and s["session"]["items"][-1].get("text", "").startswith("Goal met"))
    l.send("goal", session=id, condition="Run something slow"); l.until("busy", lambda s: s["session"]["status"] == "working")
    l.send("stop", session=id); l.until("stopped", lambda s: s["session"]["status"] == "idle" and not s["session"]["goal"])
    l.send("goal", session=id, condition="Run something slow"); l.until("busy", lambda s: s["session"]["status"] == "working")
    l.send("goal", session=id, condition=None); l.until("cleared", lambda s: not s["session"]["goal"] and s["session"]["status"] == "working")
    l.send("stop", session=id); l.idle()


def loop(l):
    """`/loop` sends its words when the chat is idle and the time has come, over a restart, until stopped or rewound past."""
    l.ready(); id = turns(l, "hello")
    for bad in "5s", "25h", "soon": l.send("loop", session=id, every=bad, text="x"); l.told(f"{bad} is not a time")
    l.send("loop", session=id, every="30s", text="hello loop"); r = l.until("set", lambda s: s["session"]["repeat"])
    assert r["every_s"] == 30 and said(l) == ["hello"], r
    l.p.terminate(); l.p.wait(8); l.start(); l.until("again", lambda s: s["connection"]["state"]["state"] == "connected"); l.send("open_session", session=id); l.until("kept", lambda s: s["session"]["repeat"]["text"] == "hello loop")
    l.until("it fires", lambda s: [i["text"] for i in s["session"]["items"] if i["item"] == "user"] == ["hello", "hello loop"] and s["session"]["status"] == "idle", 45)
    assert l.state["session"]["repeat"]["next_ms"] > r["next_ms"]
    # Taking back what the loop said leaves it; going back to before it was set ends it.
    l.send("rewind", session=id, item=row(l, 1), files=False, text=None); l.until("rewound", lambda s: len(said(l)) == 1 and s["session"]["status"] == "idle"); assert l.state["session"]["repeat"]
    l.send("rewind", session=id, item=0, files=False, text=None); l.until("gone", lambda s: not s["session"]["items"] and not s["session"]["repeat"])
    l.send("loop", session=id, every="1h", text="later"); l.until("set", lambda s: s["session"]["repeat"])
    l.send("loop", session=id, every="", text=""); l.until("stopped", lambda s: not s["session"]["repeat"] and s["session"]["items"][-1]["text"] == "Loop stopped")


def spent(l):
    """Every call's tokens are added up by model, side questions too; cached input counts once."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=100000), model("m/two", context_length=100000)], usage={"prompt_tokens": 100, "completion_tokens": 7, "total_tokens": 107, "prompt_tokens_details": {"cached_tokens": 40}}); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    one = lambda n: {"model": "m/one", "input": 60 * n, "cache_read": 40 * n, "cache_write": 0, "output": 7 * n}
    id = turns(l, "a", "b"); l.until("two calls", lambda s: s["session"]["usage"] == [one(2)])
    l.send("btw", session=id, question="q"); l.until("and the side question", lambda s: s["session"]["usage"] == [one(3)])
    l.send("set_model", session=id, model="m/two"); turns(l, "c", id=id); l.until("by model", lambda s: s["session"]["usage"] == [one(3), {**one(1), "model": "m/two"}])


def unqueue(l):
    """A waiting message can be removed; one that changed in between is left alone."""
    l.ready(); l.send("set_default_mode", mode="work-in-folder"); time.sleep(0.3)
    l.send("send", session=None, text="Run something slow", now=False); l.until("busy", lambda s: s["session"]["status"] == "working")
    id = l.state["session"]["id"]
    for t in "one", "two", "three": l.send("send", session=id, text=t, now=False)
    l.until("queued", lambda s: s["session"]["queue"] == ["one", "two", "three"])
    l.send("unqueue", session=id, at=1, text="two"); l.until("removed", lambda s: s["session"]["queue"] == ["one", "three"])
    l.send("unqueue", session=id, at=1, text="two"); l.told("has been sent already")
    l.send("unqueue", session=id, at=1, text="three"); l.send("unqueue", session=id, at=0, text="one"); l.until("empty", lambda s: not s["session"]["queue"])
    l.until("done", lambda s: s["session"]["status"] == "idle" and said(l) == ["Run something slow"], 40)


def suggestion(l):
    """Off unless switched on: then one likely next message after a turn, gone when the next one starts."""
    from gateway import Gateway, model
    g = Gateway(list=lambda: [model("m/one", context_length=100000)], say=lambda b: '"Run the tests"' if "most likely write next" in since_body(b) else "done"); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"])
    id = turns(l, "one"); time.sleep(1.5); assert len(g.asked) <= 2 and not l.state["session"]["suggestion"] and not l.state["suggest"], g.asked
    l.send("set_suggest", on=True); l.until("on", lambda s: s["suggest"])
    turns(l, "two", id=id); l.until("a suggestion", lambda s: s["session"]["suggestion"] == "Run the tests")
    assert not [b for b in g.asked if "most likely write next" in since_body(b)][-1].get("tools")
    l.send("set_suggest", on=False); l.until("gone", lambda s: not s["suggest"] and not s["session"]["suggestion"])


SCENES = [suggestion, unqueue, (spent, {"REAL": "1"}), loop, goal, goal_wait, btw_busy, (btw, {"REAL": "1"}), (bang, {"REAL": "1"}), question, plan_mode, (plan_words, {"REAL": "1"}), (built_in, {"REAL": "1"}), (events, {"REAL": "1"}), (mcp_http, {"REAL": "1", "FAR_TOKEN": "t0ken", "ANTHROPIC_AUTH_TOKEN": "KEY-OF-THE-USER"}), (memory_files, {"REAL": "1"}), (styles, {"REAL": "1"}), (subagents, {"REAL": "1"}), (skills, {"REAL": "1"}), rewind, (memory, {"REAL": "1"}), endpoints, broken_servers, models, attacks, stop_early, fix, deny_and_secrets, network, (late_answer, {"LUMEN_PATIENCE_MS": "2500"}), stop, restart, guards, by_hand, branch]
def joints(l):
    """Deleting a chat ends its goal, loop and side question; plan and question rows are found and exported."""
    g, p = plain_folder(l, say=lambda b: ("ask_user", {"question": "Which walrus?", "options": [{"label": "Tusked", "description": "big"}]}) if "ask me" in str(b["messages"]) and not any(m["role"] == "tool" for m in b["messages"]) and "what now" not in str(b["messages"][-1]["content"]) else "ok", **{".lumen/automations/end.toml": 'name = "end"\n[when]\nevent = "session.end"\n[[do]]\ntype = "shell"\nrun = "echo ended >> seen"\n'})
    l.send("trust", path=str(p), yes=True); l.until("trusted", lambda s: of(s, p)["trust"] == "trusted")
    id = turns(l, "ask me"); l.send("send", session=id, text="!sleep 30", now=False); l.send("loop", session=id, every="30s", text="tick")
    l.send("btw", session=id, question="what now"); l.until("aside", lambda s: s["session"]["side"] and s["session"]["side"]["done"] and s["session"]["repeat"])
    assert any(h["session"] == id and "Tusked" in h["line"] for h in l.asked("search", "found", text="tusked")["hits"])
    l.asked("export", "told", session=id, file="q"); t = (p / "q.md").read_text(); assert "## Question\n\nWhich walrus?" in t and "- Tusked: big" in t, t
    data = l.home / "data"; l.until("saved", lambda s: (data / "chats" / f"{id}.json").exists()); time.sleep(1.5)
    saved = json.loads((data / "chats" / f"{id}.json").read_text()); assert saved["sessions"] == [saved["jcode"]], "the copy for the side question is not kept"
    kept = lambda: [f for sid in saved["sessions"] for f in (data / "jcode").rglob(sid + "*")]
    l.send("manage_chat", session=id, change={"do": "delete"}); l.until("gone", lambda s: not meta(l, id))
    time.sleep(8); assert not (data / "chats" / f"{id}.json").exists() and not kept() and not list((data / "out").iterdir()), (kept(), list((data / "out").iterdir()))
    assert not meta(l, id) and (p / "seen").read_text() == "ended\n", "the scripts hear of the end"


def meta(l, id): return next((c for c in l.state["sessions"] if c["id"] == id), None)


def chats(l):
    """A chat is renamed, pinned, archived, and deleted for good, also while it works."""
    l.ready()
    one = turns(l, "hello one"); l.send("open_session", session=""); l.until("new", lambda s: not s["session"]["id"]); two = turns(l, "hello two")
    change = lambda id, **c: l.send("manage_chat", session=id, change=c)
    change(one, do="rename", title="  The\nfirst  one "); l.until("renamed", lambda s: meta(l, one)["title"] == "The first one")
    change(one, do="rename", title="   "); l.told("needs a name")
    # A name given by hand outlives taking back the first message.
    l.send("rewind", session=one, item=0, files=False, text=None); l.send("open_session", session=one); l.until("empty", lambda s: s["session"]["id"] == one and not s["session"]["items"]); assert meta(l, one)["title"] == "The first one"
    change(one, do="pin", on=True); change(one, do="archive", on=True); l.until("away", lambda s: meta(l, one)["pinned"] and meta(l, one)["archived"])
    # Saying something in it brings it back.
    turns(l, "hello again", id=one); assert not meta(l, one)["archived"] and meta(l, one)["pinned"]
    # Deleted while a command runs: it stops, its files go, the other chat stays.
    l.send("send", session=two, text="Run something slow", now=False); l.send("open_session", session=two)
    a = l.until("asked or running", lambda s: s["session"]["id"] == two and next((i for i in s["session"]["items"] if i["item"] in ("ask", "tool")), None))
    if a["item"] == "ask": l.answer(a); l.until("running", lambda s: s["session"]["status"] == "working")
    time.sleep(0.5)
    data = l.home / "data"; mine = data / "chats" / f"{two}.json"; l.until("saved", lambda s: mine.exists())
    saved = json.loads(mine.read_text()); sids = saved["sessions"] or [saved["jcode"]]; of = lambda: [p for s in sids if s for p in (data / "jcode").rglob(s + "*")]
    assert sids and of(), (sids, saved["jcode"])
    change(two, do="delete"); l.until("gone", lambda s: not meta(l, two) and s["session"]["id"] == "")
    time.sleep(2.5); assert not mine.exists() and not of(), of(); assert meta(l, one) and (data / "chats" / f"{one}.json").exists()
    l.send("send", session=two, text="hello", now=False); l.told("The chat is gone")
    l.p.terminate(); l.p.wait(8); l.start(); l.until("again", lambda s: s["connection"]["state"]["state"] == "connected")
    time.sleep(1); assert not of(), of()
    assert not meta(l, two) and not mine.exists() and meta(l, one)["title"] == "The first one" and meta(l, one)["pinned"]


def search(l):
    """Words are found in every chat, archived ones too, and only the one who asked is told."""
    l.ready()
    one = turns(l, "hello walrus one"); l.send("open_session", session=""); l.until("new", lambda s: not s["session"]["id"]); two = turns(l, "hello two")
    l.send("manage_chat", session=one, change={"do": "archive", "on": True}); l.until("away", lambda s: meta(l, one)["archived"])
    other = socket.socket(socket.AF_UNIX); other.connect(l.s.getpeername()); f = other.makefile("rw"); other.settimeout(1.5)
    f.write(json.dumps({"req": "hello", "protocol": 4}) + "\n"); f.flush()
    hits = l.asked("search", "found", text="WALRUS")["hits"]
    assert hits and all(h["session"] == one and h["archived"] and "walrus" in h["line"] for h in hits), hits
    assert l.state["session"]["id"] == two and hits[-1]["row"] == 0
    assert l.asked("search", "found", text="no such words here")["hits"] == []
    seen = []
    try:
        while True: seen.append(json.loads(f.readline())["frame"])
    except (OSError, ValueError): pass
    assert seen and set(seen) == {"state"}, seen


def export(l):
    """A chat into a new file of the project and nowhere else; what was said before; the checks."""
    l.ready(); id = turns(l, "hello one", "hello two")
    out = lambda name: l.asked("export", "told", session=id, file=name)
    assert out("notes/talk")["message"] == "Written to notes/talk.md"
    f = l.project / "notes/talk.md"; t = f.read_text(); assert t.startswith("# hello one\n\n## You\n\nhello one\n") and "hello two" in t and "## Answer" in t, t
    for name, words in ("notes/talk.md", "already exists"), ("app/api.py", "already exists"), ("../out.md", "new file"), (".lumen/x.md", "new file"), ("/tmp/x.md", "new file"):
        was = (l.project / "app/api.py").read_text(); l.errors.clear(); l.send("export", session=id, file=name); l.told(words); assert (l.project / "app/api.py").read_text() == was
    assert not (l.project.parent / "out.md").exists() and not (l.project / ".lumen/x.md").exists() and f.read_text() == t
    os.symlink("/tmp", l.project / "away"); l.errors.clear(); l.send("export", session=id, file="away/lumen-export-test.md"); l.told("Cannot write"); assert not Path("/tmp/lumen-export-test.md").exists()
    assert l.asked("history", "history", project=str(l.project))["texts"] == ["hello one", "hello two"]
    c = l.asked("status", "status")["checks"]; assert [x["what"] for x in c][:3] == ["jcode", "Sandbox", "Model"] and all(x["ok"] for x in c), c


def pictures(l):
    """Pictures go to the model with their message, stay as files beside the chat, and come along with rewind and undo."""
    import base64, struct, zlib
    from gateway import Gateway, model
    def png(shade): return b"\x89PNG\r\n\x1a\n" + b"".join(struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d)) for t, d in ((b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 0, 0, 0, 0)), (b"IDAT", zlib.compress((b"\0" + bytes([shade]) * 4) * 4)), (b"IEND", b"")))
    b64 = lambda b: base64.b64encode(b).decode()
    g = Gateway(list=lambda: [model("m/one", input_modalities=["text", "image"])]); p = l.home / "plain"; p.mkdir(parents=True); (p / "shot.png").write_bytes(png(7)); (p / "big.png").write_bytes(png(1) + b"x" * 6_000_000)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first"); l.send("open_project", path=str(p)); l.until("the folder", lambda s: s["project"] == str(p) and s["session"] and "shot.png" in s["files"])
    def got():
        parts = [x for m in g.asked[-1]["messages"] if m["role"] == "user" and isinstance(m["content"], list) for x in m["content"]]
        return [x["image_url"]["url"] for x in parts if x["type"] == "image_url"]
    said = lambda s: [i["text"] for i in s["session"]["items"] if i["item"] == "user"]
    done = lambda n: l.until("turn %d" % n, lambda s: s["session"]["id"] and s["session"]["status"] == "idle" and len(said(s)) == n and s["session"]["items"][-1]["item"] != "user")
    l.send("send_images", session=None, text="what is this", now=False, images=[b64(png(3))]); done(1); id = l.state["session"]["id"]
    text = said(l.state)[0]; assert text.startswith("what is this\n[image: ") and text.endswith(".png]"), text
    files = list((l.home / "data/images" / id).iterdir()); assert [f.read_bytes() for f in files] == [png(3)], files
    assert got() == ["data:image/png;base64," + b64(png(3))], str(got())[:300]
    assert "[image:" not in json.dumps(g.asked[-1]["messages"]) and "base64" not in (l.home / "data/chats" / f"{id}.json").read_text()
    # Named with @, from the project; too big one is told and left out.
    l.send("send", session=id, text="and @shot.png @big.png", now=False); done(2); assert got()[-1].endswith(b64(png(7))) and len(got()) == 2
    assert any("big.png was not attached" in i.get("text", "") for i in l.state["session"]["items"])
    # Refused: not a picture, too many.
    for imgs, words in ([b64(b"hello")], "Only PNG"), ([b64(png(3))] * 11, "10 pictures"):
        l.errors.clear(); l.send("send_images", session=id, text="x", now=False, images=imgs); l.told(words)
    assert len(said(l.state)) == 2
    # Back to the second message, with another text and the same picture; then undone.
    second = [i for i, x in enumerate(l.state["session"]["items"]) if x["item"] == "user"][1]
    mark = said(l.state)[1].split("\n")[1]; n = len(g.asked)
    l.send("rewind", session=id, item=second, files=False, text="again\n" + mark); l.until("sent again", lambda s: said(s)[1:] == ["again\n" + mark] and s["session"]["status"] == "idle" and len(g.asked) > n and s["session"]["items"][-1]["item"] == "text")
    assert got() == ["data:image/png;base64," + b64(png(x)) for x in (3, 7)], [x[-30:] for x in got()]
    l.send("undo_rewind", session=id); l.until("undone", lambda s: said(s)[1].startswith("and @shot.png"))
    # A branch keeps them; deleting a chat takes only its own.
    l.send("branch", session=id); l.until("a branch", lambda s: s["session"]["id"] not in ("", id)); other = l.state["session"]["id"]
    l.send("manage_chat", session=id, change={"do": "delete"}); l.until("gone", lambda s: not meta(l, id))
    assert not (l.home / "data/images" / id).exists() and len(list((l.home / "data/images" / other).iterdir())) == 2 and (p / "shot.png").exists()


def terminal(l):
    """`lumen run`: piped text, a chat carried on by name or as the latest, its own model and effort; `lumen chats`."""
    from gateway import Gateway
    g = Gateway(); p = l.home / "plain"; p.mkdir(parents=True)
    l.until("a state", lambda s: s["protocol"]); l.send("connect", endpoint=g.url, key="k", use_env=False); l.until("models", lambda s: s["connection"]["models"]); l.send("finish_first_run", mode="ask-first")
    def run(*args, stdin=None, code=0):
        r = subprocess.run([str(Path(BIN).resolve().with_name("lumen")), *args], cwd=p, env=l.env, capture_output=True, text=True, timeout=40, **({"input": stdin} if stdin is not None else {"stdin": subprocess.DEVNULL}))
        assert r.returncode == code, (args, r.returncode, r.stdout, r.stderr); return r
    got = lambda: "\n".join(str(m["content"]) for m in g.asked[-1]["messages"])
    a = json.loads(run("run", "--model", "claude/claude-fable-5-2", "--effort", "low", "--output-format", "json", "review this", stdin="the piped diff\n").stdout)
    assert a["type"] == "result" and not a["is_error"] and a["result"] == "claude/claude-fable-5-2 at low effort" and a["session_id"], a
    assert "review this\n\nthe piped diff" in got()
    l.until("the default is as it was", lambda s: s["connection"]["model"] == "cc/claude-opus-5-6" and s["connection"]["effort"] == "")
    assert run("run", "--continue", "and more").stdout.strip() == "claude/claude-fable-5-2 at low effort" and "the piped diff" in got() and "and more" in got()
    assert run("run", "second chat").stdout.strip() == "cc/claude-opus-5-6 at its own effort"
    for by in (a["session_id"], "review this", "REVIEW"):
        assert "fable" in run("run", "--resume", by, "once more").stdout, by
    out = run("chats").stdout.splitlines(); assert len(out) == 2 and any(a["session_id"] in x and "review this" in x for x in out), out
    assert "no chat" in run("run", "--resume", "nothing like it", "x", code=1).stderr
    assert "no model" in run("run", "--model", "nope", "x", code=1).stderr and "effort" in run("run", "--effort", "huge", "x", code=1).stderr
    assert "text or json" in run("run", "--output-format", "xml", "x", code=1).stderr
    assert len(run("chats").stdout.splitlines()) == 2


SCENES += [(joints, {"REAL": "1"})]
SCENES += [chats, search, export, (pictures, {"REAL": "1"}), (terminal, {"REAL": "1"})]


def play(scene):
    f, env = scene if isinstance(scene, tuple) else (scene, {})
    t, l = time.time(), None
    try:
        l = Lumen(**env)
        f(l)
        took = time.time() - t
        l.close()
        left, l = l.left, None
        assert not left, f"{left} processes were left behind"
        return f.__name__, None, took
    except (Exception, SystemExit) as e:
        import traceback
        tb = traceback.extract_tb(e.__traceback__)
        at = next((x.lineno for x in reversed(tb) if x.name == f.__name__), "?")
        return f.__name__, f"line {at}: {type(e).__name__}: {e}", time.time() - t
    finally:
        if l: l.close()


def main():
    from concurrent.futures import ThreadPoolExecutor
    only = sys.argv[2:]
    todo = [s for s in SCENES if not only or (s[0] if isinstance(s, tuple) else s).__name__ in only]
    bad = 0
    with ThreadPoolExecutor(5) as ex:
        for name, err, t in ex.map(play, todo):
            print(f"{'FAIL' if err else 'ok  '} {name}  {t:.1f}s" + (f"\n     {err}" if err else ""), flush=True)
            bad += bool(err)
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
