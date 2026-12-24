# Hyprland, niri and desktop shells, on Arch and NixOS

## Exp 4: Arch Linux with minimal Hyprland (2026-12-22) — session runs on the first boot
Guest: `build/disks/arch.qcow2`, Arch (ISO 2026.12.01), kernel 7.3.9-arch1-1, Hyprland 0.57.2 (aquamarine 0.16.0), Waybar, kitty, wofi. Hyprland's example config and keybinds, autologin on tty1. No driver or backend change was needed.
- **Install, unattended** (`scripts/arch-install.sh`): the live ISO takes our SSH key from a cloud-init seed disk, and the install runs over SSH in about 40 s. Snapshot `clean-install` in the qcow2 is the state before the guest tools.
- **Guest tools on Arch:** `guest-tools-guest.sh` now handles both families (GBM directory, mkinitcpio, pacman); 12 s. On Arch it refuses to run if a distro NVIDIA driver is installed, rather than removing it. `virtio_gpu_nv` (0001–0007) builds on 7.3.9 without warnings; before this it was built only on 7.2.15.
- **Session** (`scripts/cosmic-nvgpu-run.sh build/disks/arch.qcow2`): aquamarine renders on the RTX 4070 with explicit sync, scans out 3 XR24 block-linear buffers; EGL (GBM, Wayland, surfaceless) and Vulkan report 595.112.07. First 1000 flips: 996 done by host events, 1 by the watchdog, 0 present errors, 0 CPU-mapped scanout. 1959 fences, 0 errors, no `event_vq full`. Forwarded input works, Super binds and window dragging included.
- **Scale:** the virtual connector reports 0x0 mm and no EDID, so Hyprland's `auto` scale picked 2 at 1080p. The guest config sets 1; the driver should report a physical size.
- Hyprland logs "gpu driver doesn't support dumb buffers" and draws the pointer into the frame (no cursor plane), as COSMIC does.
- **Frame check** (`scripts/seq-wlsync.sh arch`: wlsync fullscreen on an empty workspace, read back by `dlp-check SEQ=1`): **PASS** at ITER 2000 (600 frames) and ITER 20000 (~65 ms of GPU per frame, 250 frames); every frame advanced, 0 repeated, 0 went back, 0 mixed. It covers an EGL client; Chromium's own buffer path is the next item.
  - One fence of about 4500 ended with an error status during these runs (first ever seen; the frames were correct). The test kills its client mid-frame, a possible trigger, but two repeats of that didn't reproduce it. Cause open.
  - The 100 ms watchdog completed 6 more flips (1 → 7) across the runs and the viewer/dlp-check switches. That is the path plan task 5 (buffer ownership) covers.
- **Chromium tab switches** (`VM=arch scripts/tabs-chrome.sh`, Chromium 159 on native Wayland): **0 back-and-forths** in two runs (60 switches → 59 colour changes, 58 → 57). Chromium reports ANGLE on the RTX 4070, GPU compositing and rasterization on, native fence sync present. No control with fences off was run here.
- **Hidden viewer:** for about 38 min the viewer got no frame callbacks (window hidden or host locked). Waybar's clock flipped once a second and the 100 ms watchdog completed each flip (11 → 2323), with the RELEASEs still arriving. The session resumed by itself when the window was shown again.
- With the panel at 120 Hz, continuous guest updates are presented every 8.35 ms (p50) although the KMS mode says 60 Hz: the viewer's FRAME_DONE sets the pace, not the mode. recv→presented p50 21 ms in ordinary use (unlocked clocks).
- Not run yet: a proper frame rate and latency run, guest reboot.

## Exp 7: NixOS desktop lab, N1–N4 (2026-12-22) — PASSED
Guest: `build/disks/nixos.qcow2` (64 GiB; snapshot `clean-install` is N1's state), NixOS 26.11 pinned in `nix/flake.lock` to the ISO's nixpkgs (`1fbe61b`), kernel 7.3.10, Hyprland 0.57.2 and aquamarine 0.16.0 (the same as the Arch guest), niri 26.04. No driver or backend change was needed.
- **N1, install** (`scripts/nixos-install.sh`): 28 s for the install, 4.5 s to boot; a second rebuild gives the same system path.
  - No QMP typing: `run-control-vm.sh SSHKEY=` passes the key as a systemd credential over SMBIOS. NixOS doesn't ship `provision.conf`, so the usual `ssh.authorized_keys.root` credential does nothing there; `tmpfiles.extra` works.
- **N2, guest tools** (`nix/guest-tools.nix`): Vulkan and EGL (GBM, surfaceless, device) on the RTX 4070 with 595.112.07; `offscreen-draw` 5/5.
  - The module has to be installed with the kernel's `modules_install`: nixpkgs 26.11 signs each module there and refuses one without its `.cer`.
  - The userspace comes from NVIDIA's installer (hash checked against NVIDIA's own), which needs `nvidia.acceptLicense`. `nix-ld` runs the host-built test tools.
