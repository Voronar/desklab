"""The guest tools disk: an ISO with NVIDIA's libraries of the host driver's version, the guest
module's source and their installer (guest-tools/). Made when something in it changed, and
attached to every guest as a CD. For scripts: `tools.py iso` prints its path, `tools.py module`
the name of the module's source."""
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import driver  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "build/tools"
STAGE = ROOT / "build/exp4/nvidia-stage"
MODULE = ROOT / "upstream/virtio-nvgpu/driver"
GUEST = ROOT / "guest-tools"
NIXOS = ROOT / "nix/guest-tools.nix"  # NixOS configures itself with this instead of the installer
EGL = Path("/usr/share/egl/egl_external_platform.d")
SERIAL = "desklab-tools"  # how the guest finds the disk


class Failed(Exception):
    pass


def _files(top):
    """A source tree's files without what a module build leaves there."""
    for p in sorted(top.rglob("*")):
        if p.is_file() and not (p.suffix in (".o", ".ko", ".cmd") or ".mod" in p.name
                                or p.name in ("Module.symvers", "modules.order")):
            yield p


def _digest(*parts):
    h = hashlib.sha256()
    for p in parts:
        h.update(len(p).to_bytes(8, "big") + p)
    return h.hexdigest()[:12]


def _tree(top):
    return [x for p in _files(top) for x in (str(p.relative_to(top)).encode(), p.read_bytes())]


def egl_files():
    """GBM and X. Not Wayland's: the guest's own egl-wayland does that."""
    return [p for p in sorted(EGL.glob("*nvidia*.json")) if "wayland" not in p.name]


def _libraries(version):
    glcore = STAGE / f"lib/libnvidia-glcore.so.{version}"
    if not glcore.exists():
        p = subprocess.run([str(ROOT / "scripts/build.sh"), "userspace"], capture_output=True, text=True,
                           stdin=subprocess.DEVNULL)
        if p.returncode or not glcore.exists():
            raise Failed(f"could not collect the libraries of NVIDIA {version}, the driver that runs now. After a "
                         f"driver update, restart the computer first. {(p.stderr or p.stdout).strip()[-300:]}")


def module_id():
    """Names the module's source; a guest records it with the module it built."""
    return _digest(*_tree(MODULE))


def iso(say=lambda *_: None):
    """The path of the disk for the driver that runs now; made if it isn't there."""
    version = driver.running()
    if not version:
        raise Failed("the NVIDIA driver is not loaded")
    _libraries(version)
    module = module_id()
    listing = [f"{p.relative_to(STAGE)} {p.lstat().st_size} {p.lstat().st_mtime_ns}".encode()
               for p in sorted(STAGE.rglob("*"))]
    disk = _digest(version.encode(), module.encode(), *_tree(GUEST), NIXOS.read_bytes(), *listing, *(p.read_bytes() for p in egl_files()))
    path = OUT / f"guest-tools-{version}-{disk}.iso"
    if path.exists():
        return path
    if not shutil.which("xorriso"):
        raise Failed("xorriso is missing (scripts/check-host.sh)")
    say(f"making the guest tools disk for NVIDIA {version}")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT) as d:
        # Only small files are copied; the libraries go in from where they are.
        top = Path(d, "top")
        for src, name in ((GUEST, "."), (MODULE, "src"), (MODULE, "nixos/driver")):
            for p in _files(src):
                to = top / name / p.relative_to(src)
                to.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(p, to)
        shutil.copyfile(NIXOS, top / "nixos/guest-tools.nix")
        (top / "nixos/driver/DESKLAB_ID").write_text(module + "\n")
        (top / "egl").mkdir()
        for p in egl_files():
            shutil.copyfile(p, top / "egl" / p.name)
        for name, text in (("VERSION", version), ("MODULE", module), ("ID", disk)):
            (top / name).write_text(text + "\n")
        links = Path(d, "links")
        links.mkdir()
        os.symlink(f"lib/nvidia-application-profiles-{version}-rc", links / "application-profiles-rc")
        p = subprocess.run(["xorriso", "-as", "mkisofs", "-quiet", "-V", "DESKLAB", "-J", "-joliet-long", "-r",
                            "-o", f"{d}/new.iso", "-graft-points", f"/={top}", f"/nvidia={STAGE}",
                            f"/nvidia/application-profiles-rc={links}/application-profiles-rc"],
                           capture_output=True, text=True, stdin=subprocess.DEVNULL)
        if p.returncode:
            raise Failed(f"xorriso could not make the guest tools disk: {p.stderr.strip()[-300:]}")
        for old in OUT.glob("guest-tools-*.iso"):
            old.unlink()  # one guest at a time, and none runs while a disk is made
        os.replace(f"{d}/new.iso", path)
    return path


def latest():
    """The last disk made, for when the driver doesn't work; None if there is none."""
    return max(OUT.glob("guest-tools-*.iso"), key=lambda p: p.stat().st_mtime, default=None)


if __name__ == "__main__":
    try:
        print({"iso": iso, "module": module_id}[sys.argv[1]]())
    except (IndexError, KeyError):
        sys.exit("usage: tools.py iso|module")
    except Failed as e:
        sys.exit(f"guest tools disk: {e}")
