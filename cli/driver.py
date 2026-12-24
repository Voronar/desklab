"""Which NVIDIA drivers a guest can use. `python3 -I cli/driver.py` checks this computer's
(scripts/check-host.sh does)."""
import re
import sys
from pathlib import Path

# Releases the backend and the guest module have tables of their own for; another one gets the
# nearest older one's. A unit test compares this with the module's source.
TABLES = ("535.129.03", "580.178.04", "595.71.05", "595.104.02", "595.112.07", "615.71.09", "620.73.04")
# Those the full tests passed on, with all guests.
TESTED = ("595.112.07",)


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
