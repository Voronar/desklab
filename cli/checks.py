"""`desklab test`: what is checked, in which tier, and how results are kept.

quick  no VM: sources, unit tests, message formats
smoke  one guest: starts, right driver and mode, input, picture, clean shutdown
safe   one guest in safe mode: a desktop without the GPU, in QEMU's own window
full   smoke plus frame correctness, browser, viewer restart, hidden window, guest reboot and crash
perf   frame rate and latency, guest and host back to back (only when asked for)

Guests run on a throwaway overlay. A check is a function that returns a short detail string
(or (detail, metrics)), and raises Failed. Nothing here blanks, locks or suspends the host.
The viewer's window opens on a desktop of its own that nobody sees (private_screen); only
perf, which measures the real panel, opens it on yours.
"""
import argparse
import concurrent.futures as cf
import contextlib
import functools
import json
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import driver  # noqa: E402
import guest  # noqa: E402
from guest import BUILD, BUILT, ROOT, SERVICE, SESSION, Error, Guest  # noqa: E402

RESULTS = BUILD / "results/tests"
TOOLS = {"dlp-check": BUILT / "exp2/dlp-check", "presenter": BUILT / "exp2/presenter",
         "wlsync": BUILT / "exp4/wlsync", "wlsync-host": BUILT / "exp4/wlsync-host"}


class Failed(Exception):
    def __init__(self, detail, tests=()):
        super().__init__(detail)
        self.tests = set(tests)


def need(ok, detail):
    if not ok:
        raise Failed(detail)


def sh(*args, timeout=300, cwd=ROOT, env=None):
    return subprocess.run([str(a) for a in args], cwd=cwd, capture_output=True, text=True, errors="replace",
                          stdin=subprocess.DEVNULL, timeout=timeout, env=os.environ | (env or {}))


# --- quick

def q_sources():
    p = sh(ROOT / "scripts/sources.sh", "check", "virtio-nvgpu", "qemu")
    need(p.returncode == 0, (p.stderr or p.stdout).strip())
    return p.stdout.strip().replace("\n", "; ")


def _cargo(cwd, *args, extra=(), release=True):
    env = {"CARGO_HOME": os.environ.get("CARGO_HOME", os.path.expanduser("~/.cache/cargo-desklab"))}
    cmd = ("cargo", "test", "--locked", *["--release"] * release, "--no-fail-fast", *args)
    p = sh(*cmd, *extra, cwd=cwd, env=env, timeout=600)
    if extra:
        return None
    out = p.stdout + p.stderr
    passed = sum(int(n) for n in re.findall(r"^test result: .*?(\d+) passed", out, re.M))
    failed = re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)
    need(passed or failed, "no tests ran:\n" + out[-600:])
    if failed or p.returncode:
        raise Failed(f"{passed} passed, {len(failed)} failed: {', '.join(failed) or out[-300:]}", failed)
    return f"{passed} passed"


def q_backend(extra=()):
    return _cargo(ROOT / "upstream/virtio-nvgpu", "--features", "vhost-user", "--target-dir", BUILT / "target", extra=extra)


def q_viewer(extra=()):
    return _cargo(ROOT / "viewer", "--target-dir", BUILT / "target-viewer", extra=extra)


def q_gpu(extra=()):
    """The part for other VM managers, with stand-ins for the backend and NVIDIA's libraries."""
    return _cargo(ROOT / "gpu", "--target-dir", BUILT / "target-gpu", extra=extra)


def q_service(extra=()):
    """The service with stand-ins for QEMU, the backend and the viewer."""
    return _cargo(ROOT / "service", "--workspace", "--target-dir", BUILT / "target-service", extra=extra)


def q_manager(extra=()):
    """Clicks in its window, without a screen. Not optimised: GPUI takes minutes to build."""
    return _cargo(ROOT / "manager", "--target-dir", BUILT / "target-manager", extra=extra, release=False)


def q_formats():
    """dlp.h against the constants and sizes in the viewer (proto.rs) and backend (present.rs)."""
    with tempfile.TemporaryDirectory() as d:
        p = sh("gcc", "-Wall", "-Werror", "-I", ROOT / "tools/present", "-o", f"{d}/layout", ROOT / "tests/dlp-layout.c")
        need(p.returncode == 0, p.stderr)
        c = {k: int(v) for k, v in (x.split() for x in sh(f"{d}/layout").stdout.splitlines())}
    types = {k: v for k, v in c.items() if k.startswith("DLP_")}
    sizes = {"dlp_hello": 16, "dlp_frame_done": 16, "dlp_release": 16, "dlp_presented": 32, "dlp_output": 16,
             "dlp_import": 72, "dlp_present": 40, "dlp_destroy": 16, "dlp_cursor": 40}  # what both Rust sides write and require
    bad = [f"{k} is {c['sizeof.' + k]} bytes, Rust has {v}" for k, v in sizes.items() if c["sizeof." + k] != v]
    for path, prefix in (("viewer/src/proto.rs", ""), ("upstream/virtio-nvgpu/device/src/present.rs", "DLP_")):
        rust = {k: int(v, 0) for k, v in
                re.findall(r"^(?:pub )?const (\w+): u32 = (0x[0-9a-fA-F]+|\d+);", (ROOT / path).read_text(), re.M)}
        for k, v in types.items():
            r = rust.get(prefix + k.removeprefix("DLP_"))
            if r != v:
                bad.append(f"{k} is {v} in dlp.h, {r} in {path}")
    need(not bad, "; ".join(bad))
    return f"{len(types)} message types and {len(sizes)} layouts agree"


def q_cli():
    p = sh("python3", "-I", "-m", "unittest", "discover", "-s", ROOT / "tests", timeout=60)
    n = re.search(r"Ran (\d+) test", p.stderr)
    need(p.returncode == 0 and n, p.stderr[-600:])
    return f"{n[1]} passed"


QUICK = {"sources": q_sources, "backend-units": q_backend, "viewer-units": q_viewer, "gpu-units": q_gpu,
         "service-units": q_service, "manager-units": q_manager,
         "message-formats": q_formats, "cli-units": q_cli}


