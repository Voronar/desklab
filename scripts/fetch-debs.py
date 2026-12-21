#!/usr/bin/env python3
"""Download Ubuntu packages and their dependencies (minus what the base rootfs
already has) and unpack them into one tree, without apt or root.

  scripts/fetch-debs.py OUTDIR STATUS_FILE pkg [pkg ...]

OUTDIR/debs keeps the .deb files (cached between runs), OUTDIR/tree the
unpacked result, OUTDIR/index the Packages indexes. STATUS_FILE is the base
rootfs's /var/lib/dpkg/status: what is installed there is skipped. Packages in
SKIP are never pulled (NVIDIA's userspace replaces Mesa's drivers; the
compilers and the GL stack stay out).

EXTRA_REPOS="URL SUITE COMPONENT[;URL SUITE COMPONENT...]" adds repositories
(e.g. Pop!_OS's for COSMIC); their packages win over Ubuntu's of the same name.
"""
import gzip
import lzma
import os
import re
import subprocess
import sys
import urllib.request

MIRROR = "http://archive.ubuntu.com/ubuntu"
SUITES = ["resolute", "resolute-updates", "resolute-security"]
COMPONENTS = ["main", "universe"]
# Mesa's EGL vendor (libegl-mesa0, with libgallium and LLVM) stays in: a real
# desktop has it, and it is what lists EGL_EXT_device_query/enumeration in
# GLVND's client extensions (NVIDIA lists only EGL_EXT_device_base, which
# smithay does not accept on its own).
SKIP = re.compile(r"^(libgl1-mesa-dri|mesa-vulkan-drivers|"
                  r"libglx-mesa0|mesa-va-drivers|mesa-vdpau-drivers|"
                  r"systemd|systemd-.*|libpam-systemd|dbus.*|udev|adwaita-icon-theme|humanity-icon-theme|"
                  r"hicolor-icon-theme|ubuntu-mono|dconf-.*|libgtk.*|gtk-update-icon-cache|"
                  r"libgl1-amber-dri|libglapi-mesa|xkb-data-i18n)$")


def parse(text, base):
    pkgs = {}
    for block in text.split("\n\n"):
        f = {}
        key = None
        for line in block.splitlines():
            if line.startswith((" ", "\t")) and key:
                f[key] += "\n" + line
            elif ":" in line:
                key, v = line.split(":", 1)
                f[key] = v.strip()
        if "Package" in f:
            f["_base"] = base
            # later suites (updates/security) override the release
            pkgs[f["Package"]] = f
            for p in f.get("Provides", "").split(","):
                name = p.strip().split(" ")[0]
                if name:
                    pkgs.setdefault("virtual:" + name, f)
    return pkgs


def deps(f):
    out = []
    for field in ("Pre-Depends", "Depends"):
        for alt in f.get(field, "").split(","):
            alt = alt.strip()
            if not alt:
                continue
            out.append([a.strip().split(" ")[0].split(":")[0] for a in alt.split("|")])
    return out


def main():
    outdir, status, want = sys.argv[1], sys.argv[2], sys.argv[3:]
    idx = os.path.join(outdir, "index")
    debs = os.path.join(outdir, "debs")
    tree = os.path.join(outdir, "tree")
    os.makedirs(idx, exist_ok=True)
    os.makedirs(debs, exist_ok=True)
    repos = [(MIRROR, s, c) for s in SUITES for c in COMPONENTS]
    for spec in filter(None, os.environ.get("EXTRA_REPOS", "").split(";")):
        repos.append(tuple(spec.split()))
    pkgs = {}
    for base, suite, comp in repos:
        tag = re.sub(r"[^A-Za-z0-9]+", "_", base.split("//", 1)[-1])
        path = os.path.join(idx, f"{tag}_{suite}_{comp}_Packages")
        if not os.path.exists(path):
            data = None
            for ext, dec in ((".xz", lzma.decompress), (".gz", gzip.decompress)):
                url = f"{base}/dists/{suite}/{comp}/binary-amd64/Packages{ext}"
                try:
                    with urllib.request.urlopen(url) as r:
                        data = dec(r.read())
                    print("index:", url, flush=True)
                    break
                except urllib.error.HTTPError:
                    continue
            if data is None:
                sys.exit(f"no index for {base} {suite} {comp}")
            with open(path, "wb") as fh:
                fh.write(data)
        with open(path, encoding="utf-8", errors="replace") as fh:
            pkgs.update(parse(fh.read(), base))
    installed = set(re.findall(r"^Package: (\S+)", open(status).read(), re.M))

    def resolve(name):
        if name in pkgs:
            return pkgs[name]
        return pkgs.get("virtual:" + name)

    chosen, queue = {}, list(want)
    while queue:
        name = queue.pop()
        if name in chosen or name in installed or SKIP.match(name):
            continue
        f = resolve(name)
        if f is None:
            print("not found:", name, file=sys.stderr)
            continue
        real = f["Package"]
        if real in chosen or real in installed or SKIP.match(real):
            continue
        chosen[real] = f
        for alts in deps(f):
            if any(a in installed or a in chosen for a in alts):
                continue
            pick = next((a for a in alts if resolve(a) is not None and not SKIP.match(a)), None)
            if pick:
                queue.append(pick)
    print(f"{len(chosen)} packages", flush=True)
    for name, f in sorted(chosen.items()):
        fn = os.path.join(debs, os.path.basename(f["Filename"]))
        if not os.path.exists(fn):
            urllib.request.urlretrieve(f"{f['_base']}/{f['Filename']}", fn + ".part")
            os.rename(fn + ".part", fn)
        subprocess.run(["dpkg-deb", "-x", fn, tree], check=True)
    with open(os.path.join(outdir, "packages.txt"), "w") as fh:
        fh.write("\n".join(f"{n} {f['Version']}" for n, f in sorted(chosen.items())) + "\n")
    print("tree:", tree)


if __name__ == "__main__":
    main()