- **N3, Hyprland:** SEQ PASS (600 frames at ITER 2000, 250 at ITER 20000); Chromium tab switches 0 back-and-forths (58 switches, 57 colour changes).
- **N4, switching** (`scripts/nixos-deploy.sh <configuration>`): Hyprland → niri → Hyprland, 8–13 s each once built, no VM reboot; SEQ passes on both after the switch.

### Frame rate and latency (`scripts/desk-latency.sh`; panel at 120 Hz, guest mode 60 Hz, unlocked clocks: development numbers)
| Guest | egl-wayland2 | Continuous | commit→presented p50 / p95 | host recv→presented p50 | Sporadic p50 / p95 |
|---|---|---|---|---|---|
| NixOS, Hyprland | 1.0.2 (nixpkgs) | 49 fps | 20.0 / 23.1 ms | 7.7 ms | 8.7 / 24.8 ms |
| Arch, Hyprland | 1.0.1 (host's) | 112 fps | 7.9 / 15.0 ms | 20.4 ms | 6.9 / 46.4 ms |

- **The gap is egl-wayland2's commit timing meeting our wrong refresh timing.** 1.0.2 fixes a units bug in presentation timestamps (commit `8cdf00aa4d`), so it now schedules each frame one refresh after the last present. The guest reports a 60 Hz mode and flip times that aren't vblanks, while the host paces flips at 120 Hz. In 1.0.1 the targets were meaningless and the client ran unpaced.
  - Same client and session on NixOS: 1.0.2 52 fps; 1.0.2 with only that commit reverted 110; 1.0.1 110; 1.0.3 51; the older egl-wayland 120.
  - With a 120 Hz mode set in Hyprland, unmodified 1.0.2 reaches 86 fps. The rest probably needs real flip timestamps (task 8).
  - Not worked around: 1.0.2 is right. Arch's 112 fps is above its own 60 Hz mode.
  - Ruled out by toggling: preemption model, real-time scheduling, `rcu_expedited`.
- `wlsync INTERVAL=0` didn't finish with 1.0.2 (stopped after over a minute). Not looked into.

### For later tasks
- **niri** starts and draws with its default config. "no free hold slot" was logged once, at a session start (task 5).
- **niri, Chromium tab switches: inconclusive** (settled 2026-12-23: the test read the pointer, see N6 step 2)**.** The page centre read white in every frame, also with `--start-fullscreen`, so the test saw neither tab. Open for N6.
- **Fence errors:** 3 of about 38,700 in the second boot, 1 of 2670 in the first; the frames were correct. The counter rose during runs of the SEQ and tab tests, which kill their client, as on Arch.
- niri's startup hotkey panel covers the area the SEQ check samples, which reads as "mixed" frames; the config skips it.

## Exp 7: Noctalia 5 on Hyprland, N6 step 1 (2026-12-23) — PASSED
Configuration `hyprland-noctalia` (`nix/desktops/hyprland-noctalia.nix`): Noctalia 5.6.0 from the pinned nixpkgs, replacing Waybar and wofi. No driver, backend or guest tools change was needed. The Hyprland config is now generated in `nix/hyprland.nix`, shared with plain `hyprland`, whose `hyprland.lua` came out byte-identical.
- **Surfaces** (`scripts/noctalia-check.sh`, real key presses over QMP, 22 s): 8/8. Launcher opens, starts an app and closes; control centre opens and closes; the lock screen refuses a wrong password and takes the right one. Bar, notification and settings window checked by eye in screenshots (`build/shots/nixos-hyprland-noctalia-*.png`).
- **Rendering:** Noctalia's own GLES renderer runs on the RTX 4070 (OpenGL ES 3.2, 595.112.07).
- **SEQ:** PASS (600 frames at ITER 2000, 250 at ITER 20000). Both run fullscreen, so the bar is not on screen.
- **Chromium tab switches:** 0 back-and-forths (60 switches, 59 colour changes).
- **Frame rate and latency** (`desk-latency.sh`, panel at 120 Hz, unlocked clocks): continuous 51 fps, commit→presented p50 / p95 19.5 / 21.0 ms, host recv→presented p50 7.1 ms; sporadic 7.3 / 26.3 ms. The same as plain Hyprland (49 fps, 20.0 / 23.1 ms), so the egl-wayland2 pacing gap above still sets the rate.
- **Counters** after all of it: 13,530 fences, 0 errors; no `event_vq full`.
- **Not tested:** compositor blur behind the shell. The layer rule is in place, but Noctalia's default panels are solid.
- **Not available in this guest:** Wi-Fi, Bluetooth, battery and power profiles (`recommendedServices` is off: it enables NetworkManager, which would compete with networkd for the NIC SSH uses), and sound (no audio device; the bar shows 0%).
- QEMU's QMP socket serves one client and the viewer holds it, so a script that sends keys hangs unless the viewer runs without `--qmp`. `noctalia-check.sh` restarts it that way for the run.

## Exp 7: niri's tab-switch test, and Noctalia on niri, N6 step 2 (2026-12-23) — PASSED
No driver, backend or guest tools change was needed.
- **The white page centre was the pointer, not niri.** `dlp-check CENTRE=1` read the one pixel at the output's centre; niri starts the pointer exactly there, and its outline is white. The frames themselves showed the right tab. It now reads three points across the middle and takes the majority. Bare niri: **0 back-and-forths** (58 switches, 57 colour changes).
- **Configuration `niri-noctalia`:** niri's default config plus an `include` with Noctalia's binds and rules. `nix/niri.nix` and `nix/noctalia.nix` hold the shared parts; the configs generated for `hyprland`, `hyprland-noctalia` and `niri` came out identical to before the split.
- **Surfaces** (`scripts/noctalia-check.sh`): 8/8. **SEQ:** PASS (600 and 250 frames). **Chromium tab switches:** 0 back-and-forths (58 switches, 57 colour changes).
- **Keyring dialog:** niri's NixOS module enables GNOME Keyring. With autologin nothing unlocks it, so Noctalia's request for a storage key opened "Choose password for new keyring". Now off in `nix/noctalia.nix`; the cost is that Noctalia keeps no encrypted history (clipboard, notifications) between sessions, as on Hyprland already.
- **Frame rate and latency** (panel at 120 Hz, unlocked clocks): continuous **60 fps**, commit→presented p50 / p95 31.9 / 32.7 ms; sporadic 5.1 / 16.2 ms. On Hyprland: 51 fps, 19.5 / 21.0 ms; 7.3 / 26.3 ms. Bare niri was not measured, so this is not split between niri and Noctalia.
  - niri logs "running faster than expected, throttling vblanks: expected refresh 16.67 ms, got vblank after 8.28 ms". It notices that our flips come at the host's 120 Hz while the mode says 60 Hz, and holds clients to 60. The likely cause of the steadier rate and of the two refreshes of latency; task 8 (real flip timestamps and a mode at the viewer's refresh) should show it.
