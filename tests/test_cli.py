"""Unit tests of the desklab command's own logic: python3 -I -m unittest discover -s tests"""
import re
import struct
import subprocess
import sys

import unittest
import zlib
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "cli"))
import checks  # noqa: E402
import driver  # noqa: E402
import guest  # noqa: E402


def png(width, height, pixel):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    raw = b"".join(b"\0" + b"".join(pixel(x, y) for x in range(width)) for y in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Guests(unittest.TestCase):
    def test_every_guest_file_is_complete_and_ports_differ(self):
        confs = [guest.Guest(n).conf for n in guest.names()]
        ports = [c["port"] for c in confs]
        self.assertEqual(len(ports), len(set(ports)))
        self.assertNotIn(2222, ports)  # the installers' port
        for c in confs:
            self.assertLessEqual(set(c), {"disk", "base", "port", "nixos", "cpus", "mem_gib", "vram_mib", "caps", "iso"})
            self.assertIn("disk", c)

    def test_unknown_guest(self):
        with self.assertRaises(guest.Error):
            guest.Guest("nope")

    def test_what_a_window_needs_is_what_the_service_takes(self):
        rust = (guest.ROOT / "service/api/src/lib.rs").read_text()
        theirs = re.findall(r'"(\w+)"', re.search(r"SESSION_ENV: \[&str; \d+\] = \[(.*?)\]", rust, re.S)[1])
        self.assertLessEqual(set(guest.SESSION_ENV), set(theirs))


class Driver(unittest.TestCase):
    def test_judge(self):
        for version, is_open, level, words in (
                ("595.112.07", True, "ok", "595.112.07"),
                ("595.112.07", False, "stop", "closed"),
                ("620.73.04", True, "note", "not tested"),
                ("595.120.01", True, "note", "like 595.112.13"),
                ("630.10.01", True, "note", "like 620.73.04"),
                ("470.0.0", True, "stop", "too old"),
                ("570.169", True, "stop", "three numbers"),
                (None, False, "stop", "not loaded")):
            got = driver.judge(version, is_open)
            self.assertEqual(got[0], level, version)
            self.assertIn(words, got[1])

    def test_known_drivers_are_those_with_tables(self):
        source = guest.ROOT / "upstream/virtio-nvgpu/driver/nvgpu_rmctrl.h"
        if not source.exists():
            self.skipTest("no upstream sources here")
        rows = re.findall(r"^\tNVGPU_RMCTRL_TABLE\((\d+), (\d+), (\d+),", source.read_text(), re.M)
        self.assertEqual([tuple(map(int, r)) for r in rows], [driver.parse(v) for v in driver.TABLES])
        self.assertLessEqual(set(driver.TESTED), set(driver.TABLES))


INSTALLER = guest.ROOT / "guest-tools"


class Tools(unittest.TestCase):
    def test_scripts_parse(self):
        for name in ("install", "boot"):
            p = subprocess.run(["bash", "-n", INSTALLER / name], capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, p.stderr)

    def test_both_sides_use_the_same_serial(self):
        text = (INSTALLER / "install").read_text()
        self.assertEqual(set(re.findall(r"QEMU_DVD-ROM_([\w-]+)", text)), {re.search(r'SERIAL: &str = "([^"]+)"', (guest.ROOT / "service/src/tools.rs").read_text())[1]})

    def test_the_distros_driver_packages_are_recognised(self):
        pattern = re.search(r"grep -E '(\^\(lib\)\?nvidia[^']+)'", (INSTALLER / "install").read_text())[1]
        for name in ("libnvidia-gl-595:amd64", "nvidia-dkms-620-open:amd64", "nvidia-kernel-source-620-open:amd64",
                     "nvidia-driver-580-server-open:amd64", "nvidia-firmware-595-595.104.02:amd64",
                     "xserver-xorg-video-nvidia-595:amd64"):
            self.assertRegex(name, pattern)
        for name in ("libnvidia-egl-wayland1:amd64", "nvidia-settings:amd64", "libnvidia-egl-gbm1:amd64"):
            self.assertNotRegex(name, pattern)


class Checks(unittest.TestCase):
    def test_tab_runs(self):
        def log(*seq):
            return "\n".join(f"centre seq {i} rgb {c} t {t}" for i, (c, t) in enumerate(seq))
        red, blue = "ff0000", "0000ff"
        self.assertEqual(checks.tab_runs(log((red, 0), (blue, 400), (red, 800)), 400), (2, 1, 2, 0))
        # blue shows for 16 ms, then the old red comes back
        self.assertEqual(checks.tab_runs(log((red, 0), (blue, 400), (red, 416), (blue, 432)), 400)[3], 2)
        self.assertEqual(checks.tab_runs("", 400), (0, 0, 0, 0))
        # A tiled browser covers one of the three points; both colours at once count as neither.
        self.assertEqual(checks.tab_runs(log(("000000 141218 ff0000", 0), ("000000 141218 0000ff", 400)), 400), (1, 1, 1, 0))
        self.assertEqual(checks.tab_runs(log(("ff0000 0000ff 0000ff", 0)), 400), (0, 0, 0, 0))

    def test_frame_stats_counts_late_frames(self):
        ms, t, rows = 1_000_000, 0, []
        for i in range(330):
            t += 20 * ms if i in (100, 200, 250) else 10 * ms
            rows.append((t, t, 10 * ms))
        s = checks.frame_stats(rows)
        self.assertEqual(s["hz"], 100)
        self.assertAlmostEqual(s["late_per_1000"], 3 * 1000 / 299, delta=0.1)
        with self.assertRaises(checks.Failed):
            checks.frame_stats(rows[:50])

    def test_performance_gate(self):
        good = {"panel_hz": 120, "panel_fps": 119.9, "host_fps": 120.0, "guest_steady_p50_ms": 12, "host_steady_p50_ms": 8,
                "guest_sporadic_p50_ms": 14, "host_sporadic_p50_ms": 7}
        self.assertEqual(checks.gate(good), [])
        self.assertEqual(len(checks.gate(good | {"panel_fps": 115.0})), 1)
        self.assertEqual(checks.gate(good | {"panel_fps": 115.0, "host_fps": 115.0}), [])  # the host is no better
        self.assertEqual(len(checks.gate(good | {"guest_sporadic_p50_ms": 15.4})), 1)

    def test_png_colours(self):
        self.assertEqual(checks.png_colours(png(80, 80, lambda x, y: b"\0\0\0")), (80, 80, 1))
        self.assertEqual(checks.png_colours(png(80, 80, lambda x, y: bytes((x, y, 0))))[2], 100)

    def test_log_problems_are_named_by_message(self):
        found = checks.log_problems([("guest", "ok\n[1] x: the host never released buffer 3\n[2] BUG: bad", checks.BAD_GUEST),
                                     ("backend", "[t INFO  a] error count 0", checks.BAD_BACKEND)])
        self.assertEqual(set(found), {"guest: never released buffer", "guest: BUG:"})

    def judge(self, known, error):
        def fn():
            if error:
                raise error
            return "fine"
        with mock.patch.object(checks, "known_for", return_value=known):
            return checks.judge("c", None, fn)["status"]

    def test_known_failures(self):
        known = {"check": "c", "tests": ["a", "b"]}
        self.assertEqual(self.judge(None, None), "pass")
        self.assertEqual(self.judge(None, checks.Failed("x")), "fail")
        self.assertEqual(self.judge(known, checks.Failed("x", ["a"])), "known")
        self.assertEqual(self.judge(known, checks.Failed("x", ["a", "new"])), "fail")
        self.assertEqual(self.judge(known, checks.Failed("did not build")), "fail")
        self.assertEqual(self.judge({"check": "c"}, checks.Failed("x")), "known")
        self.assertEqual(self.judge(known, None), "fixed")
        self.assertEqual(self.judge(known | {"sometimes": True}, None), "pass")


if __name__ == "__main__":
    unittest.main()
