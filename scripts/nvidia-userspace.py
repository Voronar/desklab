#!/usr/bin/env python3
"""NVIDIA's libraries for the guests, from the installer NVIDIA publishes. Nothing is installed.
  scripts/nvidia-userspace.py stage <version> <folder>   download, check, unpack; make <folder>
  scripts/nvidia-userspace.py hash <version>             version, address and hash, for Nix (JSON)
  scripts/nvidia-userspace.py releases                   published releases we have no tables for
<folder> gets bin/, lib/ and share/ as `nvgpu-userspace --stage` makes them from the host's /usr,
egl/ with the EGL platform files, and application-profiles-rc, a link to the file in lib/.
Downloads are kept in build/nvidia/ or --downloads. Progress goes to stdout, an error to stderr."""
import argparse
import base64
import contextlib
import errno
import fcntl
import hashlib
import http.client
import json
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import textwrap
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CACHE = ROOT / "build/nvidia"
SITE = "https://download.nvidia.com/XFree86/Linux-x86_64"

# As in upstream's device/src/userspace.rs, for graphics, video and utility.
CATEGORIES = {"nvml", "utils", "vulkan", "egl", "egl_headless", "egl_wayland", "egl_gbm", "egl_x11", "glx", "gbm",
              "glvnd", "video"}
KINDS = {"LIB": "lib", "PROFILE": "lib", "BINARY": "bin", "JSON": "json"}
# Older installers (535) have no list with categories, only .manifest with these types and modules.
MANIFEST_KINDS = {"UTILITY_BINARY": "bin", "APPLICATION_PROFILE": "lib", "VULKAN_ICD_JSON": "json",
                  "VULKANSC_ICD_JSON": "json", "GLVND_EGL_ICD_JSON": "json", "EGL_EXTERNAL_PLATFORM_JSON": "json",
                  **dict.fromkeys(("CUDA_LIB", "OPENGL_LIB", "UTILITY_LIB", "TLS_LIB", "NVCUVID_LIB", "ENCODEAPI_LIB",
                                   "OPENCL_WRAPPER_LIB"), "lib")}
NOT_MODULES = {"installer", "nvpd", "nvapi", "nvtopps", "powerd", "optix", "ngx", "nvsandboxutils"}
# Not for guests, and never in what Ubuntu's packages gave either. libnvidia-egl-wayland would
# hide the guest's own, which its distro keeps in step with its compositor; the others belong to
# nvidia-settings' window and to VDPAU, which looks in a folder of its own.
SKIP = re.compile(r"libnvidia-(egl-wayland\.so|gtk[23]\.|wayland-client\.)|libvdpau_|.*-key-documentation$")
JSON_DIRS = {"10_nvidia.json": "share/glvnd/egl_vendor.d", "nvidia_icd.json": "share/vulkan/icd.d",
             "nvidia_layers.json": "share/vulkan/implicit_layer.d", "nvidia_icd_vksc.json": "share/vulkansc/icd.d"}
# What guest-tools/install and nix/guest-tools.nix link to: without one of these a guest breaks.
NEEDED = ("bin/nvidia-smi", "bin/nvidia-debugdump", "egl/15_nvidia_gbm.json", "lib/libnvidia-glcore.so.{v}",
          "lib/libnvidia-eglcore.so.{v}", "lib/libnvidia-glsi.so.{v}", "lib/libnvidia-tls.so.{v}",
          "lib/nvidia-application-profiles-{v}-rc", "share/glvnd/egl_vendor.d/10_nvidia.json",
          "share/vulkan/icd.d/nvidia_icd.json", "share/vulkan/implicit_layer.d/nvidia_layers.json",
          *("lib/" + n for n in (
              "libEGL_nvidia.so.0", "libGLX_nvidia.so.0", "libGLESv1_CM_nvidia.so.1", "libGLESv2_nvidia.so.2",
              "libcuda.so.1", "libnvcuvid.so.1", "libnvidia-allocator.so.1", "libnvidia-cfg.so.1",
              "libnvidia-encode.so.1", "libnvidia-fbc.so.1", "libnvidia-ml.so.1", "libnvidia-opticalflow.so.1",
              "libnvidia-ptxjitcompiler.so.1")))


