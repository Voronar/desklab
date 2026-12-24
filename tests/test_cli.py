"""Unit tests of the desklab command's own logic: python3 -I -m unittest discover -s tests"""
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "cli"))
import checks  # noqa: E402
import vm  # noqa: E402


def png(width, height, pixel):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    raw = b"".join(b"\0" + b"".join(pixel(x, y) for x in range(width)) for y in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Guests(unittest.TestCase):
    def test_every_guest_file_is_complete_and_ports_differ(self):
        ports = [vm.Guest(n).conf["port"] for n in vm.names()]
        self.assertEqual(len(ports), len(set(ports)))
        self.assertNotIn(2222, ports)  # the installers' port
        for n in vm.names():
            self.assertLessEqual(set(vm.Guest(n).conf), set(vm.DEFAULTS) | {"disk", "port"}, n)

    def test_unknown_guest(self):
        with self.assertRaises(vm.Error):
            vm.Guest("nope")

    def test_a_recorded_pid_must_be_the_same_process(self):
        import os
        with tempfile.TemporaryDirectory() as d:
            g = vm.Guest(vm.names()[0])
            g.run = Path(d)
            g.state_file = g.run / "state.json"
            self.assertIsNone(g.pid("qemu"))
            g.record("qemu", os.getpid())
            self.assertEqual(g.pid("qemu"), os.getpid())
            with g._edit_state() as s:
                s["procs"]["qemu"][1] += 1  # same pid, other start time: a reused pid
            self.assertIsNone(g.pid("qemu"))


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

    def test_ppm_to_png(self):
        ppm = b"P6\n80 80\n255\n" + bytes(80 * 80 * 3)
        self.assertEqual(checks.png_colours(vm.ppm_to_png(ppm)), (80, 80, 1))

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
