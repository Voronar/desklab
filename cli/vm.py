"""One guest: its configuration, processes, sockets and SSH.

A running guest is four processes: a supervisor (`desklab _run`), the GPU backend, QEMU and
the viewer. The supervisor starts them and stops the rest when QEMU exits; their pids are in
<run dir>/state.json, which is how other commands find them. Only recorded pids are ever
signalled. Everything a guest has at run time is in build/run/<name>/ (mode 0700).
In safe mode there is no backend and no viewer: QEMU shows a plain display in its own window.
"""
import contextlib
import fcntl
import json
import os
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
import zlib
from pathlib import Path

import driver
import tools

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
RUN = BUILD / "run"
DISKS = BUILD / "disks"
QEMU = BUILD / "qemu/qemu-system-x86_64"
BACKEND = BUILD / "target/release/vhost-user-nvgpu"
VIEWER = BUILD / "target-viewer/release/desklab-viewer"
DLP_CHECK = BUILD / "exp2/dlp-check"
SSH_KEY = BUILD / "ssh/desklab_ed25519"
OVMF = Path("/usr/share/OVMF")
# Per guest, unless its file says otherwise. The VRAM cap leaves the host's desktop its share
# of this 8 GiB card.
DEFAULTS = {"cpus": 8, "mem_gib": 8, "vram_mib": 6144, "caps": "graphics,video,utility",
            "user": "user", "nixos": False, "base": None, "port": 0}


class Error(Exception):
    """Something the user can act on; printed without a traceback."""


def names():
    return sorted(p.stem for p in (ROOT / "guests").glob("*.toml"))


def _created():
    """Those made through desklab-service, which this command only takes care not to disturb."""
    return sorted(p.stem for p in (BUILD / "vms").glob("*.toml"))


def _start_time(pid):
    """Kernel start time of a live process, None if it is gone or a zombie."""
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
    except OSError:
        return None
    return None if fields[0] in "ZX" else int(fields[19])