class Failed(Exception):
    pass


def say(*a):
    print(*a, flush=True)


def _open(url, start=0, missing="it is not there"):
    """The answer, or None when `start` is at the file's end or past it."""
    req = urllib.request.Request(url, headers={"Range": f"bytes={start}-"} if start else {})
    try:
        return urllib.request.urlopen(req, timeout=30)
    except urllib.error.HTTPError as e:
        if e.code == 416:
            return None
        if e.code == 404:
            raise Failed(missing) from None
        raise Failed(f"NVIDIA's server answered {e.code} for {url}; try again later") from None
    except OSError as e:  # no network, no such host, a timeout
        raise Failed(f"download.nvidia.com can't be reached ({getattr(e, 'reason', e)}); check the network and "
                     "run this again") from None


def _room(folder, need, what):
    free = shutil.disk_usage(folder).free
    if free < need:
        raise Failed(f"not enough space in {folder} for {what}: it needs {need / 1e9:.1f} GB, {free / 1e9:.1f} GB "
                     "are free")


def _names(version):
    name = f"NVIDIA-Linux-x86_64-{version}.run"
    return name, f"{SITE}/{version}/{name}"


def checksum(version, cache=None):
    """The SHA-256 NVIDIA publishes beside the installer; from `cache` if it is there."""
    name, url = _names(version)
    if cache and cache.exists():
        text = cache.read_text(errors="replace")
    else:
        with _open(url + ".sha256sum", missing=f"NVIDIA has no driver {version} at {SITE}/ (see `releases`)") as r:
            text = r.read(4096).decode(errors="replace")
    m = re.match(rf"([0-9a-f]{{64}})\s+\*?{re.escape(name)}\s*$", text)
    if not m:
        if cache:
            cache.unlink(missing_ok=True)
        raise Failed(f"NVIDIA's checksum file for {version} is not one; run this again, or look at {url}.sha256sum")
    if cache and not cache.exists():
        new = cache.with_name(cache.name + ".new")
        new.write_text(text)
        os.replace(new, cache)
    return m[1]


def _sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def _download(url, part):
    """Fetches url into part, from where an earlier try stopped."""
    for left in (2, 1, 0):  # a dropped connection goes on by itself
        have = part.stat().st_size if part.exists() else 0
        r = _open(url, have, f"NVIDIA has a checksum but no file at {url}")
        if r is None:
            return
        with r:
            if have and r.status != 206:
                have = 0  # the server sends all of it
            size = have + int(r.headers.get("Content-Length") or 0)
            _room(part.parent, size - have, "the download")
            say(f"{'going on with' if have else 'downloading'} {url} ({size / 1e6:.0f} MB)")
            with open(part, "ab" if have else "wb") as f:
                with contextlib.suppress(http.client.HTTPException, ConnectionError, TimeoutError):
                    shutil.copyfileobj(r, f, 1 << 20)
        have = part.stat().st_size
        if have >= size:
            return
    raise Failed(f"the download stopped at {have / 1e6:.0f} of {size / 1e6:.0f} MB; run this again to go on")


def installer(version):
    """The checked .run file in build/nvidia/."""
    CACHE.mkdir(parents=True, exist_ok=True)
    name, url = _names(version)
    run, part, sums = CACHE / name, CACHE / f"{name}.part", CACHE / f"{name}.sha256sum"
    want = checksum(version, sums)
    if run.exists():
        if _sha256(run) == want:
            return run
        say(f"{run} is damaged, downloading it again")
        run.unlink()
    while True:
        resumed = part.exists()
        _download(url, part)
        if _sha256(part) == want:
            os.replace(part, run)
            return run
        part.unlink()
        if not resumed:
            sums.unlink()
            raise Failed(f"the download of NVIDIA {version} doesn't match NVIDIA's checksum and was deleted; run "
                         "this again")
        say("what was left of an earlier download is no good, starting again")