# --- a guest under test

def host_hz(g):
    m = re.findall(r"output refresh ([\d.]+) Hz", g.log("viewer.log").read_text())
    need(m, "the viewer never reported the host's refresh")
    return round(float(m[-1]))


def wait_desktop(g, timeout=40):
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout:
        p = g.ssh(SESSION + 'test -n "$WAYLAND_DISPLAY" && sudo dmesg | grep "desklab kms: on" | tail -1', check=False)
        if "desklab kms: on" in p.stdout:
            return p.stdout.strip()
        time.sleep(1)
    raise Failed(f"no desktop on the virtual display after {timeout} s")


def desktop_mode(g):
    line = wait_desktop(g)
    m = re.search(r"on, (\d+x\d+@\d+)", line)
    need(m, line)
    return m[1]


DESKTOPS = "ps -u user -o comm= | grep -iE '^(\\.?hyprland|niri|cosmic-comp|gnome-shell|kwin_wayland)' | sort -u | head -3"


def g_desktop(g):
    g.first_mode = desktop_mode(g)
    time.sleep(3)  # panels and wallpaper
    who = g.ssh(DESKTOPS)
    return who.stdout.strip().replace("\n", ", ") or "a desktop we don't recognise"


def g_driver(g):
    want = open("/sys/module/nvidia/version").read().strip()
    got = g.ssh("cat /var/lib/desklab/host-driver-version /opt/desklab/host-driver-version 2>/dev/null | head -1").stdout.strip()
    need(got == want, f"the guest has NVIDIA {got or 'nothing'}, the host {want}")
    g.ssh("test -c /dev/nvidia0 && test -c /dev/dri/renderD128 && grep -q ^virtio_gpu_nv /proc/modules")
    need(module_of(g) == module_id(), f"its module is from source {module_of(g) or 'unknown'}, ours is {module_id()}")
    seen = g.vm()["guest"]
    need(seen["module"] and seen["protocol"], f"the service doesn't see its module: {seen}")
    need(seen["libraries"] == want, f"the service sees NVIDIA {seen['libraries']} in it, the host has {want}")
    return f"NVIDIA {got}, kernel {g.ssh('uname -r').stdout.strip()}, module {module_of(g)}"


@functools.cache
def module_id():
    """Which source we have; a guest should have a module of it."""
    p = sh(SERVICE, "tools", "module")
    if p.returncode:
        raise Error(p.stderr.strip())
    return p.stdout.strip()


def module_of(g):
    """Which source the guest's module was built from."""
    return g.ssh("cat /opt/desklab/module-id /etc/desklab/module-id 2>/dev/null | head -1").stdout.strip()


def update_module(name):
    """Bring a real guest's module up to date, so that throwaway copies start with it."""
    g, want = Guest(name), module_id()
    g.up(window=False)
    try:
        if not g.conf.get("nixos"):
            need(module_of(g), f"{name} has no guest tools from the disk: desklab up --safe {name}, then run its installer")
            # Its boot service has started the build already.
            t0 = time.monotonic()
            while module_of(g) != want:
                need(time.monotonic() - t0 < 240, "the module was not built in 240 s: "
                     + g.ssh("sudo journalctl -b -u desklab-module -o cat --no-pager | tail -5", check=False).stdout)
                time.sleep(2)
        else:
            conf = g.ssh("cat /etc/desklab/configuration", check=False).stdout.strip()
            need(conf, f"{name} doesn't say which desktop it has: desklab switch {name} <desktop> once")
            p = sh(ROOT / "scripts/nixos-deploy.sh", conf, "boot", env={"VM": name}, timeout=900)
            need(p.returncode == 0, f"could not rebuild {name}: {(p.stderr or p.stdout).strip()[-400:]}")
    finally:
        g.down()
    print(f"        {name}: updated to module {want}", flush=True)


def start(g, safe=False):
    """Start a throwaway copy with the current module. A copy with an older one would build the
    new one behind the test's back and lose it again."""
    took = g.up(safe=safe)
    if not safe and module_of(g) != module_id():
        g.down(force=True)
        update_module(g.name)
        took = g.up()
    return f"{'QEMU' if safe else 'SSH'} answers after {took:.0f} s"


def g_mode(g):
    line, hz = wait_desktop(g), host_hz(g)
    m = re.search(r"on, (\d+x\d+)@(\d+)", line)
    need(m, line)
    need(int(m[2]) == hz, f"the desktop runs at {m[1]}@{m[2]}, the host's screen at {hz} Hz")
    return f"{m[1]}@{m[2]}"


