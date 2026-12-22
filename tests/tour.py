#!/usr/bin/env python3
"""Pictures of every screen, taken in headless sessions side by side.
usage: tour.py bin-dir out-dir [flow ...]"""
import json, os, socket, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor
from stage import Stage

NAV = {"chat": 88, "automations": 130, "instructions": 172, "extensions": 214, "settings": 868}


class Tour(Stage):
    def link(self):
        """A second client: puts the daemon into a state, the window follows."""
        path = self.wait(lambda: next(iter((self.base / "r").glob("lumen-*/lumend.sock")), None), "lumend")
        self.c = socket.socket(socket.AF_UNIX); self.c.connect(str(path)); self.f = self.c.makefile("rw"); self.state = None
        threading.Thread(target=self.listen, daemon=True).start()
        self.send("hello", protocol=2)
    def listen(self):
        try:
            for l in self.f:
                m = json.loads(l)
                if m["frame"] == "state": self.state = m["state"]
                else: print("daemon:", m["message"])
        except (OSError, ValueError): pass
    def send(self, req, **k): self.f.write(json.dumps({"req": req, **k}) + "\n"); self.f.flush()
    def until(self, what, f, t=30): return self.wait(lambda: self.state and f(self.state), what, t)
    def go(self, page): self.click(100, NAV[page])
    def ready(self, mode="ask-first", trust=True):
        self.link(); self.until("model", lambda s: s["connection"]["state"]["state"] == "connected")
        self.send("finish_first_run", mode=mode)
        if trust: self.send("trust", path=str(self.project), yes=True); self.until("trust", lambda s: s["projects"][0]["trust"] == "trusted")
        time.sleep(0.4)
    def chat(self, status):
        """Wait until the newest chat has this status, and look at it from the second client too."""
        self.until("chat " + status, lambda s: s["sessions"] and s["sessions"][0]["status"] == status)
        self.send("open_session", session=self.state["sessions"][0]["id"]); time.sleep(0.5)


def start(s):
    s.click(487, 374); s.click(487, 722); s.shot("03-mode")
    s.link(); s.send("finish_first_run", mode="ask-first"); time.sleep(0.4); s.shot("21-trust")
    s.send("trust", path=str(s.project), yes=True); s.until("trust", lambda x: x["projects"][0]["trust"] == "trusted"); time.sleep(0.3); s.shot("11-new")
    s.click(925, 28); s.shot("13-new-context"); s.key("Escape")
    s.key("k", "ctrl"); s.shot("20-command"); s.type("guard"); s.shot("20-command-found"); s.key("Escape")
    (s.project / ".lumen/automations/check-rm.sh").write_text("#!/bin/sh\nexit 0\n")
    s.until("changed", lambda x: x["projects"][0]["trust"] == "changed"); time.sleep(0.4); s.shot("21-changed")


def story(s):
    s.ready()
    s.click(700, 830); s.type("/"); s.shot("11-slash"); s.key("BackSpace"); s.type("Compare with @s"); s.shot("11-files")
    s.key("a", "ctrl"); s.type("Sessions expire after an hour even while someone is active. Find out why and fix it."); s.key("Return")
    s.chat("waiting"); s.shot("12-edit")
    ask = [i for i in s.state["session"]["items"] if i["item"] == "ask"][-1]
    s.send("answer", session=s.state["session"]["id"], ask=ask["id"], answer="always"); time.sleep(0.6); s.chat("waiting"); s.shot("12-command")
    ask = [i for i in s.state["session"]["items"] if i["item"] == "ask"][-1]
    s.send("answer", session=s.state["session"]["id"], ask=ask["id"], answer="allow"); s.chat("idle"); s.shot("11-done")
    s.click(1396, 28); s.shot("13-context")
    s.click(1200, 104); s.shot("13-open")
    s.click(928, 28); s.shot("14-changes")
    s.key("Escape"); s.key("Escape")
    s.click(700, 830); s.type("Read the .env file"); s.key("Return"); time.sleep(0.5); s.chat("waiting")
    ask = [i for i in s.state["session"]["items"] if i["item"] == "ask"][-1]
    s.send("answer", session=s.state["session"]["id"], ask=ask["id"], answer="allow"); time.sleep(0.6); s.chat("waiting"); s.shot("12-keys")
    ask = [i for i in s.state["session"]["items"] if i["item"] == "ask"][-1]
    s.send("answer", session=s.state["session"]["id"], ask=ask["id"], answer="deny"); s.chat("idle"); s.shot("12-denied")