class Qmp:
    def __init__(self, path, timeout=5):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(timeout)
        self.sock.connect(str(path))
        self.f = self.sock.makefile("rw")
        self.f.readline()
        self.cmd("qmp_capabilities")

    def cmd(self, name, **args):
        self.f.write(json.dumps({"execute": name, "arguments": args}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line:
                raise Error("QEMU closed the control connection")
            reply = json.loads(line)
            if "error" in reply:
                raise Error(f"QEMU: {name}: {reply['error']['desc']}")
            if "return" in reply:
                return reply["return"]

    def close(self):
        self.f.close()  # it keeps the socket open, and QEMU serves one client at a time
        self.sock.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class Guest:
    def __init__(self, name, throwaway=False):
        if name not in names() and name not in _created():
            raise Error(f"no guest '{name}'; there are: {', '.join(names())}")
        self.name = name
        self.conf = DEFAULTS | tomllib.loads(
            (BUILD / f"vms/{name}.toml" if name in _created() else ROOT / f"guests/{name}.toml").read_text())
        self.home = RUN / name
        # A throwaway guest runs on an overlay in its own run dir, so nothing it does is kept.
        self.throwaway = throwaway
        self.run = RUN / f"{name}.test" if throwaway else self.home
        self.disk = self.run / "throwaway.qcow2" if throwaway else DISKS / self.conf["disk"]
        self.logs = self.run / "logs"
        self.state_file = self.run / "state.json"

    # --- state

    def state(self):
        try:
            return json.loads(self.state_file.read_text())
        except (OSError, ValueError):
            return {}

    def pid(self, role):
        """The recorded pid of a role, if that very process still runs."""
        pid, started = self.state().get("procs", {}).get(role, (0, 0))
        return pid if pid and _start_time(pid) == started else None

    @contextlib.contextmanager
    def _edit_state(self):
        with open(self.run / "state.lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            state = self.state()
            yield state
            tmp = self.state_file.with_suffix(".new")
            tmp.write_text(json.dumps(state, indent=1))
            tmp.replace(self.state_file)

    def record(self, role, pid):
        with self._edit_state() as s:
            s.setdefault("procs", {})[role] = (pid, _start_time(pid))

    def running(self):
        return self.pid("qemu") is not None

    @property
    def safe(self):
        """Started in safe mode (only meaningful while it runs)."""
        return self.state().get("safe", False)

    def busy(self):
        return any(self.pid(r) for r in ("supervisor", "qemu", "backend", "viewer"))

    def log(self, kind):
        return self.logs / f"{self.state().get('tag', 'none')}.{kind}"

    # --- disks

    def prepare_disk(self):
        disk = DISKS / self.conf["disk"]
        if not disk.exists():
            base = self.conf["base"]
            if not base:
                raise Error(f"{self.name}: no disk {disk}")
            if not (DISKS / base).exists():
                raise Error(f"{self.name}: no base disk {DISKS / base}")
            qemu_img("create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", base, disk)
        if self.throwaway:
            self.disk.unlink(missing_ok=True)
            qemu_img("create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", disk, self.disk)

    def prepare_run_dir(self):
        for d in (RUN, self.home, self.run):
            d.mkdir(exist_ok=True, parents=True)
            d.chmod(0o700)
        self.logs.mkdir(exist_ok=True)
        own = self.home / "OVMF_VARS.fd"
        if not own.exists():
            shutil.copyfile(OVMF / "OVMF_VARS_4M.fd", own)
        if self.throwaway:
            shutil.copyfile(own, self.run / "OVMF_VARS.fd")

    # --- start

    def up(self, viewer=True, timeout=90, say=lambda *_: None, safe=False):
        """Start it and wait until it answers SSH; in safe mode, where the guest may have no
        SSH yet, only until QEMU runs."""
        if not self.conf["port"]:
            raise Error(f"{self.name} was made in the manager; start it there (this command can't yet)")
        for path in (QEMU,) if safe else (QEMU, BACKEND, VIEWER):
            if not path.exists():
                raise Error(f"missing {path.relative_to(ROOT)}: run scripts/build.sh")
        if not safe:
            level, text = driver.host()
            if level == "stop":
                raise Error(f"{text}.\n  Without acceleration it still starts: desklab up --safe {self.name}")
            if level == "note":
                say(f"note: {text}")
            last, now = self.last_driver(), driver.running()
            if last and last != now:
                say(f"note: {self.name} last ran with NVIDIA {last}, the host now has {now}")
        RUN.mkdir(exist_ok=True, parents=True)
        with open(RUN / "up.lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            other = active()
            if other:
                raise Error(f"{other.name} is {'being tested' if other.throwaway else 'running'}; "
                            f"one guest at a time (desklab down {other.name})")
            with socket.socket() as s:
                s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                try:
                    s.bind(("127.0.0.1", self.conf["port"]))
                except OSError:
                    raise Error(f"port {self.conf['port']} is in use by another program") from None
            self.prepare_run_dir()
            self.prepare_disk()
            try:
                iso = tools.iso(say)
            except tools.Failed as e:
                if not safe:
                    raise Error(f"guest tools disk: {e}") from None
                iso = tools.latest()
                say(f"note: guest tools disk: {e}")
            tag = time.strftime("%m%d-%H%M%S")
            self.state_file.unlink(missing_ok=True)
            with self._edit_state() as s:
                s.update(tag=tag, started=time.time(), safe=safe, tools=iso and str(iso))
            args = [sys.executable, "-I", str(ROOT / "cli/main.py"), "_run", self.name]
            args += ["--throwaway"] * self.throwaway + ["--no-viewer"] * (not viewer) + ["--safe"] * safe
            with open(self.log("supervisor.log"), "w") as out:
                p = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=out, stderr=out,
                                     start_new_session=True, cwd=ROOT)
            self.record("supervisor", p.pid)
        t0 = time.monotonic()
        say(f"{self.name}: starting")
        while time.monotonic() - t0 < timeout:
            if p.poll() is not None:
                raise Error(f"{self.name} did not start:\n{self._tail('supervisor.log')}{self._tail('qemu.log')}")
            if self.running() and (self._answers() if safe else
                                   self.ssh("true", timeout=5, check=False).returncode == 0):
                return time.monotonic() - t0
            time.sleep(0.5)
        if safe:
            raise Error(f"QEMU does not answer after {timeout} s; logs: {self.logs}/{tag}.*")
        raise Error(f"{self.name} runs but does not answer SSH after {timeout} s; logs: {self.logs}/{tag}.*")

    def _tail(self, kind, n=8):
        try:
            return "".join(f"  {x}\n" for x in self.log(kind).read_text(errors="replace").splitlines()[-n:])
        except OSError:
            return ""

    def _answers(self):
        """QEMU is past its start, window included, and serves its control connection."""
        try:
            self.control().close()
            return True
        except (OSError, ValueError):
            return False

    # --- the guest's NVIDIA libraries, which must be of the host driver's version

    def last_driver(self):
        try:
            return (self.home / "driver").read_text().strip()
        except OSError:
            return None

    def driver_problem(self):
        """Why the running guest can't use the GPU, and what to do; None if its libraries match.
        Asks the guest, as it may have changed since the last start."""
        # SSH can answer before the guest has taken the libraries from a new disk; starting the
        # service that does it waits for that, and does nothing once it's done.
        p = self.ssh("sudo -n systemctl start desklab-tools.service 2>/dev/null; "
                     "cat /var/lib/desklab/host-driver-version /opt/desklab/host-driver-version 2>/dev/null | head -1",
                     timeout=30, check=False)
        if p.returncode:
            return None  # no answer says nothing about its libraries
        have, want = p.stdout.strip(), driver.running()
        if have and not self.throwaway:
            (self.home / "driver").write_text(have + "\n")
        if have == want:
            return None
        if self.conf["nixos"]:
            fix = [f"desklab switch {self.name} <desktop>", f"desklab down {self.name}", f"desklab up {self.name}"]
        else:
            fix = [f"desklab down {self.name}", f"desklab up --safe {self.name}",
                   "in the guest, open the disk DESKLAB, and in a terminal there run: sudo bash install",
                   "shut the guest down", f"desklab up {self.name}"]
        what = f"has the libraries of NVIDIA {have}, but the host runs {want}" if have else "has no guest tools"
        return (f"{self.name} {what}, so its desktop can't use the GPU and the window may stay black. "
                "It runs and answers SSH. To fix it:\n"
                + "\n".join(f"  {n}. {x}" for n, x in enumerate(fix, 1)))

    def supervise(self, viewer=True, safe=False):
        """Body of `desklab _run`: owns the processes until QEMU exits."""
        def stop(*_):
            raise SystemExit(1)
        signal.signal(signal.SIGTERM, stop)
        signal.signal(signal.SIGINT, stop)
        for name in ("nvgpu.sock", "present.sock", "qmp.sock", "control.sock", "agent.sock"):
            (self.run / name).unlink(missing_ok=True)
        c, r = self.conf, self.run
        try:
            if safe:
                # Closing the window would cut the guest's power, so it does nothing. Zooming would
                # keep the window at its first 640x480, and the guest takes its size from it.
                gpu = ["-device", "virtio-vga", "-display",
                       "gtk,gl=off,zoom-to-fit=off,show-cursor=on,window-close=off" if viewer else "none"]
            else:
                backend = self._spawn("backend", [
                    BACKEND, "--socket", r / "nvgpu.sock", "--present-socket", r / "present.sock",
                    "--caps", c["caps"], "--vram-limit-mib", str(c["vram_mib"])], "backend.log",
                    env={"RUST_LOG": os.environ.get("RUST_LOG", "info")})
                self._wait_sockets(backend, "nvgpu.sock", "present.sock")
                gpu = ["-chardev", f"socket,id=nv,path={r}/nvgpu.sock", "-device",
                       "vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024,chardev=nv",
                       "-display", "none"]
            iso = self.state().get("tools")
            cd = ["-drive", f"if=none,id=tools,file={iso},format=raw,media=cdrom,readonly=on",
                  "-device", f"ide-cd,drive=tools,serial={tools.SERIAL}"] if iso else []
            qemu = self._spawn("qemu", [
                QEMU, "-name", f"desklab-{self.name}",
                "-machine", "q35,memory-backend=mem", "-accel", "kvm,honor-guest-pat=on",
                "-cpu", "host", "-smp", str(c["cpus"]), "-m", f"{c['mem_gib']}G",
                "-object", f"memory-backend-memfd,id=mem,size={c['mem_gib']}G,share=on",
                "-drive", f"if=pflash,format=raw,readonly=on,file={OVMF}/OVMF_CODE_4M.fd",
                "-drive", f"if=pflash,format=raw,file={r}/OVMF_VARS.fd",
                "-vga", "none", *gpu,
                "-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci",
                "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{c['port']}-:22", "-device", "virtio-net-pci,netdev=n0",
                "-drive", f"file={self.disk},if=virtio,format=qcow2,discard=unmap", *cd,
                # One client each: the viewer holds qmp.sock for input, control.sock is ours.
                "-qmp", f"unix:{r}/qmp.sock,server=on,wait=off",
                "-qmp", f"unix:{r}/control.sock,server=on,wait=off",
                # For QEMU's agent in the guest; desklab-service shuts it down that way.
                "-device", "virtio-serial-pci", "-chardev", f"socket,id=agent,path={r}/agent.sock,server=on,wait=off",
                "-device", "virtserialport,chardev=agent,name=org.qemu.guest_agent.0",
                "-serial", f"file:{self.log('serial.log')}"], "qemu.log",
                # GTK would otherwise read and write the user's desktop settings.
                env={"GSETTINGS_BACKEND": "memory"} if safe else None)
            self._wait_sockets(qemu, "qmp.sock", "control.sock")
            v = self.start_viewer() if viewer and not safe else None
            while qemu.poll() is None:
                if v:
                    v.poll()  # reap it when its window is closed
                time.sleep(0.2)
            print(f"qemu exit {qemu.returncode}", flush=True)
        finally:
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            self.stop_viewer()
            for role in ("qemu", "backend"):
                self._stop(role)
            if self.throwaway:
                self.disk.unlink(missing_ok=True)

    def _spawn(self, role, args, log, env=None):
        with open(self.log(log), "ab") as out:
            p = subprocess.Popen([str(a) for a in args], stdin=subprocess.DEVNULL, stdout=out,
                                 stderr=out, start_new_session=True, env=os.environ | (env or {}))
        self.record(role, p.pid)
        return p

    def _wait_sockets(self, proc, *socks, timeout=10):
        t0 = time.monotonic()
        while not all((self.run / s).exists() for s in socks):
            if proc.poll() is not None or time.monotonic() - t0 > timeout:
                raise SystemExit(f"{proc.args[0]} did not create its sockets")
            time.sleep(0.05)

    # --- viewer

    def start_viewer(self, csv="viewer.csv", env=None):
        if self.safe:
            raise Error(f"{self.name} runs in safe mode, in QEMU's own window")
        return self._spawn("viewer", [VIEWER, self.run / "present.sock", "--title", self.name,
                                      "--qmp", self.run / "qmp.sock", "--agent", self.run / "agent.sock",
                                      "--log", self.log(csv)], "viewer.log", env)

    def stop_viewer(self):
        self._stop("viewer", signal.SIGINT)  # it writes its CSV on SIGINT

    # --- stop

    def _stop(self, role, sig=signal.SIGTERM, timeout=5):
        pid = self.pid(role)
        if not pid:
            return
        os.kill(pid, sig)
        t0 = time.monotonic()
        while self.pid(role):
            with contextlib.suppress(ChildProcessError):
                os.waitpid(pid, os.WNOHANG)
            if time.monotonic() - t0 > timeout:
                os.kill(pid, signal.SIGKILL)
                timeout += 5
            time.sleep(0.05)

    def _wait_down(self, timeout, role):
        t0 = time.monotonic()
        while self.pid(role):
            if time.monotonic() - t0 > timeout:
                return False
            time.sleep(0.1)
        return True

    def down(self, force=False, timeout=40):
        """Shut the guest down cleanly. Returns False if it was not running."""
        if not self.busy():
            return False
        if self.running() and not force:
            asked = self.ssh("sudo -n systemctl poweroff", timeout=10, check=False)
            if self.safe and asked.returncode:
                # Perhaps no SSH in it yet: press the power button instead.
                with contextlib.suppress(OSError, ValueError, Error), self.control() as q:
                    q.cmd("system_powerdown")
            if not self._wait_down(timeout, "qemu"):
                raise Error(f"{self.name} did not shut down in {timeout} s; "
                            f"'desklab down --force {self.name}' cuts its power")
            self._wait_down(10, "supervisor")  # it stops the rest
        # Forced, or the supervisor is gone: stop what is left, here.
        for role in ("supervisor", "viewer", "qemu", "backend"):
            self._stop(role, timeout=15)
        if self.throwaway:
            self.disk.unlink(missing_ok=True)
        return True

    # --- talking to it

    def ssh_args(self, user=None):
        return ["ssh", "-F", "/dev/null", "-p", str(self.conf["port"]), "-i", str(SSH_KEY),
                "-o", f"UserKnownHostsFile={self.home}/known_hosts", "-o", "StrictHostKeyChecking=accept-new",
                "-o", "IdentitiesOnly=yes", "-o", "ConnectTimeout=5", "-o", "LogLevel=ERROR",
                f"{user or self.conf['user']}@127.0.0.1"]

    def ssh(self, command, timeout=30, check=True, input=None, text=True):
        args = self.ssh_args()
        args[1:1] = ["-o", "BatchMode=yes"]
        kw = {"input": input} if input is not None else {"stdin": subprocess.DEVNULL}
        try:
            p = subprocess.run([*args, command], capture_output=True, text=text, timeout=timeout, **kw)
        except subprocess.TimeoutExpired:
            p = subprocess.CompletedProcess(args, 124, "" if text else b"", f"timed out after {timeout} s")
        if check and p.returncode:
            err = p.stderr if isinstance(p.stderr, str) else p.stderr.decode(errors="replace")
            raise Error(f"in {self.name}: {command[:80]!r} failed ({p.returncode}): {err.strip()[-400:]}")
        return p

    def control(self):
        return Qmp(self.run / "control.sock")


def qemu_img(*args):
    tool = BUILD / "qemu/qemu-img"
    subprocess.run([str(tool) if tool.exists() else "qemu-img", *map(str, args)], check=True)


def active():
    """The guest that runs now, if any (a throwaway one included)."""
    for name in names() + _created():
        for throwaway in (False, True):
            g = Guest(name, throwaway)
            if g.busy():
                return g
    return None


# What a command in the guest needs to reach the user's graphical session.
SESSION = ('export XDG_RUNTIME_DIR=/run/user/$(id -u); '
           'export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus '
           'WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls -d wayland-? 2>/dev/null | head -1) '
           'HYPRLAND_INSTANCE_SIGNATURE=$(ls $XDG_RUNTIME_DIR/hypr 2>/dev/null | head -1) '
           'NIRI_SOCKET=$(ls -d $XDG_RUNTIME_DIR/niri.*.sock 2>/dev/null | head -1); ')


def ppm_to_png(data):
    """An 8-bit P6 image as PNG."""
    _, size, _, pixels = data.split(b"\n", 3)
    w, h = map(int, size.split())
    rows = b"".join(b"\0" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b""))


def host_frame(guest):
    """The next frame as it reaches the host, for desktops without a screenshot command (GNOME).
    There is one place for a viewer, so an open window closes for a moment."""
    had_viewer = guest.pid("viewer")
    guest.stop_viewer()
    try:
        with tempfile.TemporaryDirectory(dir=guest.run) as d:
            try:
                out = subprocess.run([str(DLP_CHECK), str(guest.run / "present.sock"), "1"], timeout=10, text=True,
                                     env=os.environ | {"DUMP": d, "DUMP_EVERY": "1"}, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout
            except subprocess.TimeoutExpired:
                out = "no frame within 10 s"
            frames = sorted(Path(d).glob("*.ppm"))
            if not frames:
                raise Error(f"{guest.name}: no picture from the guest: {out.strip()[-200:]}")
            return ppm_to_png(frames[-1].read_bytes())
    finally:
        if had_viewer:
            guest.start_viewer()


def safe_frame(guest):
    """The picture of QEMU's plain display."""
    with tempfile.TemporaryDirectory(dir=guest.run) as d, guest.control() as q:
        q.cmd("screendump", filename=f"{d}/s.ppm")
        return ppm_to_png(Path(d, "s.ppm").read_bytes())


def screenshot(guest, path):
    """Taken by the desktop itself where it can, so it shows what the guest thinks is on screen."""
    script = SESSION + '''d=$(mktemp -d); if command -v grim >/dev/null; then grim $d/s.png;
        elif command -v cosmic-screenshot >/dev/null; then
          cosmic-screenshot --interactive=false --modal=false --notify=false -s $d;
        elif command -v spectacle >/dev/null; then spectacle -b -n -f -o $d/s.png;
        else rm -rf $d; exit 0; fi >&2 && cat $d/*.png; rm -rf $d'''
    png = safe_frame(guest) if guest.safe else guest.ssh(script, text=False, timeout=20).stdout or host_frame(guest)
    if not png.startswith(b"\x89PNG"):
        raise Error(f"{guest.name}: no screenshot (is the desktop running?)")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)
