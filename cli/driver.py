"""Which NVIDIA drivers a guest can use, for scripts that run before anything is built:
`python3 -I cli/driver.py` checks this computer's (scripts/check-host.sh does). The service has
the same rules in service/src/driver.rs."""
import re
import sys
from pathlib import Path

# The list that the service has built in: (release, tested) with tables of their own.
_LIST = Path(__file__).resolve().parent.parent / "service/drivers.txt"
_ROWS = [x.split() for x in _LIST.read_text().splitlines() if x.strip() and not x.startswith("#")]
TABLES = tuple(r[0] for r in _ROWS)
TESTED = tuple(r[0] for r in _ROWS if r[1:] == ["tested"])


def running():
    """The version of the loaded kernel module; None without one."""
    try:
        return Path("/sys/module/nvidia/version").read_text().strip()
    except OSError:
        return None


def is_open():
    try:
        return "Open Kernel Module" in Path("/proc/driver/nvidia/version").read_text()
    except OSError:
        return False


def parse(version):
    """As the backend does: three numbers, or it refuses to start."""
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", version or "")
    return tuple(map(int, m.groups())) if m else None


def judge(version, open_modules):
    """("ok" | "note" | "stop", what to tell the user)"""
    if not version:
        return "stop", "the NVIDIA driver is not loaded"
    v = parse(version)
    if not v:
        return "stop", f"NVIDIA driver {version} is not supported (its version isn't three numbers)"
    if v < parse(TABLES[0]):
        return "stop", f"NVIDIA driver {version} is too old; the oldest that can work is {TABLES[0]}"
    if not open_modules:
        return "stop", f"NVIDIA driver {version} runs with the closed kernel modules; desklab needs the open ones"
    if version in TESTED:
        return "ok", f"NVIDIA driver {version}, open kernel modules"
    if version in TABLES:
        return "note", f"NVIDIA driver {version} is known but not tested (tested: {', '.join(TESTED)})"
    near = max((t for t in TABLES if parse(t) < v), key=parse)
    return "note", (f"NVIDIA driver {version} is not known; it is treated like {near}, and some programs "
                    f"in the guest may fail (tested: {', '.join(TESTED)})")


def host():
    return judge(running(), is_open())


if __name__ == "__main__":
    level, text = host()
    print(level, text)
    sys.exit(level == "stop")