- **Counters:** 21,385 fences, 1 error status. It appeared during the SEQ, tab, session restart and latency steps, as in earlier runs; every frame check passed.

## Arch, Hyprland and Dux Modular Shell at 120 Hz (2026-12-23) — the output holds 120, apps drop under panel animations
Guest: `build/disks/arch-dms.qcow2`, an overlay on `arch.qcow2` (which must not change while the overlay is in use). DMS 2.2.1 (`dux-shell` from `extra`, dux-qt-runtime 0.4.88, Qt 6.12.1) replaces Waybar; Hyprland 0.57.2, egl-wayland2 1.0.1. No driver, backend or guest tools change was needed. DMS was started by hand with `dms run`; its generated Hyprland files are not included in `hyprland.lua`, so this is Hyprland's example look, with DMS's default opaque panels.

`scripts/shell-fps.sh arch-dms 400 8`, 1080p guest, host on an external 4K 120 Hz monitor, unlocked clocks. Two runs per mode, in the order 60, 120, 120, 60:

| Phase | Guest mode | Host fps | Late frames per 1000 | App's own fps |
|---|---|---|---|---|
| Host only, no VM (`exp2-host-baseline.sh`) | – | 119.4 | 4.8 | – |
| App drawing, shell idle | 120 Hz | 119.6, 119.2 | 2, 6 | 113, 111 |
| App drawing, shell idle | 60 Hz | 119.1, 119.4 | 8, 5 | 109, 113 |
| App drawing, panels opening and closing | 120 Hz | 119.3, 119.6 | 5, 4 | 86, 86 |
| App drawing, panels opening and closing | 60 Hz | 116.1, 119.3 | 20, 4 | 92, 86 |
| Panels only | 120 Hz | 113.2, 113.1 | 23, 49 | – |
| Panels only | 60 Hz | 117.4, 116.8 | 23, 21 | – |

