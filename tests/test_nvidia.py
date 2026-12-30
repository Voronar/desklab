"""Unit tests of scripts/nvidia-userspace.py and scripts/driver-tables.py; no network."""
import hashlib
import importlib.util
import io
import json
import struct
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent


def script(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


userspace, tables = script("nvidia-userspace"), script("driver-tables")
V = "595.112.07"


def library(name):
    """The least of an ELF file that has a SONAME; its strings are mapped away from their offset."""
    strings = b"\0" + name.encode() + b"\0"
    dyn = struct.pack("<6Q", 5, 0x2000, 14, 1, 0, 0)
    at = 64 + 2 * 56
    segments = struct.pack("<IIQQQQQQ", 1, 4, at + len(dyn), 0x2000, 0, len(strings), len(strings), 0)
    segments += struct.pack("<IIQQQQQQ", 2, 4, at, 0x1000, 0, len(dyn), len(dyn), 0)
    head = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    return head + segments + dyn + strings


# File: (its SONAME, or None; the list's type; a category)
FILES = {
    **{f"{n.rsplit('.so.', 1)[0]}.so.{V}": (n, "LIB", "egl") for n in (
        "libEGL_nvidia.so.0", "libGLX_nvidia.so.0", "libGLESv1_CM_nvidia.so.1", "libGLESv2_nvidia.so.2",
        "libcuda.so.1", "libnvcuvid.so.1", "libnvidia-allocator.so.1", "libnvidia-cfg.so.1", "libnvidia-encode.so.1",
        "libnvidia-fbc.so.1", "libnvidia-ml.so.1", "libnvidia-opticalflow.so.1", "libnvidia-ptxjitcompiler.so.1")},
    **{f"libnvidia-{n}.so.{V}": (f"libnvidia-{n}.so.{V}", "LIB", "vulkan") for n in ("glcore", "eglcore", "glsi", "tls")},
    f"nvidia-application-profiles-{V}-rc": (None, "PROFILE", "glx"),
    "nvidia-smi": (None, "BINARY", "nvml"), "nvidia-debugdump": (None, "BINARY", "nvml"),
    **{n: (None, "JSON", "vulkan") for n in ("10_nvidia.json", "nvidia_icd.json", "nvidia_layers.json",
                                             "15_nvidia_gbm.json", "10_nvidia_wayland.json", "09_nvidia_wayland2.json")},
    # Not for guests.
    "libnvidia-egl-wayland.so.1.1.20": ("libnvidia-egl-wayland.so.1", "LIB", "egl"),
    f"libnvidia-gtk3.so.{V}": (None, "LIB", "utils"), f"libnvoptix.so.{V}": ("libnvoptix.so.1", "LIB", "optix")}


def unpacked(top):
    top.mkdir(parents=True)
    listing = [{"name": f"libGL32.so.{V}", "type": "LIB", "category": ["glx"], "is_32bit_compat": "true"},
               {"name": "firmware/gsp_ga10x.bin", "type": "FIRMWARE", "category": ["firmware"]}]
    for name, (short, kind, category) in FILES.items():
        (top / name).write_bytes(library(short) if short else b"x")
        listing.append({"name": name, "type": kind, "category": [category]})
    (top / "sandboxutils-filelist.json").write_text(json.dumps(listing))
    (top / ".manifest").write_text("")


class Userspace(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.top = Path(d.name)
        for p in (mock.patch.object(userspace, "CACHE", self.top / "cache"), mock.patch.object(userspace, "say")):
            p.start()
            self.addCleanup(p.stop)

    def test_the_stage_has_what_guests_link_to_and_nothing_else(self):
        unpacked(self.top / "src")
        userspace.build(self.top / "src", self.top / "st", V)
        got = {str(p.relative_to(self.top / "st")) for p in (self.top / "st").rglob("*") if not p.is_dir()}
        self.assertLessEqual({n.format(v=V) for n in userspace.NEEDED}, got)
        self.assertIn("share/vulkan/implicit_layer.d/nvidia_layers.json", got)
        self.assertEqual([n for n in got if any(w in n for w in ("wayland", "gtk", "optix", "GL32", "gsp"))], [])
        self.assertTrue((self.top / "st/application-profiles-rc").is_file())
        self.assertEqual((self.top / "st/lib/libcuda.so.1").readlink(), Path(f"libcuda.so.{V}"))

    def test_an_installer_without_a_needed_file_is_refused(self):
        unpacked(self.top / "src")
        (self.top / "src/libcuda.so.595.112.07").write_bytes(b"no library")
        with self.assertRaisesRegex(userspace.Failed, r"not found: lib/libcuda.so.1$"):
            userspace.build(self.top / "src", self.top / "st", V)

    def test_an_old_installer_is_read_by_its_manifest(self):
        (self.top / ".manifest").write_text("\n" * 8 + "\n".join((
            "libcuda.so.1.2.3 0755 CUDA_LIB NATIVE / MODULE:gpgpu", "libcuda.so.1 0000 CUDA_SYMLINK NATIVE / libcuda.so.1.2.3",
            "./32/libcuda.so.1.2.3 0755 CUDA_LIB COMPAT32 / MODULE:gpgpu", "nvidia-smi 0755 UTILITY_BINARY MODULE:nvml",
            "libnvoptix.so.1.2.3 0755 OPENGL_LIB NATIVE MODULE:optix", "nvidia_icd.json 0644 VULKAN_ICD_JSON icd.d/ MODULE:opengl",
            "15_nvidia_gbm.json 0644 EGL_EXTERNAL_PLATFORM_JSON MODULE:egl")))
        self.assertEqual(userspace.choose(self.top, "1.2.3"), [
            ("15_nvidia_gbm.json", "egl"), ("libcuda.so.1.2.3", "lib"), ("nvidia-smi", "bin"),
            ("nvidia_icd.json", "share/vulkan/icd.d")])

    def test_a_stage_is_replaced_whole_or_not_at_all(self):
        unpacked(self.top / "src")
        run = self.top / "fake.run"
        run.write_text(f'[ "$1 $2" = "--extract-only --target" ] && cp -r "{self.top}/src" "$3"\n')
        folder = self.top / "out/stage"
        with mock.patch.object(userspace, "installer", return_value=run):
            userspace.stage(V, folder)
            before = sorted(folder.rglob("*"))
            (self.top / "src/nvidia-smi").unlink()
            with self.assertRaises(userspace.Failed):
                userspace.stage(V, folder)
            self.assertEqual(sorted(folder.rglob("*")), before)
            with self.assertRaises(userspace.Failed):
                userspace.stage(V, self.top / "new")
            self.assertEqual([p.name for p in folder.parent.iterdir()], ["stage"])  # nothing half made
            self.assertFalse((self.top / "new").exists())
            with self.assertRaisesRegex(userspace.Failed, "something else"):
                userspace.stage(V, self.top / "src")

    def download(self, body, published, left=b"", ranges=True):
        """Runs installer() against a server with `body`, after an earlier try left `left`."""
        name, asked = userspace._names(V)[0], []
        cache = self.top / "cache"
        cache.mkdir(exist_ok=True)
        if left:
            (cache / f"{name}.part").write_bytes(left)

        def answer(url, start=0, missing=""):
            asked.append(start)
            data = f"{hashlib.sha256(published).hexdigest()}  {name}\n".encode() if url.endswith("sum") else body
            r = io.BytesIO(data[start:] if ranges else data)
            r.status, r.headers = 206 if start and ranges else 200, {"Content-Length": str(len(r.getvalue()))}
            return r
        with mock.patch.object(userspace, "_open", answer):
            return userspace.installer(V).read_bytes(), asked[1:]

    def test_a_download_goes_on_and_starts_again_when_that_was_wrong(self):
        self.assertEqual(self.download(b"abcdef", b"abcdef", left=b"abc"), (b"abcdef", [3]))
        (self.top / "cache" / userspace._names(V)[0]).unlink()
        self.assertEqual(self.download(b"abcdef", b"abcdef", left=b"abc", ranges=False)[0], b"abcdef")
        (self.top / "cache" / userspace._names(V)[0]).unlink()
        self.assertEqual(self.download(b"abcdef", b"abcdef", left=b"xyz")[0], b"abcdef")

    def test_a_wrong_checksum_leaves_nothing(self):
        with self.assertRaisesRegex(userspace.Failed, "checksum"):
            self.download(b"abcdef", b"something else")
        self.assertEqual(list((self.top / "cache").iterdir()), [])

    def test_releases_without_tables(self):
        newer, between = userspace.without_tables(
            ["470.1.02", "620.85.02", "595.112.07", "595.112.13", "595.80", "535.129.03"], ("535.129.03", "595.112.07", "620.73.04"))
        self.assertEqual((newer, between), (["620.85.02"], ["595.80", "595.112.13"]))


LIST = """pub mod v535_129_03;
pub mod v595_112_07;
static PROFILES: &[Profile] = &[
    Profile {
        version: DriverVersion::new(535, 129, 3),
        table: || v535_129_03::TABLE,
    },
    Profile {
        version: DriverVersion::new(595, 112, 7),
        table: || v595_112_07::TABLE,
    },
];
    #[test]
    fn between() {
        let t = table_for(DriverVersion::new(600, 0, 0)).expect("falls back to 595.112.07");
        assert!(std::ptr::eq(t, v595_112_07::TABLE));
    }
    #[test]
    fn own() {
        assert!(std::ptr::eq(table_for(DriverVersion::new(595, 112, 7)), v595_112_07::TABLE));
    }
"""


class Tables(unittest.TestCase):
    def test_a_release_goes_in_its_place(self):
        for version, order in (("595.112.13", [1, 2, 0]), ("580.178.04", [1, 0, 2]), ("470.1.02", [0, 1, 2])):
            got = tables.known(tables.add_entry(LIST, version))
            want = [tables.driver.parse(version), (535, 129, 3), (595, 112, 7)]
            self.assertEqual(got, [want[i] for i in order], version)
        text = tables.add_entry(LIST, "595.112.13")
        self.assertIn("DriverVersion::new(595, 112, 13),\n        table: || v595_112_13::TABLE", text)
        self.assertIn("v595_112_07;\npub mod v595_112_13;\nstatic", tables.add_line(
            text, r"^pub mod v\d+_\d+_\d+;\n", "pub mod v595_112_13;\n"))

    def test_made_up_versions_in_tests_follow_the_nearest_table(self):
        text = tables.expect(LIST, "595.112.13", V)
        self.assertIn('"falls back to 595.112.13");\n        assert!(std::ptr::eq(t, v595_112_13::TABLE)', text)
        self.assertIn("new(595, 112, 7)), v595_112_07::TABLE", text)  # the known release's own test
        self.assertEqual(tables.expect(LIST, "620.85.02", V), LIST)

    def test_definitions_ignore_comments_and_layout(self):
        a = tables.definitions("#define DRM_X 0x14 /* old */\nstruct s {\n    int fd; /* IN\n */\n union { int a; } u;\n};\n"
                               "#define IO \\\n    DRM_IOW(DRM_X, \\\n struct s)\ntypedef enum { A, B } e;\n")
        self.assertEqual(a, {"DRM_X": "0x14", "s": "int fd; union { int a; } u;", "IO": "DRM_IOW(DRM_X, struct s)", "e": "A, B"})
        self.assertEqual(tables.differences(a, {**a, "DRM_X": "0x15"}), [("DRM_X", "0x14", "0x15")])

    def test_only_the_parts_that_differ_are_shown(self):
        self.assertEqual(tables.short("AllowCtrl::new(0x1, 108)", "AllowCtrl::new(0x1, 112)"), "108 -> 112")
        self.assertEqual(tables.short("int fd;", "int fd; int pad;"), "nothing -> int pad")
        self.assertEqual(tables.short(None, "x"), "new")

    def test_items_of_a_generated_table(self):
        got = tables.items("""pub static CTRL: &[AllowCtrl] = &[
    AllowCtrl::new(0x00000102, 108),
];
pub static GSS: GssRule = GssRule::new(0x8000, 1);
pub static TABLE: &[RmCtrlEntry] = &[
    RmCtrlEntry {
        cmd: 0x00000127,
        ptrs: &[],
    },
];
pub static OSDESC: OsDesc = OsDesc {
    class: 0x00000071,
};
""")
        self.assertEqual(got["CTRL", "0x00000102"], "AllowCtrl::new(0x00000102, 108)")
        self.assertEqual(set(got), {("CTRL", "0x00000102"), ("GSS", ""), ("TABLE", "0x00000127"), ("OSDESC", "class")})


if __name__ == "__main__":
    unittest.main()
