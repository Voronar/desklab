"""A guest as the tests see it: started and stopped through desklab-service (docs/api.md), and
reached over SSH and QEMU's control socket. The tests run in the repository, so they know where
its files are: build/run/<name>.test/ for a throwaway copy."""
import http.client
import json
import os
import socket
import subprocess
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
RUN = BUILD / "run"
# Where the programs are, which can be elsewhere than the guests (scripts/build.sh).
BUILT = BUILD / os.environ.get("DESKLAB_BUILD_TAG", "")
SERVICE = BUILT / "target-service/release/desklab-service"
SSH_KEY = BUILD / "ssh/desklab_ed25519"
SESSION_ENV = ("WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE",
               "DBUS_SESSION_BUS_ADDRESS")


class Error(Exception):
    """Something the user can act on; printed without a traceback."""


class _Connection(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(str(RUN / "api.sock"))


def api(method, path, body=None, timeout=60):
    """One call. The service is started when it doesn't run; it outlives us."""
    for attempt in range(100):
        c = _Connection("desklab", timeout=timeout)
        try:
            c.request(method, f"/v1/{path}", json.dumps(body) if body is not None else None)
            r = c.getresponse()
            data = r.read()
            break
        except (FileNotFoundError, ConnectionRefusedError):
            if attempt == 0:
                if not SERVICE.exists():
                    raise Error(f"missing {SERVICE}: run scripts/build.sh service") from None
                env = {k: v for k, v in os.environ.items() if not k.startswith("DLP_")}
                subprocess.Popen([SERVICE], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL, start_new_session=True, env=env)
            time.sleep(0.05)
        finally:
            c.close()
    else:
        raise Error("the desklab service does not answer")
    if r.status >= 400:
        raise Error(json.loads(data)["error"]["message"])
    return json.loads(data) if r.getheader("Content-Type") == "application/json" else data


def session_env():
    """Where a window opens: on the desktop of whoever asks for it."""
    return {k: v for k, v in os.environ.items() if k in SESSION_ENV or k.startswith("DLP_")}


def names():
    """The repository's guests; VMs made in the manager aren't tested."""
    return sorted(p.stem for p in (ROOT / "guests").glob("*.toml"))


def active():
    """The VM that runs now, if any."""
    return next((v for v in api("GET", "vms") if v["state"] != "off"), None)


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

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.f.close()  # it keeps the socket open, and QEMU serves one client at a time
        self.sock.close()


class Guest:
    def __init__(self, name, throwaway=False):
        if name not in names():
            raise Error(f"no guest '{name}'; there are: {', '.join(names())}")
        self.name, self.throwaway = name, throwaway
        self.conf = tomllib.loads((ROOT / f"guests/{name}.toml").read_text())
        self.home = RUN / name
        self.run = RUN / f"{name}.test" if throwaway else self.home

    def vm(self):
        return api("GET", f"vms/{self.name}")

    def running(self):
        return self.vm()["state"] in ("running", "stopping")

    def _tag(self):
        try:
            return json.loads((self.run / "state.json").read_text())["tag"]
        except (OSError, ValueError, KeyError):
            return "none"

    def log(self, kind):
        return self.run / "logs" / f"{self._tag()}.{kind}"

    def tail(self, kind, n=8):
        try:
            return "".join(f"  {x}\n" for x in self.log(kind).read_text(errors="replace").splitlines()[-n:])
        except OSError:
            return ""

    def up(self, window=True, safe=False, timeout=90):
        """Start it and wait until it answers SSH, or in safe mode only until QEMU runs, as the
        checks there wait themselves. Returns the seconds it took."""
        api("POST", f"vms/{self.name}/start",
            {"safe": safe, "window": window, "temporary": self.throwaway, "env": session_env()})
        # NVIDIA's libraries may have to be downloaded first.
        while (v := self.vm())["state"] == "starting":
            time.sleep(0.2)
        t0 = time.monotonic()
        while True:
            if v["state"] == "off":
                raise Error(f"{self.name} did not start: {(v['problem'] or {}).get('message', 'no reason given')}")
            if safe or self.ssh("true", timeout=5, check=False).returncode == 0:
                return time.monotonic() - t0
            if time.monotonic() - t0 > timeout:
                raise Error(f"{self.name} runs but does not answer SSH after {timeout} s; logs: {self.log('*')}")
            time.sleep(0.5)
            v = self.vm()

    def down(self, force=False, timeout=70):
        """Shut it down, through QEMU's agent in the guest. False if it was not running."""
        if self.vm()["state"] == "off":
            return False
        api("POST", f"vms/{self.name}/stop", {"force": force})
        t0 = time.monotonic()
        while (v := self.vm())["state"] != "off":
            if v["problem"] and v["problem"]["code"] == "stop_timeout" or time.monotonic() - t0 > timeout:
                raise Error((v["problem"] or {}).get("message", f"{self.name} did not stop in {timeout} s"))
            time.sleep(0.1)
        return True

    def start_viewer(self, frame_log="viewer", env=None):
        api("POST", f"vms/{self.name}/window", {"env": session_env() | (env or {}), "frame_log": frame_log})

    def stop_viewer(self):
        """Its frame log is complete afterwards."""
        api("DELETE", f"vms/{self.name}/window")

    def screenshot(self):
        """PNG, as the picture reaches the host."""
        return api("GET", f"vms/{self.name}/screenshot")

    def control(self):
        return Qmp(self.run / "control.sock")

    def ssh_args(self):
        return ["ssh", "-F", "/dev/null", "-p", str(self.conf["port"]), "-i", str(SSH_KEY), "-o", "BatchMode=yes",
                "-o", f"UserKnownHostsFile={self.home}/known_hosts", "-o", "StrictHostKeyChecking=accept-new",
                "-o", "IdentitiesOnly=yes", "-o", "ConnectTimeout=5", "-o", "LogLevel=ERROR", "user@127.0.0.1"]

    def ssh(self, command, timeout=30, check=True, input=None, text=True):
        kw = {"input": input} if input is not None else {"stdin": subprocess.DEVNULL}
        args = [*self.ssh_args(), command]
        try:
            p = subprocess.run(args, capture_output=True, text=text, timeout=timeout, **kw)
        except subprocess.TimeoutExpired:
            p = subprocess.CompletedProcess(args, 124, "" if text else b"", f"timed out after {timeout} s")
        if check and p.returncode:
            err = p.stderr if isinstance(p.stderr, str) else p.stderr.decode(errors="replace")
            raise Error(f"in {self.name}: {command[:80]!r} failed ({p.returncode}): {err.strip()[-400:]}")
        return p


# What a command in the guest needs to reach the user's graphical session.
SESSION = ('export XDG_RUNTIME_DIR=/run/user/$(id -u); '
           'export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus '
           'WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls -d wayland-? 2>/dev/null | head -1) '
           'HYPRLAND_INSTANCE_SIGNATURE=$(ls $XDG_RUNTIME_DIR/hypr 2>/dev/null | head -1) '
           'NIRI_SOCKET=$(ls -d $XDG_RUNTIME_DIR/niri.*.sock 2>/dev/null | head -1); ')
