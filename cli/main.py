"""The desklab command. Run ./desklab --help."""
import argparse
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import vm  # noqa: E402
from vm import Error, Guest  # noqa: E402


def running(name):
    g = Guest(name)
    test = Guest(name, throwaway=True)
    if test.running():
        return test
    if not g.running():
        raise Error(f"{name} is not running (desklab up {name})")
    return g


def cmd_list(_):
    for name in vm.names():
        g, t = Guest(name), Guest(name, throwaway=True)
        state = "safe mode" if g.running() and g.safe else "running" if g.running() else "in a test" if t.running() else "leftovers" if g.busy() or t.busy() else "off"
        disk = vm.DISKS / g.conf["disk"]
        size = f"{disk.stat().st_blocks * 512 / 2**30:.1f} GiB" if disk.exists() else "not made yet"
        note = "resettable" if g.conf["base"] else ""
        print(f"{name:14} {state:10} ssh port {g.conf['port']}  disk {size:13} {note}".rstrip())


def cmd_up(a):
    g = Guest(a.guest)
    if g.running():
        print(f"{a.guest} is already running" + (" in safe mode" if g.safe else ""))
        return
    took = g.up(viewer=not a.no_viewer, say=print, safe=a.safe)
    if a.safe:
        print(f"{a.guest}: starts in QEMU's own window, without acceleration. "
              f"Shut it down inside, or with desklab down {a.guest}")
        return
    print(f"{a.guest}: up in {took:.0f} s")
    problem = g.driver_problem()
    if problem:
        raise Error(problem)


def cmd_down(a):
    g = Guest(a.guest)
    if not g.busy() and Guest(a.guest, throwaway=True).busy():
        g = Guest(a.guest, throwaway=True)
    print(f"{a.guest}: " + ("off" if g.down(force=a.force) else "was not running"))


def cmd_ssh(a):
    g = running(a.guest)
    args = g.ssh_args(os.environ.get("GUSER"))
    if a.command:
        args[1:1] = ["-o", "BatchMode=yes"]
    os.execvp("ssh", [*args, *a.command])


def cmd_view(a):
    g = running(a.guest)
    if g.pid("viewer") and not g.safe:
        print("its window is already open")
    else:
        g.start_viewer()


def cmd_shot(a):
    path = Path(a.file) if a.file else vm.BUILD / f"shots/{a.guest}-{time.strftime('%m%d-%H%M%S')}.png"
    vm.screenshot(running(a.guest), path)
    print(path)


def cmd_reset(a):
    g = Guest(a.guest)
    if not g.conf["base"]:
        raise Error(f"{a.guest} has no base disk to go back to")
    if g.busy():
        raise Error(f"{a.guest} is running (desklab down {a.guest})")
    disk = vm.DISKS / g.conf["disk"]
    if disk.exists():
        if not a.yes:
            print(f"This deletes everything changed in {a.guest} since it was set up ({disk.name}).")
            if input("Type its name to go on: ").strip() != a.guest:
                raise Error("not reset")
        disk.unlink()
    (g.home / "driver").unlink(missing_ok=True)
    g.prepare_disk()
    print(f"{a.guest}: back to {g.conf['base']}")


def cmd_switch(a):
    g = Guest(a.guest)
    if not g.conf["nixos"]:
        raise Error(f"{a.guest} has one desktop; only NixOS guests can switch")
    desktops = sorted(p.stem for p in (vm.ROOT / "nix/desktops").glob("*.nix"))
    if a.desktop not in desktops:
        raise Error(f"desktops: {', '.join(desktops)}")
    running(a.guest)
    os.environ["VM"] = a.guest
    script = str(vm.ROOT / "scripts/nixos-deploy.sh")
    os.execv(script, [script, a.desktop])


def cmd_test(a):
    import checks
    guests = a.guest or vm.names()
    for n in guests:
        Guest(n)  # a wrong name fails before anything runs
    if a.tier == "quick" and a.guest:
        raise Error("the quick tests don't use a guest")
    sys.exit(0 if checks.run(a.tier, guests, a.compare) else 1)


def cmd_viewer(a):
    """For scripts/: stop the window (its frame log is then complete) or start it with a named log."""
    g = running(a.guest)
    g.stop_viewer()
    if a.action == "start":
        g.start_viewer(f"{a.log}.csv")
        print(g.log(f"{a.log}.csv"))


def cmd_run(a):
    Guest(a.guest, throwaway=a.throwaway).supervise(viewer=not a.no_viewer, safe=a.safe)


def main():
    p = argparse.ArgumentParser(prog="desklab", description="Linux desktops in a VM, on the host's NVIDIA GPU.")
    sub = p.add_subparsers(dest="cmd", required=True, metavar="command")

    def add(name, fn, help_, guest=True):
        s = sub.add_parser(name, help=help_, description=help_)
        s.set_defaults(fn=fn)
        if guest:
            s.add_argument("guest", help="a guest's name, see: desklab list")
        return s
    add("list", cmd_list, "show the guests and what runs", guest=False)
    s = add("up", cmd_up, "start a guest and open its window")
    s.add_argument("--no-viewer", action="store_true", help="without the window (open it later with view)")
    s.add_argument("--safe", action="store_true",
                   help="without the NVIDIA driver and acceleration, in QEMU's own window: for repairs and installs")
    s = add("down", cmd_down, "shut a guest down cleanly")
    s.add_argument("--force", action="store_true", help="cut its power instead; unsaved work is lost")
    s = add("ssh", cmd_ssh, "open a shell in a guest, or run a command there")
    s.add_argument("command", nargs=argparse.REMAINDER)
    add("view", cmd_view, "open a running guest's window again")
    s = add("shot", cmd_shot, "save a screenshot of a guest's desktop")
    s.add_argument("file", nargs="?", help="default: build/shots/<guest>-<time>.png")
    s = add("switch", cmd_switch, "rebuild a NixOS guest with another desktop")
    s.add_argument("desktop")
    s = add("reset", cmd_reset, "throw away everything changed in a stock guest")
    s.add_argument("--yes", action="store_true", help="don't ask")
    s = add("test", cmd_test, "run the tests", guest=False)
    s.add_argument("tier", choices=("quick", "smoke", "safe", "full", "perf"),
                   help="quick: no VM, seconds; smoke: about 1 minute per guest; safe: the same in safe mode; full: about 5; "
                        "perf: frame rate and latency, fills the host's screen for some seconds")
    s.add_argument("guest", nargs="*", help="default: all guests")
    s.add_argument("--compare", action="store_true", help="show what changed since the last good run")
    s = sub.add_parser("_run")
    s.set_defaults(fn=cmd_run)
    s.add_argument("guest")
    s.add_argument("--throwaway", action="store_true")
    s.add_argument("--safe", action="store_true")
    s.add_argument("--no-viewer", action="store_true")
    s = sub.add_parser("_viewer")
    s.set_defaults(fn=cmd_viewer)
    s.add_argument("guest")
    s.add_argument("action", choices=("start", "stop"))
    s.add_argument("log", nargs="?", default="viewer")
    a = p.parse_args()
    try:
        a.fn(a)
    except Error as e:
        sys.exit(f"desklab: {e}")
    except KeyboardInterrupt:
        sys.exit(130)


if __name__ == "__main__":
    main()
