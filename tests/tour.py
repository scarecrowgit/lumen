#!/usr/bin/env python3
"""Pictures of every screen, taken in headless sessions side by side.
usage: tour.py bin-dir out-dir [flow ...]"""
import http.server, json, os, signal, socket, struct, subprocess, sys, threading, time, zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from stage import Stage

NAV = {"chat": 88, "automations": 130, "instructions": 172, "extensions": 214, "settings": 868}


class Tour(Stage):
    def link(self):
        """A second client: puts the daemon into a state, the window follows."""
        path = self.wait(lambda: next(iter((self.base / "r").glob("lumen-*/lumend.sock")), None), "lumend")
        self.c = socket.socket(socket.AF_UNIX); self.c.connect(str(path)); self.f = self.c.makefile("rw"); self.state = None
        threading.Thread(target=self.listen, daemon=True).start()
        self.send("hello", protocol=4)
    def listen(self):
        try:
            for l in self.f:
                m = json.loads(l)
                if m["frame"] == "state": self.state = m["state"]
                elif m["frame"] == "error": print("daemon:", m["message"])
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
    # The field follows the caret at once, both ways: a long paste shows its end, Ctrl+Home its beginning.
    s.key("a", "ctrl"); subprocess.run(["wl-copy", "\n".join(f"line {i}" for i in range(400))], env=s.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(0.2)
    s.key("v", "ctrl"); time.sleep(0.4); end = s.look(FIELD); s.shot("e-long"); s.key("Home", "ctrl"); time.sleep(0.3); top = s.look(FIELD); s.key("Down"); time.sleep(0.3); assert s.look(FIELD) == top != end, "the beginning is not in view"
    s.key("End", "ctrl"); time.sleep(0.3); assert s.look(FIELD) == end, "the end is not in view"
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
    """A `lumend` from before an update is running: this one speaks protocol 1 and knows `quit`."""
    h = 0xcbf29ce484222325
    for b in s.env["LUMEN_HOME"].encode(): h = (h ^ b) * 0x100000001b3 % 2 ** 64
    path = s.base / f"r/lumen-{h % 2 ** 32:08x}"; path.mkdir(mode=0o700)  # `paths::runtime`
    l = socket.socket(socket.AF_UNIX); l.bind(str(path / "lumend.sock")); l.listen(); s.asked = []
    def serve():
        while "quit" not in s.asked:
            c, _ = l.accept(); f = c.makefile("rw"); f.write('{"frame":"state","state":{"protocol":1,"sessions":[]}}\n'); f.flush()
            for line in f:
                s.asked.append(json.loads(line)["req"])
                if s.asked[-1] == "quit": break
            if "quit" in s.asked: l.close(); (path / "lumend.sock").unlink()
            f.close(); c.close()
    s.old = threading.Thread(target=serve, daemon=True); s.old.start()


def update(s):
    s.old.join(5); assert "quit" in s.asked, s.asked
    s.link(); s.until("the new lumend", lambda x: x["protocol"] == 3); s.shot("u-open")


def quick(s):
    """What is typed after Ctrl+K belongs to the command menu, however busy the window is."""
    s.ready(); s.click(700, 830); lost = []; busy = threading.Event(); stop = []
    def wiggle():
        # The rows under the mouse light up in turn: every frame is a new one.
        while busy.wait() and not stop:
            for y in (88, 130): s.mouse.move(100, y); time.sleep(0.004)
    t = threading.Thread(target=wiggle, daemon=True); t.start()
    for i in range(12):
        busy.set(); time.sleep(0.05)
        # Held for as long as a hand holds it: letting go draws the window and hides the fault.
        s.tool("wtype", "-M", "ctrl", "-P", "k", "-s", "70", "-p", "k", "-m", "ctrl"); busy.clear(); s.type(f"w{i}"); s.key("Escape"); s.key("Escape")
        s.click(700, 830); s.type("z"); s.key("a", "ctrl"); s.key("c", "ctrl"); got = s.tool("wl-paste", "-n").stdout; s.key("BackSpace")
        if got != "z": lost.append(got)
    stop.append(1); busy.set(); t.join(5)
    assert not lost, f"typed into the chat: {lost}"
    # Ctrl+N out of the menu: the new chat is there to be seen, not under it.
    s.key("a", "ctrl"); s.key("BackSpace"); time.sleep(0.2); page = s.look("250,60 1100x700"); s.key("k", "ctrl"); time.sleep(0.2); assert s.look("250,60 1100x700") != page
    s.key("n", "ctrl"); time.sleep(0.4); assert s.look("250,60 1100x700") == page, "the menu stays over the new chat"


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
BOX, TOP, FIELD = "480,300 720x480", "1000,90 400x200", "510,630 200x190"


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


def drafts(s):
    """Nothing typed is lost: Escape, another file, another automation, stopping with a queue."""
    s.ready()
    s.click(700, 830); s.type("A careful message about @s"); time.sleep(0.2); open_menu = s.look(BOX); s.key("Escape"); time.sleep(0.2); assert s.look(BOX) != open_menu, "the menu stays"
    s.type("tore"); s.key("Escape"); s.key("a", "ctrl"); s.key("c", "ctrl"); got = s.tool("wl-paste", "-n").stdout; assert got == "A careful message about @store", got
    s.key("BackSpace")
    # An instruction with unsaved text gives way to nothing.
    mine = s.base / "h/config/AGENTS.md"; was = mine.read_text()
    s.key("k", "ctrl"); s.type("how i"); s.key("a", "ctrl"); s.type("AGENTS"); s.key("Return"); time.sleep(0.4); s.click(1100, 600); s.key("End", "ctrl"); s.type("MY DRAFT")
    s.key("k", "ctrl"); s.type("frontend"); s.key("Return"); time.sleep(0.4); s.shot("d-file"); s.key("s", "ctrl")
    s.wait(lambda: "MY DRAFT" in mine.read_text(), "the draft was kept and saved", 5); assert was in mine.read_text() or was.strip() in mine.read_text()
    s.key("Escape"); s.key("Escape")
    # The same for an automation, and Ctrl+S wherever the focus is.
    audit = s.project / ".lumen/automations/dependency-audit.toml"
    s.key("k", "ctrl"); s.type("dependency"); s.key("Return"); time.sleep(0.4); s.click(1250, 208); s.key("End", "ctrl"); s.type(" DRAFT"); time.sleep(0.2)
    s.key("k", "ctrl"); s.type("guard rm"); s.key("Return"); time.sleep(0.4); s.shot("d-auto"); assert "DRAFT" not in audit.read_text()
    s.click(700, 700); s.key("s", "ctrl"); s.wait(lambda: "DRAFT" in audit.read_text(), "the automation was kept and saved", 5)
    s.key("k", "ctrl"); s.type("guard rm"); s.key("Return"); time.sleep(0.4); s.shot("d-other")
    # What waited in the queue comes back into the field.
    s.send("send", session=None, text="Run something slow", now=False); time.sleep(1); s.send("set_mode", session=s.state["sessions"][0]["id"], mode="work-in-folder")
    s.click(100, 322); time.sleep(0.3); s.send("open_session", session=s.state["sessions"][0]["id"]); s.until("open", lambda x: x["session"]["id"])
    s.type("later one"); s.key("Return"); s.type("later two"); s.key("Return"); s.until("two wait", lambda x: len(x["session"]["queue"]) == 2); time.sleep(0.2)
    s.click(1172, 853); s.until("stopped", lambda x: x["session"]["status"] == "idle"); time.sleep(0.3); s.shot("d-queue")
    s.key("a", "ctrl"); s.key("c", "ctrl"); got = s.tool("wl-paste", "-n").stdout; assert got == "later one\n\nlater two", got


def asking(s):
    """The trust dialog has the keyboard; folders that are not open can be reviewed; an automation that is off for want of trust says so."""
    s.click(487, 374); s.click(487, 722); s.link(); s.send("finish_first_run", mode="ask-first"); time.sleep(0.6); s.shot("t-dialog")
    s.type("hello"); s.key("Return"); s.key("n", "ctrl"); s.key("k", "ctrl"); s.type("x"); s.key("Return"); time.sleep(0.6)
    assert not s.state["sessions"], "typing under the dialog was sent"
    assert s.state["projects"][0]["trust"] == "new"
    # Tab walks inside of it and Enter presses its buttons: five links, then "Trust folder".
    for _ in range(6): s.key("Tab")
    s.shot("t-tab"); s.key("Return"); s.until("trusted with the keyboard", lambda x: x["projects"][0]["trust"] == "trusted"); time.sleep(0.5); s.shot("t-trusted")
    s.type("typed after it"); s.key("a", "ctrl"); s.key("c", "ctrl"); got = s.tool("wl-paste", "-n").stdout; assert got == "typed after it", got
    two = s.base / "h/code/two"; (two / ".lumen/automations").mkdir(parents=True); (two / ".lumen/automations/x.toml").write_text('name = "X"\n[when]\nmanual = true\n[[do]]\ntype = "shell"\nrun = "echo hi"\n')
    s.send("open_project", path=str(two)); s.send("trust", path=str(two), yes=False); s.send("open_project", path=str(s.project)); s.until("declined", lambda x: any(p["trust"] == "declined" for p in x["projects"]))
    s.go("settings"); s.click(640, 122); time.sleep(0.3); page = s.look(TOP); s.click(1360, 358); time.sleep(0.3); s.shot("t-review"); assert s.look(TOP) != page, "Review opens nothing"
    s.click(463, 340)
    s.until("trusted from the settings", lambda x: all(p["trust"] == "trusted" for p in x["projects"]), 5)


def rules(s):
    """Typing into a rule, clearing it and typing another, with the daemon answering all the while."""
    s.ready(); s.send("set_rules", rules=[{"folder": "", "action": "command", "matches": m, "decision": "allow"} for m in ("cargo test", "git status", "ls")])
    now = lambda x: [r["matches"] for r in x["rules"]]; s.until("rules", lambda x: len(x["rules"]) == 3); time.sleep(0.3)
    s.go("settings"); s.click(380, 122); s.click(870, 271); s.key("End"); s.tool("wtype", "-d", "9", " --lib --workspace --all-features --locked"); time.sleep(0.5); s.shot("r-typed"); print("rules:", now(s.state))
    s.until("typed fast", lambda x: now(x) == ["cargo test --lib --workspace --all-features --locked", "git status", "ls"], 5)
    s.key("a", "ctrl"); s.key("BackSpace"); s.until("cleared", lambda x: now(x) == ["git status", "ls"], 5); time.sleep(0.4); s.shot("r-cleared")
    s.tool("wtype", "-d", "9", "git diff"); s.until("typed again", lambda x: now(x) == ["git diff", "git status", "ls"], 5)
    # A change from elsewhere still shows.
    seen = s.look("700,250 700x120"); s.send("set_rules", rules=[{"folder": "", "action": "command", "matches": "make", "decision": "block"}]); time.sleep(0.5); s.shot("r-other"); assert s.look("700,250 700x120") != seen


def far(s):
    """The arrows never leave the visible part of the command menu."""
    s.ready(); s.key("k", "ctrl"); time.sleep(0.3); top = s.look("420,262 620x140")
    for _ in range(14): s.key("Down")
    s.shot("k-down"); assert s.look("420,262 620x140") != top, "the list does not follow"
    s.key("Return"); time.sleep(0.4); s.shot("k-opened")


def heavy(s):
    """Everything long or odd a model may write."""
    s.ready(); s.key("k", "ctrl"); s.type("heavy"); s.key("Return"); time.sleep(2); s.shot("h-end")
    assert len(set(s.look("480,80 700x600")[20:])) > 20, "the chat is not open"
    # Nothing runs out of the column: the strip to the right of it is empty.
    assert len(set(s.look("1230,80 200x700")[20:])) < 4, "something runs over the edge"
    s.mouse.move(700, 400)
    for _ in range(40): s.mouse.wheel(-400); time.sleep(0.012)
    time.sleep(0.3); s.shot("h-top")
    for _ in range(4): s.mouse.wheel(150); time.sleep(0.012)
    time.sleep(0.3); s.shot("h-table")
    s.mouse.drag(484, 80, 1190, 770); s.key("c", "ctrl"); time.sleep(0.2); got = s.tool("wl-paste", "-n").stdout
    assert "app/api.py\t120\t" in got and "|---" not in got and "~~" not in got, got


MARKDOWN = """# A heading
Text with **bold**, *italic*, `code`, ~~struck~~ and a [link](https://example.com/a?b=1).

| File | Lines | What it does |
|---|---:|---|
| `app/api.py` | 120 | Takes requests and checks the session, and this is a long text that has to wrap |
| store.py | 8 | Keeps |

1. First
   - nested `one`
     - third level
2. Second

- [ ] to do
- [x] done

> A quote of
> two lines

```rust
fn main() { let very_long_line = "%s"; }
\tprintln!("tab");
```

Конец. 👩‍👩‍👧‍👦 漢字""" % ("a" * 100)


def seed_heavy(s):
    d = s.base / "h/data/chats"; d.mkdir(parents=True)
    items = [{"item": "user", "text": "A very " + "long " * 60 + "message\n\nand " + "x" * 300}, {"item": "text", "text": MARKDOWN},
             {"item": "tool", "id": 1, "verb": "Ran", "target": "echo " + "y" * 400, "count": "", "tag": "network", "state": "failed", "started_ms": 1, "took_ms": 754321, "detail": {"kind": "text", "text": "line\t|\n" * 5}, "job": None},
             {"item": "tool", "id": 2, "verb": "Read", "target": "src/" + "deep/" * 40 + "file.rs", "count": "+1200 −300", "tag": "", "state": "done", "started_ms": 1, "took_ms": 5, "detail": {"kind": "none"}, "job": None},
             {"item": "blocked", "target": "rm -rf " + "z/" * 100, "reason": "A long reason " * 20, "by_name": "Guard rm", "by_path": ""}, {"item": "note", "text": "It failed: " + "error text " * 30}, {"item": "text", "text": "Unclosed ```code and **bold"}]
    (d / "00000000000000000002.json").write_text(json.dumps({"id": "00000000000000000002", "title": "Heavy " + "chat " * 40, "project": str(s.project), "items": items}))
    s.daemon = s.run([s.bins + "/lumend", "--demo"]); s.wait(lambda: next(iter((s.base / "r").glob("lumen-*/lumend.sock")), None), "lumend")


def back(s):
    """The row under a message of the user's: copy, edit in place, rewind with a word about the files, undo, branch."""
    s.ready(mode="work-in-folder"); api = s.project / "app/api.py"; was = api.read_text(); mine = lambda x: [i["text"] for i in x["session"]["items"] if i["item"] == "user"]; quiet = lambda x: x["session"]["status"] == "idle"
    paste = lambda: s.tool("wl-paste", "-n").stdout
    s.send("send", session=None, text="hello one", now=False); s.chat("idle"); id = s.state["sessions"][0]["id"]
    s.send("send", session=id, text="hello two", now=False); s.until("two", lambda x: len(mine(x)) == 2 and quiet(x)); s.click(100, 322); time.sleep(0.6); s.mouse.move(700, 100); time.sleep(0.3)
    # The icons: seen only with the mouse over the message. From the right: copy, edit, rewind, branch.
    # `up`: how much higher the message stands with the line about a rewind above the field.
    icon = lambda n, up=0: (s.mouse.move(1140, 423 - up), time.sleep(0.2), s.click(1185 - 30 * n, 461 - up))
    bare = s.look("1080,448 120x26"); s.mouse.move(1140, 423); time.sleep(0.3); s.shot("b-row"); assert s.look("1080,448 120x26") != bare, "no icons under the mouse"
    icon(0); assert paste() == "hello two", paste()
    icon(1); time.sleep(0.3); s.shot("b-edit"); s.key("a", "ctrl"); s.type("hello changed"); s.key("Return"); s.until("sent again", lambda x: mine(x) == ["hello one", "hello changed"] and quiet(x)); time.sleep(0.6); s.shot("b-edited")
    # Escape leaves the message alone.
    icon(1, 40); s.type(" not this"); s.key("Escape"); time.sleep(0.4); assert mine(s.state) == ["hello one", "hello changed"]
    s.click(1166, 760); s.until("undone", lambda x: mine(x) == ["hello one", "hello two"] and quiet(x)); time.sleep(0.4)
    # With edits since, it asks first, where it can be seen. The text comes back into the field.
    s.send("rewind", session=id, item=0, files=False, text="Sessions expire after an hour"); s.until("edited", lambda x: x["session"]["edited"] and x["session"]["items"][-1]["item"] == "text" and quiet(x)); assert api.read_text() != was; time.sleep(0.5)
    s.click(700, 830); s.type("/rewind"); s.key("Return"); time.sleep(0.5); s.shot("b-ask"); assert mine(s.state), "it did not ask"
    s.click(962, 174); s.until("empty", lambda x: not x["session"]["items"]); assert api.read_text() == was; time.sleep(0.4); s.shot("b-empty")
    s.key("a", "ctrl"); s.key("c", "ctrl"); assert paste() == "Sessions expire after an hour", paste()
    s.key("Return"); s.until("again", lambda x: x["session"]["edited"] and x["session"]["items"][-1]["item"] == "text" and quiet(x)); time.sleep(0.4)
    # A branch: another chat, the text in the field, the old chat as it was.
    s.send("send", session=id, text="hello last", now=False); s.until("last", lambda x: mine(x)[-1] == "hello last" and quiet(x)); time.sleep(0.6); icon(3); s.until("a branch", lambda x: len(x["sessions"]) == 2); time.sleep(0.6); s.shot("b-branch")
    s.key("a", "ctrl"); s.key("c", "ctrl"); assert paste() == "hello last", paste(); assert mine(s.state)[-1] == "hello last"


def small(s):
    """A narrow window: words stay whole, a menu hangs under its button, no button without a use."""
    s.ready(); s.click(32, 172); time.sleep(0.3); s.shot("w-library")
    assert len(set(s.look("328,322 60x18")[20:])) < 4, "a word of the KIND column is broken in two"
    s.click(688, 112); time.sleep(0.3); s.shot("w-menu"); new = s.look("668,98 40x28")[20:]; assert sum(b > 200 for b in new) > len(new) / 3, "the menu covers its button"
    s.key("Escape"); s.key("k", "ctrl"); s.type("review changes"); s.key("Return"); time.sleep(0.4); s.shot("w-changes")
    assert len(set(s.look("664,20 30x28")[20:])) < 4, "a panel over the page offers to be wider"


def untrusted(s):
    """The switch of an automation that is off for want of trust asks for trust. It does not edit the file."""
    s.link(); s.until("model", lambda x: x["connection"]["state"]["state"] == "connected"); s.send("finish_first_run", mode="ask-first"); s.send("trust", path=str(s.project), yes=False)
    s.until("declined", lambda x: x["projects"][0]["trust"] == "declined"); time.sleep(0.4); s.go("automations"); time.sleep(0.3)
    f = s.project / ".lumen/automations/guard-rm.toml"; was = f.read_text(); page = s.look(TOP); s.click(1379, 392); time.sleep(0.5); s.shot("x-asked")
    assert f.read_text() == was, "the file was edited"; assert s.look(TOP) != page, "nothing asks for trust"


def address(s):
    """An address that answers with something else is not called one that does not answer."""
    class Page(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_GET(self): self.send_response(200); self.send_header("content-length", "6"); self.end_headers(); self.wfile.write(b"<html>")
    h = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page); threading.Thread(target=h.serve_forever, daemon=True).start()
    s.link(); s.until("a state", lambda x: x["protocol"]); s.send("finish_first_run", mode="ask-first")
    s.send("connect", endpoint=f"http://127.0.0.1:{h.server_port}", key="k", use_env=False); s.until("refused", lambda x: x["connection"]["state"]["state"] == "unreachable")
    s.go("settings"); time.sleep(0.4); s.shot("y-address"); s.mouse.drag(299, 462, 600, 505); s.key("c", "ctrl"); time.sleep(0.2); got = s.tool("wl-paste", "-n").stdout; h.shutdown()
    assert "does not work as a model endpoint" in got and "No answer" not in got, got


def gone(s):
    """`lumend` dies: the window says so, starts it again when asked, and goes on where it was."""
    s.ready(); s.send("send", session=None, text="hello", now=False); s.chat("idle"); s.click(100, 322); time.sleep(1.2)
    for p in Path("/proc").glob("[0-9]*"):
        try:
            if str(s.base).encode() in (p / "environ").read_bytes() and b"/lumend" in (p / "cmdline").read_bytes(): os.kill(int(p.name), signal.SIGKILL)
        except OSError: pass
    time.sleep(1); s.shot("g-gone"); assert s.app.poll() is None
    s.click(923, 853); s.wait(lambda: s.tool("pgrep", "-f", f"{s.bins}/lumend").stdout, "a new lumend", 10); time.sleep(2.5); s.shot("g-back")
    s.link(); s.until("connected", lambda x: x["connection"]["state"]["state"] == "connected"); s.click(700, 830); s.type("hello again"); s.key("Return")
    s.until("the same chat goes on", lambda x: len(x["sessions"]) == 1 and x["sessions"][0]["status"] in ("idle", "working")); s.chat("idle")
    assert [i["text"] for i in s.state["session"]["items"] if i["item"] == "user"] == ["hello", "hello again"], s.state["session"]["items"]


def taught(s):
    """What files teach the agent: commands in the `/` menu, kinds of agents, output styles."""
    for path, text in {
        ".claude/commands/fix/issue.md": "---\ndescription: Fix an issue\nargument-hint: [number]\n---\nFix issue $0.\n",
        ".claude/agents/looker.md": "---\nname: looker\ndescription: Reads code and reports, changes nothing\ntools: Read, Grep\n---\nYou only look.\n",
        ".claude/output-styles/short.md": "---\nname: Short\ndescription: Few words, no preamble\n---\nAnswer in few words.\n",
    }.items():
        f = s.project / path; f.parent.mkdir(parents=True, exist_ok=True); f.write_text(text)
    s.ready(); s.until("read", lambda x: x["agents"] and x["styles"] and any(i["name"] == "fix:issue" for i in x["library"]))
    s.click(700, 830); s.type("/fix"); time.sleep(0.3); s.shot("t-slash"); s.key("a", "ctrl"); s.type("/"); time.sleep(0.3); s.shot("t-all"); s.key("a", "ctrl")
    s.type("/style short"); s.key("Return"); s.until("chosen", lambda x: x["style"] == "Short")
    s.type("/style"); s.key("Return"); time.sleep(0.4); s.shot("t-style")
    s.click(400, 270); s.until("none", lambda x: x["style"] == ""); time.sleep(0.3); s.shot("t-style-none")
    s.go("instructions"); time.sleep(0.4); s.mouse.move(700, 600); [s.mouse.wheel(4000) for _ in range(6)]; time.sleep(0.8); s.shot("t-list")
    s.go("chat"); s.click(700, 830); s.type("/review the api"); s.key("Return"); s.chat("idle"); s.shot("t-review")
    assert [i["text"] for i in s.state["session"]["items"] if i["item"] == "user"] == ["/review the api"], s.state["session"]["items"]


def turns(s):
    """Plan, question, `!`, /btw, /goal, /loop, the queue and token use, through the field and the cards."""
    s.ready(mode="work-in-folder")
    items = lambda x, kind: [i for i in x["session"]["items"] if i["item"] == kind]
    quiet = lambda x: x["session"]["status"] == "idle"
    said = lambda x: [i["text"] for i in items(x, "user")]
    field = lambda t: (s.click(700, 830), s.key("a", "ctrl"), s.type(t), s.key("Return"))
    s.send("send", session=None, text="hello", now=False); s.chat("idle"); id = s.state["sessions"][0]["id"]; s.click(100, 322); time.sleep(0.5)
    field("!ls app"); s.until("ran", lambda x: any(i["tag"] == "by you" and i["state"] == "done" for i in items(x, "tool")))
    s.click(700, 830); s.type("!echo typed"); time.sleep(0.3); s.shot("t-bang"); s.key("a", "ctrl"); s.key("BackSpace")
    field("/plan RAW " + json.dumps([["plan", {"text": "## Plan\n\n1. Read `app/api.py`.\n2. Count the timeout from the last request."}]]))
    s.until("a plan", lambda x: items(x, "plan") and quiet(x) and x["session"]["mode"] == "plan"); time.sleep(0.6); s.shot("t-plan")
    s.click(*PLAN_ASK); s.until("started", lambda x: x["session"]["mode"] == "ask-first" and said(x)[-1] == "Go ahead with the plan." and quiet(x)); time.sleep(0.6); s.shot("t-planned")
    s.send("send", session=id, text="RAW " + json.dumps([["ask_user", {"question": "Which store should sessions use?", "options": [{"label": "Files", "description": "As now"}, {"label": "SQLite", "description": "One file, safe writes"}], "multiple": True}]]), now=False)
    s.until("a question", lambda x: items(x, "question") and quiet(x)); time.sleep(0.6); s.shot("t-question")
    s.click(*SECOND); s.click(*FIRST); time.sleep(0.4); s.shot("t-ticked"); s.click(*SEND); s.until("answered", lambda x: said(x)[-1] == "Files\nSQLite" and quiet(x)); time.sleep(0.6); s.shot("t-answered")
    field("/btw what did we decide?"); s.until("an answer", lambda x: (x["session"]["side"] or {}).get("done")); time.sleep(0.4); s.shot("t-btw")
    field("/usage"); time.sleep(0.6); s.shot("t-usage"); s.key("Escape")
    s.send("set_mode", session=id, mode="work-in-folder"); s.send("close_side", session=id)
    field("Run something slow"); s.until("busy", lambda x: x["session"]["status"] == "working")
    field("/goal the steps end"); field("/loop 5m check the build"); field("later one"); field("later two")
    s.until("all of it", lambda x: x["session"]["goal"] and x["session"]["repeat"] and x["session"]["queue"] == ["later one", "later two"]); time.sleep(0.4); s.shot("t-above")
    s.key("a", "ctrl"); s.key("BackSpace"); s.key("Up"); s.until("taken back", lambda x: x["session"]["queue"] == ["later one"])
    s.key("a", "ctrl"); s.key("c", "ctrl"); assert s.tool("wl-paste", "-n").stdout == "later two"
    s.key("BackSpace"); field("/goal clear"); field("/loop stop"); s.until("cleared", lambda x: not x["session"]["goal"] and not x["session"]["repeat"])
    s.until("done", lambda x: quiet(x) and not x["session"]["queue"], 60)
    s.click(530, 853); time.sleep(0.4); s.shot("t-modes"); s.key("Escape")
    # The suggestion is the field's hint, and Tab takes it.
    s.send("set_suggest", on=True); field("hello again"); s.until("a suggestion", lambda x: x["session"]["suggestion"] and quiet(x)); time.sleep(0.4); s.shot("t-suggest")
    s.click(700, 830); s.key("Tab"); s.key("a", "ctrl"); s.key("c", "ctrl"); assert s.tool("wl-paste", "-n").stdout == "Run the tests again.", s.tool("wl-paste", "-n").stdout


# Buttons of the cards, as the pictures of `turns` show them.
PLAN_ASK, FIRST, SECOND, SEND = (712, 627), (840, 526), (840, 572), (534, 627)


FLOWS = {"turns": (turns, {}), "taught": (taught, {}), "drafts": (drafts, {}), "asking": (asking, {}), "rules": (rules, {}), "far": (far, {}), "heavy": (heavy, {"before": seed_heavy}), "gone": (gone, {}), "back": (back, {}), "small": (small, {"w": 760}), "untrusted": (untrusted, {}), "address": (address, {"args": ()}), "menus": (menus, {}), "copying": (copying, {}), "moving": (moving, {"LUMEN_REDUCED_MOTION": "0", "LUMEN_DEMO_PACE": "1"}), "models": (models, {}), "update": (update, {"before": old_daemon}), "quick": (quick, {}), "folder": (folder, {"before": portal, "args": ()}), "no_portal": (no_portal, {"args": ()}), "typing": (typing, {}), "long": (long, {"before": seed_long}), "start": (start, {}), "story": (story, {}), "library": (library, {}), "autos": (autos, {}), "narrow": (narrow, {"w": 760})}


def right_click(s, x, y):
    s.mouse.move(x, y); time.sleep(0.05)
    for down in (1, 0): s.mouse.msg(5, 2, struct.pack("<III", s.mouse.now(), 0x111, down)); s.mouse.msg(5, 4, b""); time.sleep(0.03)
    time.sleep(0.3)


def paste(s): return s.tool("wl-paste", "-n").stdout
def field(s):
    """The text of the message field, by way of the clipboard."""
    subprocess.run(["wl-copy", "--clear"], env=s.env); s.key("a", "ctrl"); s.key("c", "ctrl"); time.sleep(0.2); return paste(s)
def sess(s): return s.state["session"]
def users(s): return [i["text"] for i in sess(s)["items"] if i["item"] == "user"]
def quiet(x): return x["session"] and x["session"]["status"] == "idle"


def two_chats(s, mode="work-in-folder"):
    s.ready(mode=mode)
    s.send("send", session=None, text="hello first", now=False); s.chat("idle"); one = sess(s)["id"]
    s.send("open_session", session=""); s.until("new", lambda x: not x["session"]["id"])
    s.send("send", session=None, text="hello second", now=False); s.until("second", lambda x: len(x["sessions"]) == 2 and quiet(x)); two = sess(s)["id"]
    s.click(100, 322); time.sleep(0.5)
    return one, two


def chat_menu(s):
    """A chat's menu in the list: rename in place, pin, archive, delete after a question."""
    one, two = two_chats(s)
    meta = lambda x, i: next((c for c in x["sessions"] if c["id"] == i), None)
    right_click(s, 100, 358); s.shot("cm-menu")
    s.click(130, 372); time.sleep(0.3); s.shot("cm-renaming"); s.key("a", "ctrl"); s.type("Older one"); s.key("Return"); s.until("renamed", lambda x: meta(x, one)["title"] == "Older one")
    right_click(s, 100, 358); s.click(130, 408); s.until("pinned", lambda x: meta(x, one)["pinned"]); time.sleep(0.4); s.shot("cm-pinned")
    s.mouse.move(100, 322); time.sleep(0.3); s.shot("cm-hover"); s.click(208, 322); time.sleep(0.3); s.shot("cm-button"); s.click(260, 420); s.until("archived", lambda x: meta(x, one)["archived"]); time.sleep(0.4); s.shot("cm-archived")
    right_click(s, 100, 322); s.click(130, 444); time.sleep(0.4); s.shot("cm-delete"); s.key("Escape"); time.sleep(0.3); assert meta(s.state, two), "Escape deleted it"
    right_click(s, 100, 322); s.click(130, 444); time.sleep(0.4); s.click(510, 300); time.sleep(0.5); s.shot("cm-deleted")
    s.until("deleted", lambda x: not meta(x, two) and meta(x, one))
    # By command, in an open chat.
    s.key("k", "ctrl"); s.type("Older"); s.key("Return"); time.sleep(0.5); s.shot("cm-open-archived")
    s.type("/rename Third name"); s.key("Return"); s.until("by command", lambda x: meta(x, one)["title"] == "Third name")


def keys(s):
    """Modes, effort, models, help, stopping, rewinding and earlier messages from the keyboard."""
    from gateway import Gateway
    s.ready(); s.click(700, 830)
    s.key("Tab", "shift"); s.until("mode", lambda x: x["default_mode"] == "work-in-folder")
    s.send("open_session", session=""); s.until("state", lambda x: x["session"]); time.sleep(0.3)
    s.send("send", session=None, text="hello alpha", now=False); s.chat("idle"); s.click(100, 322); time.sleep(0.4); s.click(700, 830)
    was = sess(s)["mode"]; s.key("Tab", "shift"); s.until("next mode", lambda x: x["session"]["mode"] != was)
    s.send("send", session=sess(s)["id"], text="hello beta", now=False); s.until("beta", lambda x: len(users(s)) == 2 and quiet(x)); time.sleep(0.4)
    s.key("Up"); time.sleep(0.4); assert field(s) == "hello beta", paste(s)
    s.key("a", "ctrl"); s.key("BackSpace"); s.key("Up"); time.sleep(0.4); s.key("Up"); time.sleep(0.2); s.shot("k-up"); assert field(s) == "hello alpha", paste(s)
    s.key("Right"); s.key("Down"); time.sleep(0.2); assert field(s) == "hello beta", paste(s)
    s.key("Right"); s.key("Down"); time.sleep(0.2); s.type("z"); assert field(s) == "z", paste(s); s.key("BackSpace")
    s.key("r", "ctrl"); time.sleep(0.5); s.type("alp"); time.sleep(0.2); s.shot("k-search"); s.key("Return"); time.sleep(0.3); assert field(s) == "hello alpha", paste(s); s.key("BackSpace")
    s.type("?"); time.sleep(0.4); s.shot("k-help"); s.key("Escape"); time.sleep(0.4); s.shot("k-back")
    # Escape stops what runs; twice in an empty field it takes the last message back.
    s.send("set_mode", session=sess(s)["id"], mode="work-in-folder"); s.click(700, 830); s.type("Run something slow"); s.key("Return"); s.until("working", lambda x: x["session"]["status"] == "working"); time.sleep(0.5)
    s.key("Escape"); s.until("stopped", quiet); time.sleep(0.5); s.shot("k-stopped")
    n = len(users(s)); s.key("Escape"); s.key("Escape"); s.until("rewound", lambda x: len(users(s)) == n - 1 and x["session"]["rewound"]); time.sleep(0.4); s.shot("k-rewound"); assert field(s) == "Run something slow", paste(s); s.key("BackSpace")
    g = Gateway(); s.send("connect", endpoint=g.url, key="k", use_env=False); s.until("models", lambda x: x["connection"]["model"] == "cc/claude-opus-5-6")
    s.key("n", "ctrl"); time.sleep(0.6); s.click(700, 830)
    s.key("Up", "shift"); s.until("more", lambda x: x["connection"]["effort"] == "low"); s.key("Up", "shift"); s.until("still more", lambda x: x["connection"]["effort"] == "medium")
    s.key("Down", "shift"); s.until("less", lambda x: x["connection"]["effort"] == "low")
    s.key("p", "alt"); time.sleep(0.4); s.shot("k-models"); s.type("sonnet"); s.key("Return"); s.until("chosen", lambda x: "sonnet" in x["connection"]["model"])


def slash(s):
    """The window's commands, their values, what is found in all chats and in the open one."""
    one, two = two_chats(s); s.click(700, 830)
    s.type("/mode "); time.sleep(0.3); s.shot("c-values"); s.type("run"); s.key("Return"); s.until("mode", lambda x: x["session"]["mode"] == "run-on-its-own")
    s.type("/mode ask"); s.key("Return"); s.until("mode", lambda x: x["session"]["mode"] == "ask-first")
    s.type("/copy"); s.key("Return"); time.sleep(0.3); s.shot("c-copied"); assert "script" in paste(s), paste(s)
    s.type("/export"); s.key("Return"); time.sleep(0.3); assert paste(s).startswith("# hello second"), paste(s)
    s.type("/export talk"); s.key("Return"); s.wait(lambda: (s.project / "talk.md").exists(), "the file"); time.sleep(0.3); s.shot("c-export")
    s.type("/status"); s.key("Return"); time.sleep(0.8); s.shot("c-status"); s.key("Escape"); time.sleep(0.4)
    s.type("/"); time.sleep(0.3); s.shot("c-menu"); s.key("Escape"); s.key("BackSpace")
    s.type("/resume"); s.key("Return"); time.sleep(0.4); s.shot("c-resume"); s.type("first"); time.sleep(0.5); s.shot("c-found")
    s.key("Down"); s.key("Return"); time.sleep(0.8); s.shot("c-jumped")
    # Which chat the window has open shows in whose name changes.
    s.type("/rename Found one"); s.key("Return"); s.until("the found chat", lambda x: any(c["id"] == one and c["title"] == "Found one" for c in x["sessions"]))
    s.key("f", "ctrl"); time.sleep(0.3); s.type("scr"); time.sleep(0.3); s.shot("c-find"); s.key("Return"); s.key("Return", "shift"); s.key("Escape"); time.sleep(0.3); s.shot("c-closed")
    s.type("after"); assert field(s) == "after", "the field does not get the keys back"


def clip_picture(s):
    """A small PNG, put into the clipboard. → its bytes."""
    def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    rows = b"".join(b"\0" + bytes((x + y) * 3 % 256 for x in range(64 * 3)) for y in range(48))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 48, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    (s.base / "clip.png").write_bytes(data)
    subprocess.run(["wl-copy", "--type", "image/png"], stdin=(s.base / "clip.png").open("rb"), env=s.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(0.3)
    return data


def joined(s):
    """Where the parts meet: a picture in the queue and back with Up, Escape closing a side question before it stops, plan mode by key."""
    s.ready(mode="work-in-folder")
    s.send("send", session=None, text="Run something slow", now=False); s.chat("working"); s.click(100, 322); time.sleep(0.5); s.click(700, 830)
    clip_picture(s); s.key("v", "ctrl"); time.sleep(0.5); s.type("with it"); s.key("Return"); s.until("queued", lambda x: len(x["session"]["queue"]) == 1); time.sleep(0.4); s.shot("j-queued")
    s.key("Up"); s.until("taken back", lambda x: not x["session"]["queue"]); time.sleep(0.5); s.shot("j-back")
    s.key("Return"); s.until("queued again", lambda x: len(x["session"]["queue"]) == 1 and "[image: " in x["session"]["queue"][0])
    s.type("/btw hello there"); s.key("Return"); s.until("aside", lambda x: x["session"]["side"] and x["session"]["side"]["done"]); time.sleep(0.4); s.shot("j-side")
    s.key("Escape"); s.until("closed first", lambda x: not x["session"]["side"]); assert sess(s)["status"] == "working", "Escape stopped the turn too"
    s.key("Escape"); s.until("then stopped", quiet); time.sleep(0.6); s.shot("j-stopped"); assert field(s) == "with it", paste(s)
    s.key("a", "ctrl"); s.key("BackSpace")
    s.key("Tab", "shift"); s.until("on its own", lambda x: x["session"]["mode"] == "run-on-its-own"); s.key("Tab", "shift"); s.until("plan", lambda x: x["session"]["mode"] == "plan")
    s.type("/help"); s.key("Return"); time.sleep(0.5); s.shot("j-help"); s.mouse.move(700, 500)
    for _ in range(12): s.mouse.wheel(300); time.sleep(0.05)
    time.sleep(0.4); s.shot("j-help-end")


def picture(s):
    """A pasted picture: previewed, removed, sent, shown, and back with its message."""
    s.ready(); s.click(700, 830)
    ppm = b"P6 64 48 255\n" + bytes((x * 4 % 256) for x in range(64 * 48 * 3))
    png = s.base / "p.png"; (s.base / "p.ppm").write_bytes(ppm)
    def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 48, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"".join(b"\0" + ppm[13 + y * 192:13 + (y + 1) * 192] for y in range(48)))) + chunk(b"IEND", b"")
    png.write_bytes(data)
    def clip(): subprocess.run(["wl-copy", "--type", "image/png"], stdin=png.open("rb"), env=s.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(0.3)
    clip(); s.key("v", "ctrl"); time.sleep(0.6); s.shot("i-preview")
    s.type("hello picture"); s.key("Return"); s.chat("idle"); time.sleep(0.6); s.click(100, 322); time.sleep(0.8); s.shot("i-sent")
    text = users(s)[0]; assert text.startswith("hello picture\n[image: "), text
    kept = list((s.base / "h/data/images" / sess(s)["id"]).iterdir()); assert [k.read_bytes() for k in kept] == [data], kept
    s.click(700, 830); s.type("/rewind"); s.key("Return"); s.until("taken back", lambda x: not x["session"]["items"]); time.sleep(0.8); s.shot("i-back"); assert field(s) == "hello picture", paste(s)
    s.key("Return"); s.until("sent again", lambda x: users(s) == [text] and quiet(x))


def commented(s):
    """A line of a change gets a comment, which goes with the next message."""
    s.ready(mode="work-in-folder")
    s.send("send", session=None, text="Sessions expire", now=False); s.chat("idle"); s.click(100, 322); time.sleep(0.5)
    s.key("k", "ctrl"); s.type("review changes"); s.key("Return"); time.sleep(0.6); s.shot("m-changes")
    s.click(1180, 250); time.sleep(0.4); s.shot("m-field"); s.type("why here?"); s.key("Return"); time.sleep(0.4); s.shot("m-chip")
    s.type("Look again"); s.key("Return"); s.until("sent", lambda x: len(users(s)) == 2)
    got = users(s)[1]; assert got.startswith("Look again\n\nComments on the changes:\n- app/") and got.endswith(": why here?"), got


FLOWS |= {"chat_menu": (chat_menu, {}), "keys": (keys, {}), "slash": (slash, {}), "picture": (picture, {}), "commented": (commented, {}), "joined": (joined, {})}


def play(name):
    f, kw = FLOWS[name]
    t = time.time()
    try: s = Tour(sys.argv[1], sys.argv[2], **kw)
    except (Exception, SystemExit) as e: return f"FAIL {name}: no window: {type(e).__name__} {str(e)[-600:]}"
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