def library(s):
    s.ready()
    s.go("instructions"); s.shot("15-list")
    s.click(560, 140); s.type("app/api.py"); s.shot("15-path")
    s.click(400, 640); s.shot("15-editor")
    s.go("extensions"); s.shot("18-list"); s.click(400, 150); s.shot("18-page")
    for i, n in enumerate(["models", "permissions", "sandbox", "servers", "folders"]):
        s.go("settings"); s.click([305, 380, 470, 555, 640][i], 122); s.shot(f"19-{n}")


def autos(s):
    s.ready(mode="work-in-folder")
    s.send("send", session=None, text="Sessions expire", now=False); s.chat("idle")
    s.go("automations"); s.shot("16-list")
    s.send("open_session", session=""); auto = str(s.project / ".lumen/automations/guard-rm.toml")
    s.key("k", "ctrl"); s.type("guard rm"); s.key("Return"); time.sleep(0.4); s.shot("17-flow")
    s.click(884, 36); s.shot("17-file"); s.click(1333, 36); s.shot("17-test"); s.click(403, 619); s.shot("17-run")


def narrow(s):
    s.ready(mode="work-in-folder")
    s.send("send", session=None, text="Sessions expire", now=False); s.chat("idle")
    s.key("k", "ctrl"); s.type("Sessions"); s.key("Return"); time.sleep(0.4); s.shot("n-chat")
    s.key("k", "ctrl"); s.type("see the context"); s.key("Return"); time.sleep(0.4); s.shot("n-context"); s.key("Escape"); print("servers", s.state["servers"])
    s.key("k", "ctrl"); s.type("guard rm"); s.key("Return"); time.sleep(0.4); s.shot("n-automation")


def typing(s):
    """Cyrillic, several lines, wrapping, selection, undo, paste."""
    s.ready(); s.click(700, 820)
    s.type("Привет, мир! Проверь, почему сессия истекает раньше времени, и поправь это так, чтобы активные пользователи не вылетали каждый час посреди работы.")
    s.key("Return", "shift"); s.type("Вторая строка 👍"); s.key("Return", "shift"); s.type("третья")
    s.shot("e-text")
    s.key("Up", "shift"); s.key("Left", "shift", "ctrl"); s.shot("e-select")
    s.key("x", "ctrl"); s.key("z", "ctrl"); s.key("End", "ctrl"); s.key("v", "ctrl"); s.shot("e-paste")
    s.key("a", "ctrl"); s.type("Прочитай ноту"); s.key("Return"); s.chat("idle")
    got = [i["text"] for i in s.state["session"]["items"] if i["item"] == "user"]
    assert got == ["Прочитай ноту"], got


def seed_long(s):
    """A chat of 3000 rows on disk, and a daemon that is already running."""
    d = s.base / "h/data/chats"; d.mkdir(parents=True)
    items = []
    for i in range(1000):
        items += [{"item": "user", "text": f"Question {i}: why does the session expire?"},
                  {"item": "tool", "id": i + 1, "verb": "Read", "target": f"src/file_{i}.rs", "count": "", "tag": "", "state": "done", "started_ms": 1, "took_ms": 5, "detail": {"kind": "text", "text": "Lines 1 to 20"}, "job": None},
                  {"item": "text", "text": f"Answer {i}. It counts from login, not from the last request. " * 3 + "\n\n- one\n- `two`"}]
    (d / "00000000000000000001.json").write_text(json.dumps({"id": "00000000000000000001", "title": "A long chat", "project": str(s.project), "items": items}))
    s.daemon = s.run([s.bins + "/lumend", "--demo"])
    s.wait(lambda: next(iter((s.base / "r").glob("lumen-*/lumend.sock")), None), "lumend"); time.sleep(0.5)
    s.t0 = time.time()


