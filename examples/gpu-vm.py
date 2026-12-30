#!/usr/bin/env python3
"""A VM manager in one script: starts a guest on this computer's NVIDIA GPU with nothing of desklab
but its GPU part, the desklab-gpu command. docs/gpu.md explains what it relies on.

  examples/gpu-vm.py DISK.qcow2 [--vars OVMF_VARS.fd] [--keep] [--no-window]

The guest needs the guest tools, as one made with desklab has. Without --keep, what it writes to
its disk is thrown away. --vars has the guest's UEFI settings; it is copied, not changed.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
a.add_argument("disk", type=Path)
a.add_argument("--vars", type=Path, default="/usr/share/OVMF/OVMF_VARS_4M.fd")
a.add_argument("--code", type=Path, default="/usr/share/OVMF/OVMF_CODE_4M.fd")
a.add_argument("--memory-mib", type=int, default=8192)
a.add_argument("--cpus", type=int, default=4)
a.add_argument("--keep", action="store_true")
a.add_argument("--no-window", action="store_true")
a = a.parse_args()

here = Path(__file__).resolve().parent.parent
built = here / "build" / os.environ.get("DESKLAB_BUILD_TAG", "") / "target-gpu/release/desklab-gpu"
command = os.environ.get("DESKLAB_GPU") or (built if built.exists() else "desklab-gpu")


def option(path):
    """A path in one of QEMU's comma-separated options."""
    return str(path).replace(",", ",,")


with tempfile.TemporaryDirectory(prefix="gpu-vm-") as d:
    d = Path(d)
    shutil.copyfile(a.vars, d / "vars.fd")

    # 1. The GPU. It says what QEMU needs, and then how the guest is doing. The end of it isn't the VM's: that is QEMU's to tell.
    gpu = subprocess.Popen([command, "run", "--dir", d / "gpu", "--memory-mib", str(a.memory_mib)], stdout=subprocess.PIPE, text=True)
    events = (json.loads(line) for line in gpu.stdout)
    for ready in events:
        print(json.dumps(ready), flush=True)
        if ready["event"] in ("ready", "error"):
            break
    if ready["event"] != "ready":
        sys.exit(1)

    # 2. QEMU: everything here is up to the VM manager, except what comes from `q`.
    q = ready["qemu"]
    qemu = subprocess.Popen([
        q["program"], *(["-L", q["data"]] if q["data"] else []), "-nodefaults",
        "-machine", "q35," + q["machine"], "-accel", "kvm," + q["accel"], "-cpu", "host",
        "-smp", str(a.cpus), "-m", f"{a.memory_mib}M", "-vga", "none", "-display", "none",
        "-drive", f"if=pflash,format=raw,readonly=on,file={option(a.code)}", "-drive", f"if=pflash,format=raw,file={option(d / 'vars.fd')}",
        *q["args"],
        "-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci",
        "-netdev", "user,id=net", "-device", "virtio-net-pci,netdev=net",
        "-drive", f"file={option(a.disk.resolve())},format=qcow2,if=virtio,snapshot={'off' if a.keep else 'on'}",
        "-qmp", f"unix:{option(d / 'qmp.sock')},server=on,wait=off",
        "-device", "virtio-serial-pci", "-chardev", f"socket,id=agent,path={option(d / 'agent.sock')},server=on,wait=off",
        "-device", "virtserialport,chardev=agent,name=org.qemu.guest_agent.0"], stdin=subprocess.DEVNULL)

    def after_qemu():
        qemu.wait()
        time.sleep(2)  # `run` ends by itself, unless QEMU failed before it reached the GPU
        gpu.terminate()
    threading.Thread(target=after_qemu, daemon=True).start()

    # 3. The window. It gets the frames from the GPU's side, and sends keys and the pointer to QEMU.
    window = None
    try:
        if not a.no_window:
            while not (d / "qmp.sock").exists() and qemu.poll() is None:
                time.sleep(0.05)
            v = ready["viewer"]
            window = subprocess.Popen([v["program"], *v["args"], "--title", a.disk.stem,
                                       "--qmp", d / "qmp.sock", "--agent", d / "agent.sock"], stdout=subprocess.DEVNULL)
        for e in events:
            print(json.dumps(e), flush=True)
        qemu.wait()  # without its GPU, it can run on
    except KeyboardInterrupt:
        pass  # the power is cut below
    finally:
        for p in (qemu, window, gpu):
            if p and p.poll() is None:
                p.terminate()
                p.wait()
    sys.exit(qemu.returncode)