- With an app drawing, the output is level with the host alone. The app itself loses about a quarter of its frames while panels animate. Cause not looked into.
- "Panels only" is not explained. The GPU sat in P5 then, and the end of an animation also counts as a late frame (any gap from 12.5 to 100 ms does).
- The guest's 60 or 120 Hz mode made no clear difference here. A 120 Hz mode can be set at runtime: `hyprctl eval 'hl.monitor({ output = "", mode = "1920x1080@120", position = "auto", scale = 1 })'`.
- This did not carry over to NixOS, whose egl-wayland2 1.0.2 paces by the reported refresh (see Exp 7), until [task 8](virtual-display.md).
- Fences: 63273 made, 0 errors. No `event_vq full`, no "no free hold slot".
- **Flickering stripe at the top of the window: a `wlsync` bug, fixed.** It never resized its buffer after Hyprland's second configure, so in a tiled window the top 86 rows (1080 − 994) were never drawn. Before the fix 90 of 90 scanned-out frames had it, after it 0 of 90. Chromium on the same desktop: 0 of 90 frames with a change in its top 140 rows. Fullscreen runs (`desk-latency.sh`, `seq-wlsync.sh`) were not affected.

## Dux Shell on NixOS (2026-12-23) — works; slower than on Arch because of egl-wayland2 1.0.2
`nix/desktops/hyprland-dux.nix`: nixpkgs' `programs.dux-shell` (2.1.2) on Hyprland 0.57.2. Bar, launcher and control centre open by shortcut; the lock screen refuses a wrong password and takes the right one. The full tests pass (pixel-exact, tab switches, viewer restart, reboot); two checks first had to stop assuming a maximized browser and a colourful desktop.

`scripts/shell-fps.sh <guest> 400 8`, 1080p at 120 Hz, unlocked clocks, all on the same evening:

| Guest | egl-wayland for the app | App alone: host fps / app fps | Panels moving: host fps / app fps | Panels only: host fps |
|---|---|---|---|---|
| NixOS, 4 runs (3 for panels only) | egl-wayland2 1.0.2 | 114-117 / 109-112 | 108-110 / 66-68 | 104-107 |
| NixOS, 2 runs | egl-wayland 1.1.24 | 118-120 / 117-120 | 117 / 109 | not run |
| Arch, 2 runs | egl-wayland2 1.0.1 (as recorded above) | 118-120 / 110-112 | 118 / 86 | 109-111 |

- **Cause of the gap with an app drawing:** the library's frame timing. Only the app's library was changed (`DRAW_ENV=__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS=...`), in the same session. This is the "what is left on Hyprland" effect from patch 0008, larger while panels animate.
- Not worked around yet: milestone 6. The shell and Hyprland themselves still used 1.0.2 in every NixOS run.
- Panels only: slightly slower than Arch, and the shell draws more frames (770-810 against 580). Dux is 2.1.2 here and 2.2.1 on Arch; cause not looked into.

## Guest tools disk on NixOS (2026-12-24)
- `nix/guest-tools.nix` no longer names a driver version. `/run/opengl-driver` has links into `/var/lib/desklab/nvidia`, and a service fills that from the disk: copies the libraries and sets their search path with `patchelf`. Under 2 s when the disk or the system's libraries changed, 0.04 s otherwise.
- On a throwaway copy with Hyprland: smoke tests, tab switches (29, none went back) and 599 of 600 frames advancing. Hyprland itself has the libraries from there loaded. The virtual power button shuts it down in 2 s.
