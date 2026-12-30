#!/usr/bin/env python3
"""Tables for a new NVIDIA release: steps 1 to 3 of "Adding a release" in docs/driver-versions.md.
  scripts/driver-tables.py <version> > patches/virtio-nvgpu/<next number>-abi-tables-<version>.patch
  scripts/driver-tables.py --apply <version>     also change upstream/virtio-nvgpu
Generates and registers the tables in a copy, checks by NVIDIA's source what isn't generated, runs the
tests, and says what changed since the nearest release we know. The report goes to stderr, the patch
to stdout. The copy, with the generators' messages, stays in build/nvidia/tables-<version>/.
Needs python3, cc, git, cargo and rustfmt, and the network for NVIDIA's source (150 MB, kept)."""
import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "cli"))
import driver  # noqa: E402

UPSTREAM = ROOT / "upstream/virtio-nvgpu"
CACHE = ROOT / "build/nvidia"
SOURCE = "https://github.com/NVIDIA/open-gpu-kernel-modules.git"
GENERATORS = ("rmctrl", "rmallow", "uvm", "osdesc", "vidmem")
HEADER = "driver/nvgpu_rmctrl.h"
BACKEND = "device/src/nvidia/mod.rs"
DRM = ("kernel-open/nvidia-drm/nv_drm_common_ioctl.h", "kernel-open/nvidia-drm/nvidia-drm-ioctl.h")  # new name, old
KAPI = "src/nvidia-modeset/kapi/interface/nvkms-kapi-private.h"
# NVIDIA's numbers and structs that our code has written into it (driver/virtio_gpu_nv.c,
# device/src/fence.rs, device/src/nvidia/): DRM commands, each with its struct, and NVKMS blocks.
COMMANDS = {
    "fences": ("SEMSURF_FENCE_CTX_CREATE", "SEMSURF_FENCE_CREATE", "SEMSURF_FENCE_WAIT", "SEMSURF_FENCE_ATTACH",
               "FENCE_SUPPORTED", "PRIME_FENCE_CONTEXT_CREATE", "GEM_PRIME_FENCE_ATTACH"),
    "buffers": ("GEM_IMPORT_NVKMS_MEMORY", "GEM_EXPORT_NVKMS_MEMORY", "GEM_EXPORT_DMABUF_MEMORY", "GEM_MAP_OFFSET",
                "GEM_ALLOC_NVKMS_MEMORY", "GEM_IDENTIFY_OBJECT", "DMABUF_SUPPORTED"),
    "display": ("GET_DEV_INFO", "GET_DRM_FILE_UNIQUE_ID")}
BLOCKS = {"fences": ("NvKmsKapiPrivImportSemaphoreSurfaceParams",),
          "buffers": ("NvKmsKapiPrivImportMemoryParams", "NvKmsKapiPrivExportMemoryParams"), "display": ()}


class Failed(Exception):
    pass


def say(*a):
    print(*a, file=sys.stderr, flush=True)


def run(*cmd, **kw):
    try:
        return subprocess.run([str(c) for c in cmd], capture_output=True, text=True, errors="replace",
                              stdin=subprocess.DEVNULL, **kw)
    except FileNotFoundError:
        raise Failed(f"{cmd[0]} is missing") from None


def ident(v):
    return "v" + v.replace(".", "_")


def new(v):  # as both languages' tables write it: without leading zeros
    return ", ".join(str(n) for n in driver.parse(v))