def long(s):
    s.ready(); s.key("k", "ctrl"); s.type("a long"); t = time.time(); s.key("Return"); s.shot("l-end")
    cpu = lambda: sum(map(int, open(f"/proc/{s.app.pid}/stat").read().rsplit(")", 1)[1].split()[11:13]))
    a, t = cpu(), time.time()
    s.mouse.move(700, 400)
    for i in range(120): s.mouse.wheel(-60); time.sleep(1 / 60)
    print(f"scrolling 2 s of 3000 rows: {(cpu() - a) * 10} ms of CPU in {time.time() - t:.1f} s")
    s.shot("l-up")
    a = cpu(); time.sleep(3); print(f"idle: {(cpu() - a) * 10} ms of CPU in 3 s")
    print(f"window open {s.opened:.2f} s after its start, with lumend running")


def portal(s):
    """A bus and the real xdg-desktop-portal of its own; a script answers instead of a file manager."""
    b = s.base; bus = f"unix:path={b}/bus"
    (b / "bus.conf").write_text(f'<busconfig><type>session</type><listen>{bus}</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
    (b / "pick").write_text(f'#!/bin/sh\necho "$1 $2 $3" >> {b}/asked\ncat {b}/answer > "$5" 2>/dev/null\nexit 0\n'); (b / "pick").chmod(0o755)
    for n, t in {"xdg-desktop-portal/portals.conf": "[preferred]\ndefault=none\norg.freedesktop.impl.portal.FileChooser=termfilechooser\n",
                 "xdg-desktop-portal-termfilechooser/config": f"[filechooser]\ncmd={b}/pick\ndefault_dir=/tmp\ncreate_help_file=0\n"}.items():
        (b / "c" / n).parent.mkdir(parents=True); (b / "c" / n).write_text(t)
    main, chooser, dir = os.environ["PORTALS"].split()
    s.env |= {"XDG_CONFIG_HOME": str(b / "c"), "XDG_CURRENT_DESKTOP": "sway", "XDG_DESKTOP_PORTAL_DIR": dir, "DBUS_SESSION_BUS_ADDRESS": bus}
    s.run(["dbus-daemon", f"--config-file={b}/bus.conf", "--nofork"]); s.wait(lambda: (b / "bus").exists(), "the bus")
    s.run([chooser]); time.sleep(0.3); s.run([main])
    s.wait(lambda: "org.freedesktop.portal.Desktop" in s.tool("busctl", f"--address={bus}", "list").stdout, "the portal", 40)


def folder(s):
    """Open a folder with the system's window: from the empty page, New chat, and the sidebar."""
    asked = lambda: (s.base / "asked").read_text().splitlines() if (s.base / "asked").exists() else []
    one, two = s.base / "code/Мой проект", s.base / "code/two"; one.mkdir(parents=True); two.mkdir()
    answer = s.base / "answer"; answer.write_text("")
    s.link(); s.until("state", lambda x: x["first_run"])
    s.send("finish_first_run", mode="ask-first"); time.sleep(0.5); s.shot("f-empty")
    s.click(840, 470); s.wait(lambda: len(asked()) == 1, "the folder window"); time.sleep(0.5); s.shot("f-cancelled")
    assert asked() == ["0 1 0"], asked()
    assert not s.state["projects"]
    answer.write_text(str(one))
    s.key("n", "ctrl"); s.until("New chat opens a folder", lambda x: [p["path"] for p in x["projects"]] == [str(one)]); time.sleep(0.4); s.shot("f-opened")
    answer.write_text(str(two)); n = len(asked())
    s.key("k", "ctrl"); s.type("open folder"); s.key("Return")
    s.until("a second folder", lambda x: {p["path"] for p in x["projects"]} == {str(one), str(two)}); time.sleep(0.4); s.shot("f-second")
    s.key("n", "ctrl"); time.sleep(0.6); assert len(asked()) == n + 1, "New chat asked for a folder again"


def no_portal(s):
    """Nothing to pick with: the line for typing a path opens and says why."""
    one = s.base / "code/one"; one.mkdir(parents=True)
    s.link(); s.until("state", lambda x: x["first_run"]); s.send("finish_first_run", mode="ask-first"); time.sleep(0.5)
    s.click(840, 470); time.sleep(1); s.shot("f-no-portal")
    s.type(str(one)); s.key("Return"); s.until("a typed path", lambda x: [p["path"] for p in x["projects"]] == [str(one)])


def models(s):
    """The model menu: finding, choosing by keyboard and mouse, effort, favourites, hiding."""
    from gateway import Gateway
    g = Gateway(); s.ready()
    s.send("connect", endpoint=g.url, key="k", use_env=False)
    c = lambda x: x["connection"]
    s.until("the list", lambda x: c(x)["model"] == "cc/claude-opus-5-6"); time.sleep(0.4)
    marked = lambda x, k: [m["id"] for m in c(x)["models"] if m[k]]
    s.click(640, 853); s.shot("m-menu")
    s.type("fable claude/"); s.shot("m-found"); s.key("Return")
    s.until("chosen by keyboard", lambda x: c(x)["model"] == "claude/claude-fable-5-2")
    s.click(640, 853); s.type("opus-5-6"); time.sleep(0.2)
    s.shot("m-two"); s.click(1021, 606); s.until("starred", lambda x: marked(x, "starred") == ["cc/claude-opus-5-6"])
    s.key("a", "ctrl"); s.type("gemini"); time.sleep(0.2); s.shot("m-gemini"); s.click(1053, 752); s.until("hidden", lambda x: marked(x, "hidden") == ["auto/gemini"])
    s.shot("m-none"); s.key("a", "ctrl"); s.key("BackSpace"); s.shot("m-marked")
    s.click(1030, 319); s.key("Up"); s.shot("m-hidden")
    s.key("Escape"); s.click(850, 853); s.shot("m-effort"); s.click(850, 677); s.until("effort", lambda x: c(x)["effort"] == "high")
    s.type("Hello"); s.key("Return"); s.chat("idle"); s.shot("m-said")
    assert g.asked[-1]["reasoning_effort"] == "high" and g.asked[-1]["model"] == "claude/claude-fable-5-2", g.asked[-1]
    s.go("settings"); s.click(305, 122); s.shot("m-settings")


def old_daemon(s):
    """`lumend` from before an update is running: the window replaces it."""
    s.old = s.run([os.environ["OLD_LUMEND"], "--demo"])
    s.wait(lambda: next(iter((s.base / "r").glob("lumen-*/lumend.sock")), None), "the old lumend"); time.sleep(1)


def update(s):
    assert s.old.wait(5) == 0
    s.link(); s.until("the new lumend", lambda x: x["protocol"] == 2); s.shot("u-open")


def menus(s):
    """Menus close after a choice made with the mouse, after a click outside, and on their own button."""
    from gateway import Gateway
    g = Gateway(); s.ready()
    s.send("connect", endpoint=g.url, key="k", use_env=False)
    c = lambda x: x["connection"]
    s.until("the list", lambda x: c(x)["model"] == "cc/claude-opus-5-6"); time.sleep(0.4)
    s.shot("c-closed"); closed = s.look(BOX)
    MODEL, EFFORT, MODE = (640, 853), (790, 853), (530, 853)
    for name, at in {"mode": MODE, "model": MODEL, "effort": EFFORT}.items():
        s.click(*at); s.mouse.move(1300, 500); time.sleep(0.2); s.shot("c-" + name); assert s.look(BOX) != closed, name + " did not open"
        s.click(1300, 500); time.sleep(0.2); assert s.look(BOX) == closed, name + " stays after a click outside"
        s.click(*at); s.click(*at); s.mouse.move(1300, 500); time.sleep(0.2); assert s.look(BOX) == closed, name + " stays after a click on its button"
        s.click(*at); s.key("Escape"); s.mouse.move(1300, 500); time.sleep(0.2); assert s.look(BOX) == closed, name + " stays after Escape"
    s.click(*EFFORT); s.click(820, 640); s.until("effort", lambda x: c(x)["effort"] == "medium"); s.mouse.move(1300, 500); time.sleep(0.2); s.shot("c-chosen")
    s.click(*MODEL); s.click(690, 393); s.until("model", lambda x: c(x)["model"] == "cc/claude-sonnet-5-6"); s.mouse.move(1300, 500); time.sleep(0.2); s.shot("c-model-chosen")
    s.go("instructions"); time.sleep(0.2); page = s.look(TOP); s.click(1372, 62); time.sleep(0.2); s.shot("c-new"); assert s.look(TOP) != page
    s.click(1425, 880); s.mouse.move(1425, 885); time.sleep(0.2); assert s.look(TOP) == page, "New stays"


# Where the menus of the message box appear, and those at the top of a page.
BOX, TOP = "480,300 720x480", "1000,90 400x200"


def copying(s):
    """Text can be selected with the mouse and copied, over several messages too."""
    s.ready(mode="work-in-folder")
    paste = lambda: s.tool("wl-paste", "-n").stdout
    s.send("send", session=None, text="Sessions expire", now=False); s.chat("idle"); s.click(100, 322); time.sleep(0.5); s.shot("s-chat")
    said = [i for i in s.state["session"]["items"]]
    # Everything from the first visible line to the last.
    s.mouse.drag(484, 200, 1190, 770); time.sleep(0.2); s.shot("s-all"); s.key("c", "ctrl"); time.sleep(0.2)
    got = paste(); print(repr(got[:300])); last = [i["text"] for i in said if i["item"] == "text"][-1]
    assert len(got) > 100, got
    words = [w for w in last.replace("`", "").replace("*", "").split()][:4]; assert " ".join(words) in got.replace("\n", " "), (words, got)
    assert s.tool("wl-paste", "-n", "-p").stdout == got, "the middle button"
    # A double click takes a word, and the composer keeps its own copying.
    s.click(700, 830); s.type("typed words"); s.key("a", "ctrl"); s.key("c", "ctrl"); assert paste() == "typed words", paste()
    s.go("settings"); s.click(470, 122); time.sleep(0.3); s.click(330, 186, 2); s.shot("s-word"); s.key("c", "ctrl"); time.sleep(0.2); print("word:", paste()); assert paste() in s.WORDS, paste()
    s.go("settings"); s.click(470, 122); s.click(330, 186, 3); s.key("c", "ctrl"); time.sleep(0.2); assert paste().startswith("Commands run in"), paste()


def moving(s):
    """Pictures in the middle of the movement, and rest after it."""
    s.ready(mode="work-in-folder"); s.send("send", session=None, text="Sessions expire", now=False); s.chat("idle"); time.sleep(1)
    s.click(100, 322); time.sleep(0.6)
    cpu = lambda: sum(map(int, open(f"/proc/{s.app.pid}/stat").read().rsplit(")", 1)[1].split()[11:13]))
    def film(name, act, n=6):
        act()
        for i in range(n): s.tool("grim", str(s.out / f"v-{name}-{i}.png"))
        time.sleep(0.5); s.shot(f"v-{name}-end")
        frames = {(s.out / f"v-{name}-{i}.png").read_bytes() for i in range(n)}; print(name, "different frames:", len(frames)); assert len(frames) > 1, name + " jumps"
    press = lambda x, y: lambda: s.mouse.click(x, y)
    film("panel", press(1396, 28)); film("part", press(1200, 104)); film("panel-out", press(1396, 28))
    film("menu", press(530, 853)); film("menu-out", press(1300, 500)); film("page", press(100, NAV["settings"])); film("tab", press(380, 122))
    s.mouse.move(700, 500); time.sleep(1); a = cpu(); time.sleep(3); rest = (cpu() - a) * 10; print(f"at rest: {rest} ms of CPU in 3 s"); assert rest < 200, rest


FLOWS = {"menus": (menus, {}), "copying": (copying, {}), "moving": (moving, {"LUMEN_REDUCED_MOTION": "0", "LUMEN_DEMO_PACE": "1"}), "models": (models, {}), **({"update": (update, {"before": old_daemon})} if "OLD_LUMEND" in os.environ else {}), "folder": (folder, {"before": portal, "args": ()}), "no_portal": (no_portal, {"args": ()}), "typing": (typing, {}), "long": (long, {"before": seed_long}), "start": (start, {}), "story": (story, {}), "library": (library, {}), "autos": (autos, {}), "narrow": (narrow, {"w": 760})}


def play(name):
    f, kw = FLOWS[name]
    t = time.time(); s = Tour(sys.argv[1], sys.argv[2], **kw)
    try: f(s); return f"ok   {name} {time.time() - t:.0f}s"
    except (Exception, SystemExit) as e: return f"FAIL {name}: {type(e).__name__} {str(e)[:160]} … {str(e)[-600:]}"
    finally:
        log = (s.base / "log").read_text()
        if os.environ.get("DBG"): print("\n".join(l for l in log.splitlines() if "DBG" in l)[:6000])
        if "panicked" in log: print(name, log[log.index("panicked") - 80:][:900])
        s.close()


if __name__ == "__main__":
    with ThreadPoolExecutor(5) as ex:
        for r in ex.map(play, sys.argv[3:] or FLOWS): print(r, flush=True)