def soname(path):
    """The name a shared library gives itself (DT_SONAME), as the loader reads it; None without one."""
    with open(path, "rb") as f:
        head = f.read(64)
        if len(head) < 64 or head[:6] != b"\x7fELF\x02\x01":
            return None
        phoff, (phsize, phnum) = struct.unpack_from("<Q", head, 0x20)[0], struct.unpack_from("<HH", head, 0x36)
        f.seek(phoff)
        table = f.read(phsize * phnum)
        loads, dyn = [], None
        for i in range(phnum):
            kind, _, off, va, _, size = struct.unpack_from("<IIQQQQ", table, i * phsize)
            if kind == 1:
                loads.append((va, off, size))
            elif kind == 2:
                dyn = off, size
        if not dyn:
            return None
        f.seek(dyn[0])
        tags = {}
        for tag, val in struct.iter_unpack("<QQ", f.read(dyn[1] // 16 * 16)):
            if tag == 0:
                break
            tags.setdefault(tag, val)
        if 14 not in tags or 5 not in tags:
            return None
        at = next((off + tags[5] - va for va, off, size in loads if va <= tags[5] < va + size), None)
        if at is None:
            return None
        f.seek(at + tags[14])
        return f.read(256).split(b"\0")[0].decode() or None


def choose(src, version):
    """[(file name, folder in the stage)] of what guests need from an unpacked installer."""
    found = {}
    listing = src / "sandboxutils-filelist.json"
    if listing.exists():
        for e in json.loads(listing.read_text()):
            kind = KINDS.get(e.get("type"))
            if kind and CATEGORIES & set(e.get("category", ())) and "is_32bit_compat" not in e:
                found[e["name"]] = kind
    else:
        for line in (src / ".manifest").read_text(errors="replace").splitlines()[8:]:
            name, _, kind, *rest = (line.split() + [""] * 3)[:20]
            module = next((w[7:] for w in rest if w.startswith("MODULE:")), "")
            if kind in MANIFEST_KINDS and "COMPAT32" not in rest and module not in NOT_MODULES:
                found[name] = MANIFEST_KINDS[kind]
    out = []
    for name, kind in sorted(found.items()):
        if SKIP.match(name) or "/" in name:
            continue
        if kind == "json":
            # The EGL platforms: GBM and X. Not Wayland's: the guest's own egl-wayland does that.
            platform = re.fullmatch(r"\d+_nvidia_(\w+)\.json", name)
            if platform and "wayland" in platform[1]:
                continue
            kind = "egl" if platform else JSON_DIRS.get(name)
            if not kind:
                say(f"note: {name} is new in NVIDIA {version} and left out")
                continue
        out.append((name, kind))
    return out


def build(src, stage, version):
    """Moves what guests need from an unpacked installer into the new folder `stage`."""
    for name, folder in choose(src, version):
        old, new = src / name, stage / folder / name
        if old.is_symlink() or not old.is_file():
            raise Failed(f"the installer of NVIDIA {version} lists {name} but doesn't have it")
        new.parent.mkdir(parents=True, exist_ok=True)
        os.rename(old, new)
        new.chmod(0o755 if folder == "bin" else 0o644)
        # Programs open the short name (libcuda.so.1), which the installer would make as a link.
        short = soname(new) if folder == "lib" else None
        if short and "/" not in short and not os.path.lexists(new.with_name(short)):
            new.with_name(short).symlink_to(name)
    # Without the version in its name, for the link that a guest makes once.
    (stage / "application-profiles-rc").symlink_to(f"lib/nvidia-application-profiles-{version}-rc")
    missing = [n for n in (p.format(v=version) for p in NEEDED) if not (stage / n).exists()]
    if missing:
        raise Failed(f"the installer of NVIDIA {version} is not laid out as expected; not found: {', '.join(missing)}")


def stage(version, folder):
    folder = Path(folder).absolute()
    # It is replaced as a whole, so it must be one of ours.
    if folder.exists() and any(folder.iterdir()) and not any(folder.glob("lib/libnvidia-glcore.so.*")):
        raise Failed(f"{folder} is there and holds something else; give a new folder")
    CACHE.mkdir(parents=True, exist_ok=True)
    folder.parent.mkdir(parents=True, exist_ok=True)
    with open(CACHE / ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        run = installer(version)
        for old in folder.parent.glob(f".{folder.name}.new-*"):
            shutil.rmtree(old, ignore_errors=True)  # from a run that was killed
        _room(folder.parent, 5 * run.stat().st_size, "unpacking the driver")
        # Beside the folder: moving it into place is then one step, and only a complete one gets there.
        with tempfile.TemporaryDirectory(prefix=f".{folder.name}.new-", dir=folder.parent) as d:
            say(f"unpacking {run.name}")
            p = subprocess.run(["sh", str(run), "--extract-only", "--target", f"{d}/driver"], cwd=d,
                               env={**os.environ, "TMPDIR": d}, capture_output=True, text=True, errors="replace",
                               stdin=subprocess.DEVNULL)
            if p.returncode or not Path(d, "driver/.manifest").exists():
                raise Failed(f"{run} could not be unpacked: {(p.stderr or p.stdout).strip()[-300:]}")
            new = Path(d, "stage")
            build(Path(d, "driver"), new, version)
            if folder.exists():
                os.rename(folder, f"{d}/old")
            os.rename(new, folder)
    files = [p for p in folder.rglob("*") if p.is_file() and not p.is_symlink()]
    say(f"NVIDIA {version}: {len(files)} files, {sum(p.stat().st_size for p in files) / 1e6:.0f} MB in {folder}")


def nix_hash(version):
    want = base64.b64encode(bytes.fromhex(checksum(version))).decode()
    print(json.dumps({"version": version, "url": _names(version)[1], "hash": f"sha256-{want}"}, indent=2))


def key(version):
    return tuple(map(int, version.split(".")))


def without_tables(published, tables):
    """(newer than all tables, between them), oldest first. Older than all of them can't work."""
    known = sorted(map(key, tables))
    new = sorted({v for v in published if key(v) > known[0] and key(v) not in known}, key=key)
    return [v for v in new if key(v) > known[-1]], [v for v in new if key(v) < known[-1]]


def releases():
    sys.path.insert(0, str(ROOT / "cli"))
    import driver  # only here: an installed copy of this script has no cli/
    with _open(SITE + "/", missing=f"NVIDIA's list of releases is no longer at {SITE}/") as r:
        published = re.findall(r"href='(\d+\.\d+(?:\.\d+)?)/'", r.read().decode(errors="replace"))
    if not published:
        raise Failed(f"NVIDIA's list of releases at {SITE}/ has changed and can't be read")
    newer, between = without_tables(published, driver.TABLES)
    for title, found in ((f"newer than {driver.TABLES[-1]}, our newest tables", newer),
                         ("between releases with tables", between)):
        print(f"{title}: {len(found) or 'none'}")
        groups = {}
        for v in found:
            near = max((t for t in driver.TABLES if key(t) < key(v)), key=key)
            groups.setdefault(f"treated like {near}" if driver.parse(v) else "refused, not three numbers", []).append(v)
        for how, group in groups.items():
            print(textwrap.fill(" ".join(group), 100, initial_indent=f"  {how}: ", subsequent_indent="    "))
    if newer or between:
        print("to make tables: scripts/driver-tables.py <version>")


def main(argv=None):
    global CACHE
    signal.signal(signal.SIGTERM, signal.default_int_handler)  # so that being stopped cleans up
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("stage")
    s.add_argument("version")
    s.add_argument("folder")
    s.add_argument("--downloads", type=Path, default=CACHE)
    sub.add_parser("hash").add_argument("version")
    sub.add_parser("releases")
    a = ap.parse_args(argv)
    CACHE = getattr(a, "downloads", CACHE).absolute()
    try:
        if a.cmd != "releases" and not re.fullmatch(r"\d+\.\d+(\.\d+)?", a.version):
            raise Failed(f"{a.version} is not a driver version, such as 595.112.07")
        {"stage": lambda: stage(a.version, a.folder), "hash": lambda: nix_hash(a.version), "releases": releases}[a.cmd]()
    except Failed as e:
        sys.exit(f"nvidia-userspace: {e}")
    except KeyboardInterrupt:
        sys.exit("nvidia-userspace: stopped; run it again to go on")
    except OSError as e:
        full = e.errno in (errno.ENOSPC, errno.EDQUOT)
        sys.exit(f"nvidia-userspace: {'the disk is full; free some space and run this again' if full else e}")


if __name__ == "__main__":
    main()