def source(version):
    """NVIDIA's open kernel modules at this release."""
    for d in (ROOT / f"upstream/ogkm-{version}", CACHE / f"ogkm-{version}"):
        if d.exists():
            return d
    say(f"fetching NVIDIA's source of {version}")
    part = d.with_name(d.name + ".new")
    shutil.rmtree(part, ignore_errors=True)
    CACHE.mkdir(parents=True, exist_ok=True)
    p = run("git", "-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "--branch", version, SOURCE, part,
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"})
    if p.returncode:
        if "not found in upstream" in p.stderr:
            raise Failed(f"NVIDIA has not published the source of {version} (no such tag in {SOURCE})")
        raise Failed(f"NVIDIA's source of {version} could not be fetched: {p.stderr.strip()[-200:]}")
    part.rename(d)
    return d


# ---- step 1: generate and register

def generate(tree, src, version, logs):
    """Runs the generators in `tree`; the problems, one text each."""
    bad = []
    for name in GENERATORS:
        for lang, to in (("", f"gen/src/{name}/{ident(version)}.rs"), ("c", f"driver/{name}/{ident(version)}.h")):
            if lang and name != "rmctrl":
                continue
            p = run(sys.executable, "-I", f"{name}_extract.py", *(["--lang", lang] if lang else []), "--ogkm", src,
                    "--version", version, cwd=tree / "gen")
            (logs / f"{name}{'-c' * bool(lang)}.log").write_text(p.stderr)
            if p.returncode:
                bad.append(f"gen/{name}_extract.py stopped: {(p.stderr.strip().splitlines() or ['no message'])[-1]}")
            else:
                (tree / to).write_text(p.stdout)
    return bad


ENTRY = re.compile(r"^    Profile \{\n(?:     .*\n)*    \},\n|^    \(DriverVersion::new\(.*\n|"
                   r"^\tNVGPU_RMCTRL_TABLE\(.*\n|^            \(V::new\(.*\n", re.M)
VERSION = re.compile(r"(?:::new|_TABLE)\((\d+), (\d+), (\d+)")


def known(text):
    """The releases a list of tables has, in its order."""
    return [tuple(map(int, VERSION.search(m[0]).groups())) for m in ENTRY.finditer(text)]


def nearest(version, versions):
    """The nearest older one, whose tables an unknown release gets; the oldest if none is older."""
    older = [x for x in versions if x < driver.parse(version)]
    return max(older) if older else min(versions)


def add_entry(text, version, change=lambda s: s):
    """A list with an entry for `version`, copied from its neighbour's, in ascending order."""
    entries = list(ENTRY.finditer(text))
    versions = known(text)
    near = nearest(version, versions)
    m = entries[versions.index(near)]
    old = "%d.%d.%02d" % near
    entry = change(m[0].replace(ident(old), ident(version)).replace(new(old), new(version)))
    at = m.end() if near < driver.parse(version) else m.start()
    return text[:at] + entry + text[at:]


def add_line(text, pattern, line):
    """`line` among the lines like it, sorted by name as rustfmt wants them."""
    lines = list(re.finditer(pattern, text, re.M))
    at = next((m.start() for m in lines if m[0] > line), lines[-1].end())
    return text[:at] + line + text[at:]


def expect(text, version, old):
    """Tests ask for made-up versions, such as 600.0.0. Where the new release is now the nearest
    older one, they must expect its table."""
    head, *tests = re.split(r"(?=^    #\[test\]\n)", text, flags=re.M)
    for i, t in enumerate(tests):
        asked = [tuple(map(int, m)) for m in re.findall(r"DriverVersion::new\((\d+), (0), (0)\)", t)]
        if any(driver.parse(old) < driver.parse(version) < a for a in asked) and f"{ident(old)}::" in t:
            tests[i] = t.replace(ident(old), ident(version)).replace(old, version)
    return head + "".join(tests)


def register(tree, version, nvkms):
    """Puts the generated files in every list; returns the nearest release that had tables."""
    v = ident(version)
    for name in GENERATORS:
        f = tree / f"gen/src/{name}/mod.rs"
        text = f.read_text()
        old = "%d.%d.%02d" % nearest(version, known(text))
        text = add_line(add_entry(text, version), r"^pub mod v\d+_\d+_\d+;\n", f"pub mod {v};\n")
        f.write_text(expect(text, version, old))
    f = tree / HEADER
    f.write_text(add_line(add_entry(f.read_text(), version), r'^#include "rmctrl/v.*\n', f'#include "rmctrl/{v}.h"\n'))
    f = tree / BACKEND  # the test of the NVKMS number, by NVIDIA's enum
    f.write_text(add_entry(f.read_text(), version, lambda s: re.sub(r"\d+\),\n$", f"{nvkms}),\n", s)))
    return old


# ---- step 2: what isn't generated

def compiled(work, name, cmd, text):
    """What a small C or Rust program prints."""
    src = work / name
    src.write_text(text)
    p = run(*cmd, "-o", src.with_suffix(""), src)
    if p.returncode:
        raise Failed(f"{src} doesn't compile: {p.stderr.strip()[:400]}")
    return run(src.with_suffix("")).stdout.split()


def nvkms_facts(src, work):
    """NVIDIA's number of "register surface", and the byte of planes[0].u in its block."""
    inc = ("src/nvidia-modeset/interface", "src/nvidia-modeset/include", "src/nvidia-modeset/kapi/interface",
           "src/common/inc", "src/common/sdk/nvidia/inc", "src/common/shared/inc", "src/common/unix/common/inc")
    out = compiled(work, "nvkms.c", ["cc", "-w", *(f"-I{src / i}" for i in inc)], """#include <stddef.h>
#include <stdio.h>
#include "nvkms-api.h"
int main(void) { printf("%d %zu\\n", (int)NVKMS_IOCTL_REGISTER_SURFACE,
    offsetof(struct NvKmsRegisterSurfaceParams, request.planes[0].u)); }
""")
    return tuple(map(int, out))


def braces(text, start):
    """The end of the block that opens at or after `start`."""
    depth = 0
    for m in re.finditer(r"[{}]", text[start:]):
        depth += 1 if m[0] == "{" else -1
        if depth == 0:
            return start + m.end()
    raise Failed("unbalanced braces in a source file")


def our_nvkms(tree, version, work):
    """The number our code uses for this release: (backend, module). Both functions are run."""

    def function(path, start):
        text = (tree / path).read_text()
        at = text.index(start)
        return text[at:braces(text, at)]

    backend = compiled(work, "backend.rs", ["rustc", "--edition", "2021", "-Awarnings"], f"""mod abi {{
    #[path = "{tree / 'gen/src/version.rs'}"]
    pub mod version;
}}
{function(BACKEND, "fn nvkms_register_surface_cmd")}
fn main() {{ println!("{{}}", nvkms_register_surface_cmd(Some(abi::version::DriverVersion::new({new(version)})))); }}
""")
    module = compiled(work, "module.c", ["cc", "-w"], f"""#include <stdio.h>
typedef unsigned u32;
static u32 {function(HEADER, "nvgpu_nvkms_register_surface_cmd(const")}
int main(void) {{ printf("%u\\n", nvgpu_nvkms_register_surface_cmd("{version}")); }}
""")
    return int(backend[0]), int(module[0])


def our_offsets(tree):
    return {f"{name} in {f}": int(re.search(rf"{name}\b[^\d\n]*(\d+)", (tree / f).read_text())[1])
            for name, f in (("NVKMS_SURFACE_FD_OFFSET", BACKEND),
                            ("NVGPU_NVKMS_SURFACE_FD_OFFSET", "driver/virtio_gpu_nv.c"))}


def definitions(text):
    """{name: body} of a C header's macros, structs and enums, without comments and layout."""
    text = re.sub(r"/\*.*?\*/|//[^\n]*", " ", text, flags=re.S).replace("\\\n", " ")
    out = {m[1]: " ".join(m[2].split()) for m in re.finditer(r"^[ \t]*#[ \t]*define[ \t]+(\w+)(.*)$", text, re.M)}
    for m in re.finditer(r"\b(?:struct|enum)\s*(\w*)\s*\{", text):
        end = braces(text, m.start())
        name = m[1] or (re.match(r"\s*(\w+)\s*;", text[end:]) or ["", ""])[1]
        if name:
            out[name] = " ".join(text[m.end():end - 1].split())
    return out


def drm_header(src):
    return next((src / f for f in DRM if (src / f).exists()), None)


def commands(src):
    """{name: number} of nvidia-drm's commands."""
    return {n: v for n, v in definitions(drm_header(src).read_text()).items()
            if n.startswith("DRM_NVIDIA_") and re.fullmatch("0x[0-9a-f]+", v)}


def interfaces(src):
    """{subject: {name: definition}} of what our code has NVIDIA's numbers and structs of."""
    header = drm_header(src)
    if not header or not (src / KAPI).exists():
        raise Failed(f"{src}: NVIDIA moved {DRM[0]} or {KAPI}; compare them by hand")
    drm, kapi = definitions(header.read_text()), definitions((src / KAPI).read_text())
    out = {}
    for subject, used in COMMANDS.items():
        out[subject] = {b: kapi.get(b) for b in BLOCKS[subject]}
        for c in used:
            for name in (f"DRM_NVIDIA_{c}", f"DRM_IOCTL_NVIDIA_{c}"):
                out[subject][name] = drm.get(name)
            # The struct is the one the command names; two of them have none.
            for s in re.findall(r"struct (\w+)", out[subject][name] or ""):
                out[subject][s] = drm.get(s)
    out["buffers"]["drm_nvidia_gem_object_type"] = drm.get("drm_nvidia_gem_object_type")
    return out


def differences(a, b):
    """[(name, in a, in b)]"""
    return [(n, a.get(n), b.get(n)) for n in {**a, **b} if a.get(n) != b.get(n)]


# ---- step 3 and the report

def items(text):
    """{(list, command or field): text} of a generated table."""
    out, name, cur, depth = {}, "", "", 0
    for line in text.splitlines():
        if m := re.match(r"pub static (\w+)", line):
            name = m[1]
            if line.endswith(";"):
                out[name, ""] = line.split(" = ")[-1]
        elif name and (cur or re.match(r"    \S", line)):
            code = line.split("//")[0]
            cur += " " + code.strip()
            depth += sum(code.count(c) for c in "([{") - sum(code.count(c) for c in ")]}")
            if depth == 0:
                k = re.match(r" (\w+):(?!:)", cur) or re.search(r"(0x[0-9a-f]+)", cur)
                out[name, k[1] if k else cur] = cur.strip(" ,")
                cur = ""
    return out


def short(a, b):
    """What changed between two definitions or table entries: only their parts that differ."""
    if a is None or b is None:
        return "new" if a is None else "gone"
    was, now = ([" ".join(x.split()) for x in re.split(r"[;,(){}]", t) if x.strip()] for t in (a, b))
    lost, got = ([x for x in one if x not in other] for one, other in ((was, now), (now, was)))
    text = f"{', '.join(lost) or 'nothing'} -> {', '.join(got) or 'nothing'}"
    return text if len(text) < 200 else "changed"


def names(*sources):
    """What NVIDIA calls its control commands and classes, by number."""
    out = {"ctrl": {}, "class": {}}
    for src in sources:
        for kind, found in out.items():
            for f in sorted((src / "src/common/sdk/nvidia/inc" / kind).rglob("*.h")):
                for m in re.finditer(r"^#define\s+(NV\w+|\w+_[A-Z])\s+\(?(0x[0-9a-fA-F]+)", f.read_text(errors="replace"), re.M):
                    if kind == "class" or "_CMD_" in m[1]:
                        found.setdefault(int(m[2], 16), m[1])
    return out


def compare_tables(tree, version, old, called):
    """Lines on what the new tables have that the nearest release's don't."""
    lines = []
    for t in GENERATORS:
        a, b = (items((tree / f"gen/src/{t}/{ident(v)}.rs").read_text()) for v in (old, version))
        diff = differences(a, b)
        lines.append(f"{t}: {len(b)} entries, {'the same as in ' + old if not diff else f'{len(diff)} differ'}")
        uvm = dict(re.findall(r"(0x\w+).*// (\w+)", "".join(
            (tree / f"gen/src/{t}/{ident(v)}.rs").read_text() for v in (old, version)))) if t == "uvm" else {}
        for (lst, k), was, now in diff[:15]:
            name = uvm.get(k) or k.startswith("0x") and called["class" if lst == "CLASS" else "ctrl"].get(int(k, 16)) or ""
            lines.append(f"    {f'{lst} {k} {name}'.strip()}: {short(was, now)}")
        if len(diff) > 15:
            lines.append(f"    and {len(diff) - 15} more")
    return lines


def cargo(tree, *args):
    """(passed, one line about it)"""
    env = {**os.environ, "CARGO_HOME": os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cache/cargo-desklab")}
    p = run("cargo", "test", "--locked", "--target-dir", ROOT / "build/target-tables", *args, cwd=tree, env=env)
    name = "cargo test " + " ".join(args)
    passed = sum(int(n) for n in re.findall(r"test result: .*? (\d+) passed", p.stdout))
    failed = sorted(set(re.findall(r"^test (\S+) .*FAILED$", p.stdout, re.M)))
    if p.returncode == 0 and passed:
        return True, f"{name}: {passed} passed"
    errors = re.findall(r"^error.*(?:\n +--> .*)?", p.stderr, re.M)
    why = f"failed: {', '.join(failed)}" if failed else " ".join("; ".join(errors[:3]).split()) or "no test ran"
    return False, f"{name}: {why}"


def patch(work, changed):
    out = run("git", "-c", "core.quotepath=off", "diff", "--no-index", "--no-prefix", "a", "b", cwd=work).stdout
    if not all(f in out for f in changed):
        raise Failed("git could not make the patch")
    return out


def tables(version, apply):
    if not driver.parse(version):
        raise Failed(f"{version} is not a release desklab can use: it needs three numbers, such as {driver.TABLES[-1]}")
    if driver.parse(version) in known((UPSTREAM / HEADER).read_text()):
        raise Failed(f"{version} has tables already (upstream/virtio-nvgpu/{HEADER})")
    ref = driver.TESTED[-1]
    src, ref_src = source(version), source(ref)
    work = CACHE / f"tables-{version}"
    shutil.rmtree(work, ignore_errors=True)
    (work / "logs").mkdir(parents=True)
    tree = work / "b"
    shutil.copytree(UPSTREAM, tree, ignore=shutil.ignore_patterns(".git", "target", "__pycache__"))
    problems, report = [], []

    number, offset = nvkms_facts(src, work)
    ours = our_nvkms(tree, version, work)
    report.append(f"NVKMS \"register surface\": {number} by NVIDIA's enum; backend {ours[0]}, module {ours[1]}")
    if ours != (number, number):
        problems.append(f"the number of NVKMS \"register surface\" is wrong for {version}: fix nvkms_register_surface_cmd "
                        f"in {BACKEND} and nvgpu_nvkms_register_surface_cmd in {HEADER}, then run this again")
    offsets = our_offsets(tree)
    report.append(f"NVKMS planes[0].u: byte {offset} by NVIDIA's struct; ours {', '.join(map(str, offsets.values()))}")
    problems += [f"{where} is {n}, NVIDIA's is {offset}" for where, n in offsets.items() if n != offset]

    old_if, new_if = interfaces(ref_src), interfaces(src)
    if lost := [n for found in old_if.values() for n, d in found.items() if d is None]:
        raise Failed(f"not found in NVIDIA's source of {ref}, where our code works: {', '.join(lost)}")
    for subject in COMMANDS:
        diff = differences(old_if[subject], new_if[subject])
        report.append(f"{subject}: {len(new_if[subject])} definitions, "
                      f"{'the same as in ' + ref if not diff else f'{len(diff)} differ from {ref}'}")
        report += [f"    {n}: {short(a, b)}" for n, a, b in diff]
        problems += [f"NVIDIA changed {n}, which our {subject} code uses" for n, _, _ in diff]
    there = commands(ref_src)
    added = [f"{n} {v}" for n, v in commands(src).items() if n not in there]
    if added:
        report.append(f"nvidia-drm commands that {ref} doesn't have (our module answers what it doesn't know with an "
                      f"error): {', '.join(added)}")

    say(f"generating the tables of {version}")
    bad = generate(tree, src, version, work / "logs")
    problems += bad
    changed = []
    if not bad:
        old = register(tree, version, number)
        report += [f"tables, compared with {old}:"]
        report += ["  " + line for line in compare_tables(tree, version, old, names(src, ref_src))]
        for f in sorted(p.relative_to(tree) for p in tree.rglob("*") if p.is_file() and "__pycache__" not in p.parts):
            was = UPSTREAM / f
            if not was.exists() or was.read_bytes() != (tree / f).read_bytes():
                changed.append(str(f))
                if was.exists():
                    (work / "a" / f).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(was, work / "a" / f)
        say("running the tests")
        for args in (("-p", "abi"), ("-p", "device", "nvkms_cmd")):
            ok, line = cargo(tree, *args)
            (report if ok else problems).append(line)

    say(f"\nNVIDIA {version}")
    for line in report:
        say("  " + line)
    if changed:
        # git diff wants two folders with nothing but the changed files.
        for f in changed:
            (work / "p/b" / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(tree / f, work / "p/b" / f)
        (work / "a").rename(work / "p/a")
        print(patch(work / "p", changed), end="")
    if problems:
        say("\nTo do before this release can be added:")
        for p in problems:
            say(f"  - {p}")
        if apply:
            say("Nothing was changed in upstream/.")
        return 1
    if apply:
        for f in changed:
            before, now = work / "p/a" / f, UPSTREAM / f
            if now.exists() != before.exists() or before.exists() and before.read_bytes() != now.read_bytes():
                raise Failed(f"upstream/virtio-nvgpu/{f} was changed meanwhile; nothing was written, run this again")
        for f in changed:
            shutil.copyfile(tree / f, UPSTREAM / f)
        say(f"\nupstream/virtio-nvgpu: {len(changed)} files written")
    say("\nLeft to do, as docs/driver-versions.md says from step 4 on:\n"
        "  - save the patch as the last one in patches/virtio-nvgpu/; scripts/sources.sh check must pass\n"
        f"  - add {version} to service/drivers.txt, in ascending order\n"
        f"  - tests/test_cli.py and the tests in service/src/driver.rs, where a made-up version is now nearest to {version}")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("version")
    ap.add_argument("--apply", action="store_true", help="also write the changes to upstream/virtio-nvgpu")
    a = ap.parse_args(argv)
    try:
        sys.exit(tables(a.version, a.apply))
    except Failed as e:
        sys.exit(f"driver-tables: {e}")
    except OSError as e:
        sys.exit(f"driver-tables: {e}")


if __name__ == "__main__":
    main()