def g_input(g):
    """A key and a pointer move from QEMU arrive in the guest's input devices."""
    listen = r'''
import glob, os, select, struct, time
fds = [os.open(p, os.O_RDONLY | os.O_NONBLOCK) for p in glob.glob("/dev/input/event*")]
print("ready", flush=True)
seen, end = set(), time.time() + 6
while time.time() < end and not {"key", "pointer"} <= seen:
    for fd in select.select(fds, [], [], 0.5)[0]:
        data = os.read(fd, 24 * 64)
        for i in range(0, len(data), 24):
            t, c, v = struct.unpack("HHi", data[i + 16:i + 24])
            if (t, c, v) == (1, 42, 1): seen.add("key")
            if t == 3 and c in (0, 1): seen.add("pointer")
print(*sorted(seen))
'''
    p = subprocess.Popen([*g.ssh_args(), "sudo $(command -v python3) -c " + _quote(listen)], stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    first = p.stdout.readline().strip()
    if first != "ready":
        raise Failed("could not listen in the guest: " + p.stderr.read()[-300:])
    with g.control() as q:
        for down in (True, False):
            q.cmd("input-send-event", events=[{"type": "key", "data": {
                "down": down, "key": {"type": "qcode", "data": "shift"}}}])
        for x in (12000, 16000):
            q.cmd("input-send-event", events=[{"type": "abs", "data": {"axis": a, "value": x}} for a in "xy"])
    out, _ = p.communicate(timeout=15)
    need(out.split() == ["key", "pointer"], f"arrived: {out.strip() or 'nothing'}")
    return "key and pointer events arrive"


def g_pointer(g):
    """The guest hands its pointer to the host: it is on the cursor plane where we put it, and
    the viewer has its image."""
    line = wait_desktop(g)
    w, h = map(int, re.search(r"on, (\d+)x(\d+)@", line).groups())
    for x, y in ((8000, 12000), (20000, 24000)):
        with g.control() as q:
            for d in (-300, 0):  # hidden pointers come back on motion
                q.cmd("input-send-event", events=[{"type": "abs", "data": {"axis": a, "value": v + d}}
                                                  for a, v in (("x", x), ("y", y))])
                time.sleep(0.4)
        state = g.ssh("sudo sh -c 'cat /sys/kernel/debug/dri/*/state'").stdout
        at = re.search(r"^plane\[\d+\]: plane-1\n\tcrtc=crtc-0\n.*?crtc-pos=(\d+)x(\d+)([+-]\d+)([+-]\d+)", state, re.M | re.S)
        need(at, "the guest's desktop draws the pointer itself")
        off = (x * w // 32767 - int(at[3]), y * h // 32767 - int(at[4]))
        need(all(-2 <= o <= 128 for o in off), f"the pointer's image is {off} away from the pointer")
    images = re.findall(r"^viewer: pointer image (\d+x\d+)", g.log("viewer.log").read_text(errors="replace"), re.M)
    need(images, "the viewer has no image of it")
    return f"drawn by the host, {images[-1]}"


def _quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


def png_colours(data):
    """Number of distinct colours in a coarse sample of an 8-bit RGB(A) PNG."""
    pos, idat, w, h, bpp = 8, b"", 0, 0, 3
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, colour = struct.unpack(">IIBB", body[:10])
            need(depth == 8 and colour in (2, 6), f"unexpected PNG format {depth}/{colour}")
            bpp = 4 if colour == 6 else 3
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw, stride = zlib.decompress(idat), w * bpp
    prev, seen = bytearray(stride), set()
    for y in range(h):
        f, row = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        if f:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                if f == 1:
                    p = a
                elif f == 2:
                    p = b
                elif f == 3:
                    p = (a + b) // 2
                else:
                    e = a + b - c
                    da, db, dc = abs(e - a), abs(e - b), abs(e - c)
                    p = a if da <= db and da <= dc else b if db <= dc else c
                row[i] = (row[i] + p) & 255
        if y % 8 == 0:
            seen |= {bytes(row[x * bpp:x * bpp + 3]) for x in range(0, w, 8)}
        prev = row
        if y > 400:
            break  # enough to tell a desktop from a blank screen
    return w, h, len(seen)


def g_picture(g):
    path = g.results / f"{g.name}.png"
    path.write_bytes(g.screenshot())
    w, h, n = png_colours(path.read_bytes())
    need(n >= 8, f"{w}x{h} with only {n} colours: a blank screen? {path}")
    return f"{w}x{h}, {n} colours sampled"


def _take_frames(g, frames, env, timeout, during=None):
    """Read `frames` frames back with dlp-check in the viewer's place. Returns its output."""
    g.stop_viewer()
    try:
        p = subprocess.Popen([str(TOOLS["dlp-check"]), str(g.run / "present.sock"), str(frames)], text=True,
                             stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             env=os.environ | env, errors="replace")
        try:
            if during:
                time.sleep(0.5)
                during(p)
            out, _ = p.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            p.send_signal(2)
            try:
                out, _ = p.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                out, _ = p.communicate()
        finally:
            if p.poll() is None:
                p.kill()
                p.wait()
    finally:
        g.start_viewer()
    return out


def _wlsync(g, env, secs):
    g.ssh(SESSION + f"{env} SECS={secs} setsid /tmp/wlsync > /tmp/wlsync.log 2>&1 < /dev/null & sleep 2.5")


def _put_tool(g, name):
    g.ssh(f"cat > /tmp/{name} && chmod +x /tmp/{name}", input=TOOLS[name].read_bytes(), text=False)


def seq(g, iters, frames):
    _put_tool(g, "wlsync")
    _wlsync(g, f"FULL=1 ITER={iters}", 60)
    try:
        out = _take_frames(g, frames, {"SEQ": "1"}, 40)
    finally:
        g.ssh("pkill -x wlsync; true", check=False)
    (g.results / f"{g.name}-seq-{iters}.txt").write_text(out)
    m = re.search(r"SEQ (PASS|FAIL): (\d+) frames, (\d+) without the window, (\d+) advanced.*", out)
    need(m, f"no result: {out[-300:]}")
    need(m[1] == "PASS", m[0])
    # A run that never saw the client proves nothing.
    need(int(m[4]) >= frames // 2, f"too few client frames: {m[0]}")
    return f"{m[4]} of {m[2]} frames advanced, none stale or half-drawn"


def g_seq_light(g):
    return seq(g, 2000, 600)


def g_seq_heavy(g):
    return seq(g, 20000, 200)


def tab_runs(out, switch_ms):
    """Colours over time from dlp-check CENTRE=1: (red, blue, changes, back-and-forths)."""
    def label(points):
        """The tab's colour at any of the points; the others may show the pointer or another window."""
        found = set()
        for rgb in points.split():
            r, g, b = (int(rgb[i:i + 2], 16) for i in (0, 2, 4))
            if g < 60 and max(r, b) > 200 and min(r, b) < 60:
                found.add("R" if r > b else "B")
        return found.pop() if len(found) == 1 else "?"
    runs = []
    n = {"R": 0, "B": 0, "?": 0}
    for rgb, t in re.findall(r"centre seq \d+ rgb ((?:[0-9a-f]{6} )+)t ([0-9.]+)", out):
        c = label(rgb)
        n[c] += 1
        if not runs or runs[-1][0] != c:
            runs.append((c, float(t)))
    back = sum(a[0] == c[0] != b[0] and c[1] - b[1] < switch_ms / 2 for a, b, c in zip(runs, runs[1:], runs[2:]))
    return n["R"], n["B"], max(len(runs) - 1, 0), back


def g_tabs(g, switches=30, switch_ms=400):
    """Red and blue tab, switched back and forth: the old tab must never show again."""
    g.ssh(SESSION + r'''
b=$(command -v google-chrome || command -v chromium || command -v chromium-browser) || { echo no Chrome or Chromium >&2; exit 1; }
rm -rf /tmp/tabprof; mkdir -p /tmp/tabprof
setsid $b --user-data-dir=/tmp/tabprof --password-store=basic --no-first-run --no-default-browser-check \
  --start-maximized --remote-debugging-port=9222 'data:text/html,<body style="background:red">' > /tmp/tabs.log 2>&1 < /dev/null &
for i in $(seq 75); do curl -s http://127.0.0.1:9222/json/version >/dev/null && break; sleep 0.2; done
curl -sf -X PUT 'http://127.0.0.1:9222/json/new?data:text/html,<body%20style=%22background:blue%22>' >/dev/null || {
  echo the browser did not start >&2; tail -5 /tmp/tabs.log >&2; exit 1; }
sleep 3''', timeout=40)

    def switch(check):
        g.ssh(f'''ids=$(curl -s http://127.0.0.1:9222/json/list | python3 -c 'import json,sys
print(*[t["id"] for t in json.load(sys.stdin) if t["type"] == "page"][:2])'); set -- $ids; [ $# = 2 ] || exit 1
for i in $(seq {switches // 2}); do for t in $1 $2; do
  curl -s http://127.0.0.1:9222/json/activate/$t >/dev/null; sleep {switch_ms / 1000}; done; done''', timeout=60)
        check.send_signal(2)
    try:
        out = _take_frames(g, 100000, {"CENTRE": "1"}, 10, switch)
    finally:
        g.ssh('pkill -f "[t]abprof"; true', check=False)
    (g.results / f"{g.name}-tabs.txt").write_text(out)
    red, blue, changes, back = tab_runs(out, switch_ms)
    need(red and blue and changes >= switches // 2, f"too few switches seen: red {red}, blue {blue}, changes {changes}")
    need(back == 0, f"the old tab came back {back} times in {changes} changes")
    return f"{changes} tab changes, none went back"


def viewer_rows(path):
    """(t_recv, t_presented, refresh_ns) of the frames that reached the panel."""
    rows = [r.split(",") for r in path.read_text().splitlines()[1:]]
    return [(int(r[4]), int(r[6]), int(r[7])) for r in rows if len(r) >= 9 and r[6].isdigit() and int(r[6])]


def g_viewer_restart(g):
    """A viewer that goes away and comes back gets a moving picture again."""
    _put_tool(g, "wlsync")
    _wlsync(g, "FULL=1 ITER=400", 25)
    counts = []
    for i in range(3):
        g.stop_viewer()
        time.sleep(0.5)
        g.start_viewer(f"restart{i}")
        time.sleep(2.5)
        g.stop_viewer()
        counts.append(len(viewer_rows(g.log(f"restart{i}.csv"))))
    g.start_viewer()
    g.ssh("pkill -x wlsync; true", check=False)
    need(min(counts) >= 60, f"frames on screen after each restart: {counts}")
    return f"frames on screen after each of 3 restarts: {counts}"


def kms_stats(g):
    """The guest display's counters since it booted."""
    text = g.ssh("cat /sys/module/virtio_gpu_nv/parameters/kms_stats").stdout
    return {k: int(v) for k, v in re.findall(r"(\w+) (\d+)", text)}


def g_hidden(g):
    """A viewer whose window gets no frame callbacks (hidden, or the host's screen off): the guest
    slows down but goes on, and never gets a buffer back that the host still holds."""
    _put_tool(g, "wlsync")
    _wlsync(g, "FULL=1 ITER=400", 25)
    try:
        g.stop_viewer()
        g.start_viewer("hidden", {"DLP_NO_CALLBACKS": "1"})
        time.sleep(1.5)
        a = kms_stats(g)
        time.sleep(5)
        b = kms_stats(g)
        g.stop_viewer()
        g.start_viewer("shown")
        time.sleep(2.5)
        g.stop_viewer()
    finally:
        g.ssh("pkill -x wlsync; true", check=False)
        g.stop_viewer()
        g.start_viewer()
    fps = (b["flips"] - a["flips"]) / 5
    need(3 <= fps <= 30, f"{fps:.0f} fps while hidden, expected about 10")
    need(b["forced"] == a["forced"], f"{b['forced'] - a['forced']} flips without the host's release while hidden")
    shown = len(viewer_rows(g.log("shown.csv")))
    need(shown >= 60, f"only {shown} frames once shown again")
    return f"{fps:.0f} fps while hidden, {shown} frames in 2.5 s once shown again"


def g_ownership(g):
    """No flip so far gave the desktop a buffer that the host still held."""
    s = kms_stats(g)
    need(s.get("flips"), f"no display counters: {s}")
    need(not s["forced"] and not s["dropped"], f"{s['forced']} flips forced, {s['dropped']} dropped, of {s['flips']}")
    return f"{s['flips']} flips, none before the host's release; {s['watchdog']} not paced by the host"


def crc_table(text):
    return dict(re.findall(r"seq (\d+) buffer \d+ crc (0x[0-9a-f]+)", text))


def g_crc(g):
    """Frames drawn by a test program, compared pixel for pixel. Ends the desktop session."""
    _put_tool(g, "presenter")
    g.ssh("sudo systemctl stop cosmic-greeter gdm plasmalogin sddm getty@tty1 2>/dev/null; sudo loginctl terminate-seat seat0; sleep 1.5", check=False)
    drawn, sizes = [], ((500, 400, 60), (512, 400, 60), (1920, 1080, 20))

    def draw(check):
        for i, (w, h, n) in enumerate(sizes):
            env = f"W={w} H={h} FRAMES={n} FPS=30 CHECK=1 SEQ0={(1000 + i) * 1000}"
            p = g.ssh(f'''if id -nG | grep -qw render; then env {env} /tmp/presenter /dev/dri/renderD128
else sudo env {env} setpriv --reuid user --regid render --init-groups /tmp/presenter /dev/dri/renderD128; fi 2>&1''', timeout=60)
            drawn.append(p.stdout)
        time.sleep(0.5)
        check.send_signal(2)
    out = _take_frames(g, 100000, {}, 10, draw)
    (g.results / f"{g.name}-crc.txt").write_text(out + "\n== guest\n" + "\n".join(drawn))
    want, got = crc_table("\n".join(drawn)), crc_table(out)
    total = sum(n for *_, n in sizes)
    need(len(want) == total, f"the guest drew {len(want)} of {total} frames: {''.join(drawn)[-300:]}")
    bad = [s for s, c in want.items() if got.get(s) != c]
    need(not bad, f"{len(bad)} of {total} frames differ or are missing, first seq {bad[:3]}")
    return f"{total} of {total} frames identical"


def g_reboot(g):
    """The guest restarts, its desktop comes back in the same mode and still shows correct frames."""
    before = getattr(g, "first_mode", None) or desktop_mode(g)  # g_crc has ended the session
    boot = g.ssh("cat /proc/sys/kernel/random/boot_id").stdout
    g.ssh("sudo systemctl reboot", timeout=10, check=False)
    t0 = time.monotonic()
    while time.monotonic() - t0 < 60:
        need(g.running(), "QEMU exited: " + g.tail("qemu.log"))
        p = g.ssh("cat /proc/sys/kernel/random/boot_id", timeout=5, check=False)
        if p.returncode == 0 and p.stdout != boot:
            break
        time.sleep(1)
    else:
        raise Failed("no answer 60 s after the reboot")
    took = time.monotonic() - t0
    wait_desktop(g)
    time.sleep(3)
    after = desktop_mode(g)
    need(after == before, f"{after} after the reboot, {before} before")
    return f"back in {took:.0f} s at {after}; {seq(g, 2000, 300)}"


def g_hard_reset(g, times=2):
    """The guest is cut off mid-work, as in a crash: the host drops everything it had, and it comes back."""
    held = []
    for _ in range(times):
        boot = g.ssh("cat /proc/sys/kernel/random/boot_id").stdout
        with g.control() as q:
            q.cmd("system_reset")
        t0 = time.monotonic()
        while time.monotonic() - t0 < 60:
            need(g.running(), "QEMU exited: " + g.tail("qemu.log"))
            p = g.ssh("cat /proc/sys/kernel/random/boot_id", timeout=5, check=False)
            if p.returncode == 0 and p.stdout != boot:
                break
            time.sleep(1)
        else:
            raise Failed("no answer 60 s after the reset")
        wait_desktop(g)
        time.sleep(3)
        log = g.log("backend.log").read_text(errors="replace")
        held.append(int(re.findall(r"device reset: dropping the guest's (\d+) handle", log)[-1]))
    # Each session leaves about as much behind; what is dropped must not add up.
    need(held[-1] < 1.5 * held[0] + 50, f"handles dropped at each reset: {held}")
    return f"back {times} times; handles dropped {held}; {seq(g, 2000, 300)}"


BAD_GUEST = r"BUG:|WARNING:|Oops|Call Trace|soft lockup|never released buffer|flip_done timed out|hung_task|blocked for more than"
BAD_BACKEND = r" ERROR |panicked|event_vq full"
BAD_QEMU = r"kvm run failed|error:|Assertion"


def log_problems(logs):
    """{"where: message": first line} for every kind of problem in the given logs."""
    found = {}
    for where, body, pattern in logs:
        for line in body.splitlines():
            m = re.search(pattern, line)
            if m:
                found.setdefault(f"{where}: {m[0].strip()}", line.strip())
    return found


def g_logs(g):
    text = g.ssh("sudo dmesg", check=False).stdout
    (g.results / f"{g.name}-dmesg.txt").write_text(text)
    need(text, "could not read the guest's kernel log")
    found = log_problems((("guest", text, BAD_GUEST),
                          ("backend", g.log("backend.log").read_text(errors="replace"), BAD_BACKEND),
                          ("qemu", g.log("qemu.log").read_text(errors="replace"), BAD_QEMU)))
    if found:
        raise Failed("; ".join(f"{k} ({v[:140]})" for k, v in found.items()), found)
    return "no errors in the kernel, backend or QEMU logs"


def g_shutdown(g):
    t0 = time.monotonic()
    try:
        g.down()
    except Error as e:
        raise Failed(str(e)) from None
    took = time.monotonic() - t0
    end = g.tail("supervisor.log", 1).strip()
    need(end == "qemu: exit status: 0", f"QEMU ended with: {end or 'nothing'}")
    return f"clean, {took:.0f} s"


SMOKE = {"desktop": g_desktop, "driver": g_driver, "mode": g_mode, "input": g_input, "picture": g_picture}
FULL = SMOKE | {"seq-light": g_seq_light, "seq-heavy": g_seq_heavy, "tabs": g_tabs,
                "pointer": g_pointer, "viewer-restart": g_viewer_restart, "hidden": g_hidden, "ownership": g_ownership, "logs": g_logs,
                "crc": g_crc, "reboot": g_reboot, "hard-reset": g_hard_reset, "ownership-end": g_ownership}


def g_safe_desktop(g):
    """Its desktop comes up on the plain display, and NVIDIA's driver is not in use."""
    t0 = time.monotonic()
    while time.monotonic() - t0 < 90:
        p = g.ssh(SESSION + f'test -n "$WAYLAND_DISPLAY" && {DESKTOPS}', timeout=8, check=False)
        if p.returncode == 0 and p.stdout.strip():
            break
        time.sleep(1)
    else:
        raise Failed("no desktop after 90 s: " + (p.stderr.strip()[-200:] or "SSH answers, no session"))
    need(g.ssh("test -e /dev/nvidia0", check=False).returncode == 1, "/dev/nvidia0 exists in safe mode")
    time.sleep(8)  # software rendering takes its time
    return f"{p.stdout.strip().replace(chr(10), ', ')} after {time.monotonic() - t0:.0f} s"


def g_safe_picture(g):
    detail = g_picture(g)
    need(int(detail.split("x")[0]) >= 1024, f"too small to work in: {detail}")
    return detail


SAFE = {"desktop": g_safe_desktop, "picture": g_safe_picture, "shutdown": g_shutdown}
END = {"logs-end": g_logs, "shutdown": g_shutdown}


# --- perf

def frame_stats(rows):
    """Rate and late frames on the panel, without the client's first and last moments."""
    rows = rows[20:-10]
    need(len(rows) > 100, f"only {len(rows)} frames on screen; was the window hidden?")
    gaps = [(b[1] - a[1]) / 1e6 for a, b in zip(rows, rows[1:])]
    refresh = rows[-1][2] / 1e6
    return {"fps": round(1e3 * len(gaps) / sum(gaps), 1),
            "late_per_1000": round(1e3 * sum(x > 1.5 * refresh for x in gaps) / len(gaps), 1), "hz": round(1e3 / refresh)}


def _latency(text, who):
    m = re.search(r"commit->presented .*? p50 ([\d.]+) p95 ([\d.]+)", text)
    need(m, f"{who}: no result: {text[-300:]}")
    return float(m[1]), float(m[2])


def p_perf(g):
    _put_tool(g, "wlsync")
    m, host = {}, {}
    for name, env in (("steady", "FULL=1 ITER=400 SECS=12"), ("sporadic", "FULL=1 ITER=1 GAP_MS=200 SECS=10")):
        g.stop_viewer()
        g.start_viewer(name)
        time.sleep(1)
        text = g.ssh(SESSION + f"{env} /tmp/wlsync 2>&1", timeout=40).stdout
        g.stop_viewer()
        m[f"guest_{name}_p50_ms"], m[f"guest_{name}_p95_ms"] = _latency(text, "guest")
        if name == "steady":
            m |= {f"panel_{k}": v for k, v in frame_stats(viewer_rows(g.log("steady.csv"))).items()}
        e = dict(x.split("=") for x in env.split())
        p = sh(TOOLS["wlsync-host"], timeout=40, env=e)
        host[f"host_{name}_p50_ms"], host[f"host_{name}_p95_ms"] = _latency(p.stdout + p.stderr, "host")
        if name == "steady":
            fps = re.search(r"= ([\d.]+) fps", p.stdout)
            host["host_fps"] = float(fps[1])
    g.start_viewer()
    m |= host
    g.perf = m
    return (f"{m['panel_fps']} fps on the {m['panel_hz']} Hz panel (host {m['host_fps']}), "
            f"{m['panel_late_per_1000']} late per 1000; sporadic p50/p95 {m['guest_sporadic_p50_ms']}/{m['guest_sporadic_p95_ms']} ms"
            f" (host {m['host_sporadic_p50_ms']}/{m['host_sporadic_p95_ms']})"), m


def gate(m):
    """The goal of 0.1 (docs/plans): next to the same program on the host, a guest misses at most
    1 frame per 1000 more and shows each less than one frame later. Returns what falls short."""
    hz = m["panel_hz"]
    missed = {k: max(0, 1000 * (1 - m[f"{k}_fps"] / hz)) for k in ("panel", "host")}
    more = missed["panel"] - missed["host"]
    # Frame rates are measured to 0.1 fps, which is 1 frame per 1000 at 120 Hz.
    short = [f"misses {more:.0f} frames per 1000 more than the host"] if more > 1 + 100 / hz else []
    for name in ("steady", "sporadic"):
        added = m[f"guest_{name}_p50_ms"] - m[f"host_{name}_p50_ms"]
        if added >= 1000 / hz:
            short.append(f"{name}: {added:.1f} ms later than on the host, a frame is {1000 / hz:.1f} ms")
    return short


def p_gate(g):
    """Judges what `perf` measured. The clocks of an idle GPU change the result: lock them first,
    as docs/building.md says."""
    m = getattr(g, "perf", None)
    need(m, "nothing was measured")
    short = gate(m)
    need(not short, "; ".join(short))
    return "within 1 frame per 1000 and one frame of latency of the host"


PERF = {"desktop": g_desktop, "perf": p_perf, "gate": p_gate}


# --- running and reporting

def known_for(check, guest):
    for k in tomllib.loads((ROOT / "tests/known-failures.toml").read_text()).get("known", []):
        if k["check"] == check.removesuffix("-end") and k.get("guest") in (None, guest):
            return k
    return None


def judge(check, guest, fn):
    """Run one check and turn its outcome into a result row."""
    t0, metrics = time.monotonic(), {}
    known = known_for(check, guest)
    try:
        detail = fn()
        if isinstance(detail, tuple):
            detail, metrics = detail
        status = "fixed" if known and not known.get("sometimes") else "pass"
        if status == "fixed":
            detail += " (listed as a known failure)"
    except (Failed, Error, OSError, ValueError, AttributeError, subprocess.SubprocessError) as e:
        detail = str(e) or type(e).__name__
        tests = getattr(e, "tests", set())
        covered = known and (not known.get("tests") or tests and tests <= set(known["tests"]))
        status = "known" if covered else "fail"
    return {"check": check, "status": status, "seconds": round(time.monotonic() - t0, 1), "detail": detail, "metrics": metrics}


MARK = {"pass": "ok   ", "fail": "FAIL ", "known": "known", "fixed": "FIXED", "skip": "skip "}


def show(r):
    print(f"  {MARK[r['status']]} {r['check']:15} {r['seconds']:5.1f} s  {r['detail'].splitlines()[0][:200] if r['detail'] else ''}", flush=True)


def versions():
    git = lambda *a: sh("git", *a).stdout.strip()  # noqa: E731
    return {"commit": git("rev-parse", "--short", "HEAD"), "uncommitted_files": len(git("status", "--short").splitlines()),
            "host_driver": open("/sys/module/nvidia/version").read().strip(), "host_kernel": os.uname().release}


def save(out, tier, guest, rows, t0):
    data = {"tier": tier, "guest": guest, "time": time.strftime("%Y-%m-%d %H:%M:%S"), "seconds": round(time.monotonic() - t0),
            "ok": all(r["status"] != "fail" for r in rows), "versions": versions(), "checks": rows}
    (out / f"{tier}{'-' + guest if guest else ''}.json").write_text(json.dumps(data, indent=1))
    return data


def previous_good(tier, guest, before):
    """The latest passing result of the same tier and guest, older than this run."""
    name = f"{tier}{'-' + guest if guest else ''}.json"
    for d in sorted((p for p in RESULTS.glob("*") if p.name < before), reverse=True):
        if (d / name).exists():
            data = json.loads((d / name).read_text())
            if data["ok"]:
                return data
    return None


def compare(new, old):
    if not old:
        print("  nothing to compare with yet")
        return
    print(f"  against {old['time']} ({old['versions']['commit']}):")
    was, same = {r["check"]: r for r in old["checks"]}, True
    for r in new["checks"]:
        o = was.pop(r["check"], None)
        if not o or o["status"] != r["status"]:
            print(f"    {r['check']}: {o['status'] if o else 'not run'} -> {r['status']}")
            same = False
        for k, v in r["metrics"].items():
            b = o and o["metrics"].get(k)
            if b is not None and abs(v - b) > max(0.05 * abs(b), 0.5):
                print(f"    {k}: {b} -> {v}")
                same = False
    for name in was:
        print(f"    {name}: not run this time")
        same = False
    if same:
        print("    no change")


def run_quick(out):
    t0 = time.monotonic()
    print("quick")
    # Compile before any test runs, as some measure time. Errors show up again in the checks.
    for build in (q_backend, q_viewer, q_service, q_manager):
        with contextlib.suppress(OSError):
            build(extra=("--no-run",))
    with cf.ThreadPoolExecutor() as pool:
        futures = [pool.submit(judge, name, None, fn) for name, fn in QUICK.items()]
        for f in cf.as_completed(futures):
            show(f.result())
    return save(out, "quick", None, [f.result() for f in futures], t0)


def run_guest(out, tier, name):
    checks = SAFE if tier == "safe" else {"smoke": SMOKE, "full": FULL, "perf": PERF}[tier] | END
    t0, rows = time.monotonic(), []
    print(f"{tier} {name}")
    g = Guest(name, throwaway=True)
    g.results = out

    def step(check, fn):
        rows.append(judge(check, name, fn))
        show(rows[-1])
        return rows[-1]["status"] not in ("fail", "known")
    try:
        if step("start", lambda: start(g, tier == "safe")):
            alive = True
            for check, fn in checks.items():
                if alive:
                    ok = step(check, lambda: fn(g))
                    if not ok and check != "shutdown":
                        # After a failure, only go on with a guest that still answers.
                        alive = g.running() and g.ssh("true", timeout=8, check=False).returncode == 0
                else:
                    rows.append({"check": check, "status": "skip", "seconds": 0, "detail": "the guest no longer answers", "metrics": {}})
                    show(rows[-1])
    finally:
        g.down(force=True)
        if g.log("supervisor.log").exists():
            for kind in ("backend.log", "qemu.log", "serial.log", "viewer.log", "supervisor.log"):
                src = g.log(kind)
                if src.exists():
                    (out / f"{name}-{kind}").write_bytes(src.read_bytes())
    return save(out, tier, name, rows, t0)


# A bus of its own, so nothing of the user's session is reachable from the private desktop.
BUS_CONF = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>
"""


LIBRARIES = ("/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib", "/run/opengl-driver/lib")


def matching_libraries(d):
    """The environment for GPU programs between a driver update and the next reboot, when the
    installed libraries don't fit the loaded kernel module: the ones we staged for it."""
    ver = driver.running()
    stage = BUILD / "exp4/nvidia-stage/lib"
    if not ver or any(Path(p, f"libnvidia-glcore.so.{ver}").exists() for p in LIBRARIES) \
            or not (stage / f"libnvidia-glcore.so.{ver}").exists():
        return {}
    print(f"  (the installed NVIDIA libraries don't fit the loaded driver {ver}, so the private screen uses the staged ones; "
          "a reboot ends this)", flush=True)
    gbm = d / "gbm"
    gbm.mkdir(exist_ok=True)
    (gbm / "nvidia-drm_gbm.so").unlink(missing_ok=True)
    (gbm / "nvidia-drm_gbm.so").symlink_to(stage / "libnvidia-allocator.so.1")
    return {"LD_LIBRARY_PATH": str(stage), "GBM_BACKENDS_PATH": str(gbm)}


@contextlib.contextmanager
def private_screen():
    """A headless GNOME Shell with a virtual 120 Hz monitor, which the viewer and other Wayland
    programs started meanwhile use. Windows on the user's desktop would get in the way, and one
    hidden behind others gets no frames. On another desktop than GNOME the tests are also how
    desklab gets tried there, so they use the real one, and say so first."""
    here = os.environ.get("XDG_CURRENT_DESKTOP", "")
    if "GNOME" not in here.upper() or not (shutil.which("gnome-shell") and shutil.which("dbus-run-session")):
        print(f"  Windows open on your desktop ({here or 'unknown'}) from now on. Leave them uncovered: a covered one gets no frames.", flush=True)
        yield
        return
    d = BUILD / "run/screen"
    sock = d / "rt/desklab-test"
    (d / "rt").mkdir(parents=True, exist_ok=True)
    (d / "rt").chmod(0o700)
    (d / "bus.conf").write_text(BUS_CONF)
    sock.unlink(missing_ok=True)
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS")}
    env |= {f"XDG_{k}_HOME": str(d / "home" / k.lower()) for k in ("CONFIG", "DATA", "CACHE", "STATE")}
    env |= {"XDG_RUNTIME_DIR": str(d / "rt"), "GSETTINGS_BACKEND": "memory"} | (libraries := matching_libraries(d))
    with open(d / "screen.log", "wb") as log:
        p = subprocess.Popen(["dbus-run-session", f"--config-file={d / 'bus.conf'}", "--", "gnome-shell", "--headless",
                              "--no-x11", f"--wayland-display={sock.name}", "--virtual-monitor", "2560x1440@120"],
                             stdin=subprocess.DEVNULL, stdout=log, stderr=log, env=env, start_new_session=True)
    old = {k: os.environ.get(k) for k in ("XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "DISPLAY", "DLP_ASSUME_VSYNC", *libraries)}
    try:
        t0 = time.monotonic()
        while b"GNOME Shell started" not in (d / "screen.log").read_bytes():
            if p.poll() is not None or time.monotonic() - t0 > 20:
                raise Error(f"the private screen did not start; see {(d / 'screen.log').relative_to(ROOT)}")
            time.sleep(0.2)
        os.environ |= {"XDG_RUNTIME_DIR": str(d / "rt"), "WAYLAND_DISPLAY": sock.name, "DLP_ASSUME_VSYNC": "1"} | libraries  # dlp-check needs them, too
        os.environ.pop("DISPLAY", None)
        yield
    finally:
        for k, v in old.items():
            os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
        with contextlib.suppress(ProcessLookupError):
            os.killpg(p.pid, signal.SIGTERM)
        with contextlib.suppress(subprocess.TimeoutExpired):
            p.wait(5)
        with contextlib.suppress(ProcessLookupError):
            os.killpg(p.pid, signal.SIGKILL)
        p.wait()


def keep_awake():
    """A process that keeps the host's screen on while it runs, or None. GNOME listens to its
    own tool only; elsewhere this helps where logind is asked, and the viewer asks the compositor
    (DLP_KEEP_AWAKE)."""
    args = ["--what=idle:sleep", "--who=desklab", "--why=tests", "sleep", "infinity"]
    if "GNOME" in os.environ.get("XDG_CURRENT_DESKTOP", "").upper() and shutil.which("gnome-session-inhibit"):
        args = ["gnome-session-inhibit", "--inhibit", "idle", "--reason", "desklab tests", "--inhibit-only"]
    elif shutil.which("systemd-inhibit"):
        args.insert(0, "systemd-inhibit")
    else:
        print("  (nothing here can keep the screen on: do so yourself, a sleeping GPU can stop a guest)", flush=True)
        return None
    return subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            start_new_session=True)


@contextlib.contextmanager
def undisturbed(on_desktop=False):
    """Being told to stop still cleans up; GNOME doesn't blank the screen for being idle
    meanwhile (that stops the frames, and a sleeping GPU can kill the guest); no window and no
    question about host shortcuts appears on the user's desktop. With on_desktop the windows do,
    in the right half of the screen."""
    def stop(*_):
        raise SystemExit("stopped")
    old = {sig: signal.signal(sig, stop) for sig in (signal.SIGTERM, signal.SIGHUP)}
    awake = keep_awake()
    ours = {"DLP_NO_INHIBIT": "1", "DLP_KEEP_AWAKE": "1"} | ({"DLP_RIGHT_HALF": "1"} if on_desktop else {})
    os.environ |= ours
    try:
        with contextlib.nullcontext() if on_desktop else private_screen():
            yield
    finally:
        for k in ours:
            os.environ.pop(k, None)
        if awake:
            os.killpg(awake.pid, signal.SIGTERM)  # systemd-inhibit's child too
            awake.wait()
        for sig, handler in old.items():
            signal.signal(sig, handler)


def run(tier, guests, do_compare):
    missing = [str(p) for p in TOOLS.values() if not p.exists()]
    if tier != "quick" and missing:
        raise Error(f"missing {', '.join(missing)}: run scripts/build.sh tools")
    if tier != "quick" and (other := guest.active()):
        raise Error(f"{other['name']} is running; tests need it shut down (desklab down {other['name']})")
    stamp = time.strftime("%Y%m%d-%H%M%S")
    out = RESULTS / stamp
    out.mkdir(parents=True)
    results = []
    for g in [None] if tier == "quick" else guests:
        if tier == "quick":
            data = run_quick(out)
        else:
            with undisturbed(on_desktop=tier == "perf"):
                data = run_guest(out, tier, g)
        results.append(data)
        if do_compare:
            compare(data, previous_good(tier, g, stamp))
    bad = [r["check"] for d in results for r in d["checks"] if r["status"] == "fail"]
    print(f"{'FAILED: ' + ', '.join(bad) if bad else 'passed'}; {sum(d['seconds'] for d in results)} s; {out.relative_to(ROOT)}")
    return not bad


def main():
    p = argparse.ArgumentParser(prog="desklab test", description="Run the tests. Guests run on a throwaway copy of their disk.")
    p.add_argument("tier", choices=("quick", "smoke", "safe", "full", "perf"),
                   help="quick: no VM, seconds; smoke: about 1 minute per guest; safe: the same in safe mode; full: about 5; "
                        "perf: frame rate and latency, fills the host's screen for some seconds")
    p.add_argument("guest", nargs="*", help="default: all guests")
    p.add_argument("--compare", action="store_true", help="show what changed since the last good run")
    a = p.parse_args()
    try:
        for n in a.guest:
            Guest(n)  # a wrong name fails before anything runs
        if a.tier == "quick" and a.guest:
            raise Error("the quick tests don't use a guest")
        sys.exit(0 if run(a.tier, a.guest or guest.names(), a.compare) else 1)
    except Error as e:
        sys.exit(f"desklab test: {e}")
    except KeyboardInterrupt:
        sys.exit(130)


if __name__ == "__main__":
    main()
