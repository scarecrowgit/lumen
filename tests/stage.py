"""A stage for the window: a headless sway of its own, a virtual mouse, keys, screenshots.
Never the live desktop: every variable that could lead there is removed."""
import os, shutil, signal, socket, struct, subprocess, tempfile, time
from pathlib import Path

LIVE = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "XAUTHORITY", "NIRI_SOCKET", "SWAYSOCK", "DBUS_SESSION_BUS_ADDRESS", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"]


class Mouse:
    """zwlr_virtual_pointer_v1 over the bare Wayland wire. One long-lived pointer: with a new one
    for each event the seat would lose its focus between a move and a click."""

    def __init__(self, path, w, h):
        self.s = socket.socket(socket.AF_UNIX); self.s.connect(str(path)); self.s.settimeout(5)
        self.w, self.h, self.t0 = w, h, time.time()
        self.msg(1, 1, struct.pack("<I", 2))   # get_registry -> 2
        self.msg(1, 0, struct.pack("<I", 3))   # sync -> 3
        names, buf, done = {}, b"", False
        while not done:
            buf += self.s.recv(65536)
            while len(buf) >= 8:
                obj, so = struct.unpack("<II", buf[:8])
                if len(buf) < so >> 16: break
                body, buf = buf[8:so >> 16], buf[so >> 16:]
                if obj == 2 and so & 0xFFFF == 0:
                    name, n = struct.unpack("<II", body[:8])
                    names[body[8:8 + n - 1].decode()] = name
                done |= obj == 3
        m = b"zwlr_virtual_pointer_manager_v1\0"
        self.msg(2, 0, struct.pack("<II", names[m[:-1].decode()], len(m)) + m.ljust((len(m) + 3) // 4 * 4, b"\0") + struct.pack("<II", 1, 4))
        self.msg(4, 0, struct.pack("<II", 0, 5))

    def msg(self, obj, op, body): self.s.sendall(struct.pack("<II", obj, (len(body) + 8) << 16 | op) + body)
    def now(self): return int((time.time() - self.t0) * 1000)
    def move(self, x, y):
        self.msg(5, 1, struct.pack("<IIIII", self.now(), int(x), int(y), self.w, self.h)); self.msg(5, 4, b"")
    def button(self, down): self.msg(5, 2, struct.pack("<III", self.now(), 0x110, down)); self.msg(5, 4, b"")
    def click(self, x, y, n=1):
        self.move(x, y); time.sleep(0.05)
        for _ in range(n):
            self.button(1); time.sleep(0.03); self.button(0); time.sleep(0.03)
    def drag(self, x0, y0, x1, y1):
        self.move(x0, y0); time.sleep(0.05); self.button(1)
        for i in range(1, 9): self.move(x0 + (x1 - x0) * i / 8, y0 + (y1 - y0) * i / 8); time.sleep(0.02)
        self.button(0)
    def wheel(self, dy):
        self.msg(5, 5, struct.pack("<I", 0))
        self.msg(5, 7, struct.pack("<IIii", self.now(), 0, int(dy * 256), 1 if dy > 0 else -1)); self.msg(5, 4, b"")


class Stage:
    def __init__(self, bins, out, w=1440, h=900, before=None, args=("--demo",), **env):
        self.out, self.w, self.h = Path(out), w, h
        self.out.mkdir(parents=True, exist_ok=True)
        self.base = Path(tempfile.mkdtemp(prefix="ls-", dir="/tmp"))
        (self.base / "r").mkdir(mode=0o700)
        self.env = {k: v for k, v in os.environ.items() if k not in LIVE}
        self.env |= {"XDG_RUNTIME_DIR": str(self.base / "r"), "LUMEN_HOME": str(self.base / "h"), "LUMEN_DEMO_PACE": "1", "LUMEN_REDUCED_MOTION": "1", **env}
        self.project = self.base / "h/code/lumen-app"
        self.log = open(self.base / "log", "w")
        try: self.open(bins, before, args)
        except BaseException: self.close(); raise

    def open(self, bins, before, args):
        w, h = self.w, self.h
        (self.base / "sway").write_text(f"output HEADLESS-1 mode {w}x{h} position 0 0\noutput * bg #000000 solid_color\ndefault_border none\nseat * hide_cursor 1\n")
        self.sway = self.run(["sway", "-c", str(self.base / "sway")], WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_HEADLESS_OUTPUTS="1")
        sock = self.wait(lambda: next((p for p in (self.base / "r").glob("wayland-*") if not p.name.endswith(".lock")), None), "sway")
        self.env["WAYLAND_DISPLAY"] = sock.name
        time.sleep(0.3)
        self.mouse = Mouse(sock, w, h)
        # A virtual keyboard that stays: without one the seat gets a keyboard only for the time of
        # each wtype call, and the first key is lost while the focus arrives.
        self.run(["wtype", "-s", "600000", "x"])
        self.bins = bins
        if before: before(self)
        if Path(bins).name == "relax":
            # Relax compiles lumend first, longer than the window waits for one it starts itself.
            self.run([bins + "/lumend", *args])
            self.wait(lambda: next(iter((self.base / "r").glob("lumen*/lumend.sock")), None), "lumend", 90)
        t = time.time(); self.app = self.run([bins + "/lumen", *args])
        ipc = next((self.base / "r").glob("sway-ipc*"))
        self.wait(lambda: '"app_id": "lumen"' in self.tool("swaymsg", "-s", str(ipc), "-t", "get_tree").stdout, "the window", 60)
        self.opened = time.time() - t
        time.sleep(1.2)

    def run(self, cmd, **env):
        return subprocess.Popen(cmd, env=self.env | env, stdout=self.log, stderr=self.log, start_new_session=True)

    def wait(self, f, what, t=15):
        end = time.time() + t
        while time.time() < end:
            r = f()
            if r: return r
            time.sleep(0.05)
        raise SystemExit(f"{what} did not happen\n" + (self.base / "log").read_text()[-3000:])

    def tool(self, *cmd): return subprocess.run(cmd, env=self.env, capture_output=True, text=True, timeout=20)
    def type(self, text): self.tool("wtype", "-d", "4", text); time.sleep(0.15)
    def key(self, k, *mods):
        self.tool("wtype", *[x for m in mods for x in ("-M", m)], "-k", k, *[x for m in mods for x in ("-m", m)]); time.sleep(0.15)
    def click(self, x, y, n=1, pause=0.25): self.mouse.click(x, y, n); time.sleep(pause)

    def shot(self, name):
        time.sleep(0.15)
        r = self.tool("grim", str(self.out / f"{name}.png"))
        if r.returncode: raise SystemExit("grim: " + r.stderr + (self.base / "log").read_text()[-3000:])
        if self.app.poll() is not None: raise SystemExit(f"the window is gone at {name}\n" + (self.base / "log").read_text()[-3000:])

    def look(self, part):
        """The pixels of a part of the screen, to see whether something is there."""
        return subprocess.run(["grim", "-t", "ppm", "-g", part, "-"], env=self.env, capture_output=True, timeout=20).stdout

    WORDS = {"Commands", "run", "in", "a", "sandbox"}

    def close(self):
        for p in Path("/proc").glob("[0-9]*"):
            try:
                if str(self.base).encode() in (p / "environ").read_bytes(): os.kill(int(p.name), signal.SIGTERM)
            except (OSError, ValueError): pass
        time.sleep(0.6)
        for p in Path("/proc").glob("[0-9]*"):
            try:
                if str(self.base).encode() in (p / "environ").read_bytes(): os.kill(int(p.name), signal.SIGKILL)
            except (OSError, ValueError): pass
        subprocess.run(["chmod", "-R", "u+rwX", str(self.base)])
        shutil.rmtree(self.base, ignore_errors=True)
