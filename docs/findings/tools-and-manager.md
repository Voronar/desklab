# The desklab command, tests and the manager

## desklab 0.1, milestones 1-3: build, command, tests (2026-12-23)
- **Build:** `scripts/build.sh` from an empty copy of the repository, downloads included: sources 6 s, QEMU 42 s, everything else about 20 s. `patches/` plus the pinned revisions reproduce `upstream/` exactly; the one thing no patch had recorded was a line in QEMU's `configure` (now `qemu/0002`).
- **Start to SSH:** NixOS 6-7 s, Pop 12 s. Shutdown 1-3 s.
- **NixOS passes the pixel-exact check** too: 140/140 frames. So does Pop again.
- **A guest reboot works**, on NixOS (back in 7 s) and Pop (14 s), with correct frames afterwards. The experiment plan expected a hang here (its tasks 6 and 9). A device reset *without* a reboot has not been tried.
- **Fence A/B control (old task 4): confirmed.** Pop with `fences=0`: Chrome's old tab came back 2 times in 24 switches; with fences, 0 in 29. The heavy `wlsync` check passes either way, so the tab test is the one that catches missing fences.
- **Pressure on Pop, picture still correct:** one "no free hold slot" during the browser test, and `event_vq full` for a moment when the session starts after a reboot. Both are milestone 5.
- **Performance, NixOS with niri and Noctalia, one run, unlocked clocks:** 119.7 fps on the panel against 118.5 for the same client on the host, 2.1 late frames per 1000. Sporadic commit to presented p50/p95 1.8/39.2 ms (host 13.8/27.1). The p95 was 9.9 ms in the run for patch 0008; not explained.

## GPUI Kit 1.1 trial for the manager (2026-12-24)

One screen, the guest list with Start and Shut down, on the hidden GNOME screen (virtual 120 Hz monitor); source in `build/research/manager-trial` (not in git).
- Idle: 62 MiB of video memory, 192 MiB of memory, under 1% of one core while it asks for the list every 2 s. The same video memory while a guest runs.
- A guest's test client, one run of 9 s each: 116.9 and 119.6 fps with the manager open, 118.6 without; 6.0, 1.9 and 8.3 late frames per 1000. No difference beyond the spread. Not measured on the real screen.
- It started and stopped a guest with key presses alone. The release build takes about 3 minutes with 6 jobs, and the program is 49 MB.
