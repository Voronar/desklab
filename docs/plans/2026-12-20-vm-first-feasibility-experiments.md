# Plan: VM-first feasibility experiments (QEMU + virtio-nvgpu + zero-copy viewer)

How this file works: **To do** holds only open work, in order. When a task passes, it becomes one line under **Done**, and its details go to [the findings](../exp-findings.md).

## End goal
- A maintainable tool to use instead of virt-manager or VirtualBox for experimenting with Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA host.
- Performance has to feel close to native, not hit a number by every means. Choose standard interfaces (KMS, upstream Wayland protocols, vhost-user) and small local patches over bespoke tricks, and drop work that only improves a benchmark.

## Where we are (2026-12-22)
- The stock Pop!_OS COSMIC session runs on QEMU with the guest rendering on the RTX 4070. Its frames reach a host window with no CPU copy, paced by the host display. Login, panel, dock, Firefox and Chrome work through forwarded input.
- Feasibility is shown. What remains is correctness under pressure, recovery, latency, the other desktops, and the performance gate.
- A minimal Hyprland session on Arch also runs, on the first boot and with no driver changes.
- The NixOS desktop lab works: Hyprland and niri are configurations of one guest, and switching takes about 10 s.
- **Next: N5** in Exp 7 (put ahead of the other tasks by the user, 2026-12-22), then N6, then task 1.

## To do, in order

### Exp 7: NixOS desktop lab (next)
One NixOS guest in which each desktop is a small config file, so trying another compositor or shell is a rebuild instead of a new VM. Hyprland is the base; then Quickshell, then Noctalia. N1–N4 are done. A desktop is a file in `nix/desktops/` plus a line in `nix/flake.nix`; `scripts/nixos-deploy.sh <configuration>` switches to it.

- **N5. Quickshell on Hyprland** (0.3.2 in nixpkgs). Quickshell is a toolkit, not a finished shell, so start with a small bar of our own: workspaces, window title, clock, one popup. It replaces Waybar.
  - What it tests: Qt Quick rendering on NVIDIA EGL, layer-shell surfaces, blur and animations.
  - Pass: the bar and popup work with input; the SEQ check passes with the bar visible; no fence errors or `event_vq full`.
- **N6. Noctalia**, on Hyprland first, then on niri (26.04 in nixpkgs).
  - Noctalia 5 (5.6.0 in nixpkgs) is a native rewrite that no longer uses Quickshell; nixpkgs has removed the old Quickshell-based version. So it is a separate test from N5, not a step on top of it.
  - niri is a new compositor for us, built on smithay like cosmic-comp. Bare niri runs and passes the SEQ check; its Chromium tab-switch test is inconclusive (white page centre), so settle that first.
  - Pass, on each compositor: bar, launcher, notifications and lock screen work; the SEQ and tab-switch tests pass.
- **Record for each desktop:** what needed changing in the driver, backend or guest tools. Problems with buffers, pointer or timing go to tasks 5–8 instead of being worked around here.
- **Question for the user:** after our own bar, should N5 also run a full Quickshell-based shell (for example Caelestia or DankMaterialShell)?

### Exp 3: finish the stock guest and guest tools
1. **CRC check in the stock guest.** Run the Exp 2 Step 1 check on `cosmic-nvgpu.qcow2`, with `dlp-check` in place of the viewer.
   - Pass: 180/180 frames identical. This closes the Exp 3 pass criteria.
2. **Harden the guest tools installer** (`guest-tools-guest.sh`).
   - Build the DKMS module before removing the distro's NVIDIA packages. Today it purges first, so a failed build leaves the guest with no driver.
   - Snapshot the overlay before installing, and document rollback.
   - Pin the tested combination (host driver 595.112.07, guest kernel 7.2.15-76070215-generic) and refuse others unless forced.
3. **Harden the launcher** (`cosmic-nvgpu-run.sh`).
   - Put the QMP, vhost-user and present sockets in a private 0700 per-VM directory, `$XDG_RUNTIME_DIR/desklab/<vm>/`, instead of `build/run/<disk>/`.
   - Pass the backend's `--caps` and `--vram-limit-mib` explicitly (today neither is set).

### Exp 4: make the virtual display correct, then responsive
4. **Fence A/B control.** Boot the guest with `fences=0` and rerun the Chrome tab-switch capture (needs one login).
   - Pass: the flicker returns with fences off, which confirms that fence forwarding fixed it.
5. **Buffer ownership under pressure.** A compositor must never draw into a buffer the host still reads. Two paths in patch 0006 break this: with all four hold slots full, the driver marks every held framebuffer released; and the 100 ms watchdog completes a flip without the previous buffer's RELEASE (seen with the host screen locked, at about 10 fps).
   - Keep frame pacing, presentation timestamps and permission to reuse a buffer separate. The watchdog may stand in for FRAME_DONE, never for RELEASE.
   - With all slots full, defer or drop the new present. A RELEASE missing far beyond the watchdog leads to session recovery, not reuse. VIEWER_GONE still releases everything.
   - Event queue: RELEASE and FenceSignal go ahead of pacing events; consecutive FRAME_DONE/PRESENTED events coalesce. Cap outstanding guest fences and queued completions, with a counter for each cap.
   - Check how cosmic-comp copes with a flip held for seconds (host locked).
   - Also seen when a niri session starts (one "no free hold slot").
   - Pass: no flip completes without its RELEASE (new counter); 0 "no free hold slot" in a browser session; the SEQ and tab-switch tests still pass; the session resumes cleanly after a host lock/unlock.
6. **Lifecycle test set.** Host lock/unlock, viewer resize, viewer restart, guest reboot, QEMU shutdown with the guest running.
   - Pass, for each: no torn or stale frames (SEQ/CRC where possible), no hang, and the session resumes.
   - Expected failure: a device reset after first use hangs the probe and deadlocks QEMU on `quit`, and a guest reboot likely hits it. If it does, do task 9 before tasks 7 and 8.
7. **Host-drawn pointer.** Today the pointer is part of the guest's frame and lags by the whole pipeline.
   - Add a KMS cursor plane. The backend forwards its image and hotspot, and the viewer sets it as its wl_pointer cursor. Position stays the absolute tablet's.
   - Check how cosmic-comp fills a cursor plane (GBM bo or dumb buffer; NVIDIA can't render LINEAR).
8. **Real refresh timing in flip events.** Flip events carry the guest send time and no vblank sequence, so cosmic-comp guesses when to repaint.
   - It also halves EGL clients' frame rate with egl-wayland2 1.0.2 or later, which paces by the reported refresh: 49 fps on a 120 Hz panel, against 112 with 1.0.1. A 120 Hz mode alone gives 86.
   - Give flips the host's presented time on the guest clock, plus a sequence counter, and offer a mode at the viewer's refresh.
   - Remeasure with `scripts/desk-latency.sh nixos`. Before, in COSMIC at 60 Hz: commit→presented p50 25 ms continuous, 31–36 ms (p95 55–60 ms) for sporadic updates.
9. **Device reset recovery.** On a virtio reset, the backend tears down the guest's RM clients, exports and fences, and answers again.
   - Pass: held framebuffers and pending fences end with errors, not hangs, and QEMU shuts down cleanly. Task 6 decides how large this is.
10. **Validate the remaining desktops:** COSMIC, then GNOME and KDE Plasma (as Exp 7 configurations if that works well). Hyprland, Quickshell, Noctalia and niri are in Exp 7.
    - COSMIC: recheck cosmic-term, and measure viewer-paced runs with the host screen on.
    - All: mode from the viewer's window size, and hotplug. Report a physical size on the virtual connector (Hyprland's auto scale picked 2 without one). Mutter and KWin may need dumb buffers for cursors.
    - Watch for GBM/EGL device-selection issues. Use Sway and Weston only for debugging.

### Exp 6: performance gate (last)
11. **Extend the measurement harness** (Exp 5; grows alongside the tasks above). Add guest page-flip timestamps, VMM and backend CPU%, and GPU%. Optional: camera-based input-to-photon latency.
12. **Run the gate.** Required before publishing any performance numbers; until then, all numbers are development observations.
    - Setup: QEMU, panel at 60 Hz, locked GPU clocks (the user runs `sudo nvidia-smi -lgc <min>,<max>`; undo with `-rgc`), host and guest back to back in one session.
    - Host baseline: 10 min with the host presenter, same loads.
    - Guest: 10 min at 1080p, paced by the viewer, with one light load and one of about 5 ms render time. Then the same through a real compositor's page-flips, COSMIC first.
    - Pass: 0 CPU readbacks; guest misses at most host baseline + 1 per 1000 (wp_presentation gaps over 1.5× refresh); under 1 frame of added latency (host clocks, producer hand-off → presented).
    - Record CPU for the backend, QEMU's vCPUs and the viewer, plus one run with default power management.
    - Rerun with locked clocks: the Exp 1 frame loop on QEMU, and the VirGL/Venus controls left from Exp 0 (Hyprland, p95/p99 presented frame times).
    - Responsiveness: one real-desktop run at the panel's 120 Hz with default clocks and sporadic input (`wlsync GAP_MS`, typing). It needs a guest KMS mode at the viewer's refresh; today there are only 60 Hz modes.

### Alongside: upstreaming
Open issues now and send independent fixes as small PRs (decided 2026-12-21). Each is drafted here and posted only after the user reviews it.
- virtio-nvgpu: 0001 (ABI tables), 0002 (REGISTER_SURFACE command per release), 0004 (GET_SHMEM_CONFIG, explicit window replace).
- nesbox: 0001 (guest PAT on Intel).
- QEMU: split 0001 into the 4 KiB vhost-user config limit, and SHMEM mappings kept out of the back-end's mem table.
- Raise device identity early with virtio-nvgpu: id 45 is the spec's SPI id, and QEMU documents `vhost-user-test-device-pci` as a development tool. A product needs a reserved virtio id and a named QEMU device.

## Open questions (cause unknown, not scheduled)
- Firefox's WebGL page runs at 20–30 fps through the viewer while Chrome holds 59; fences make no difference.
- cosmic-comp logs occasional "Failed to render texture ... import for wrong devices" (35 in about 45 min); `tools/dmabufimport` can't reproduce it.
- Weston drops about 28 frames per 1000 against kmscube's 3. Measure in task 12, don't tune before.
- The host itself misses about 3.3 vblanks per 1000 at 60 Hz, on whole seconds.

## Later, only if needed
- Forwarding guest fences to the host compositor (explicit sync end to end): only if heavy-frame latency shows a need.
- Direct scanout on the host: needs wp_viewporter/fractional-scale in the viewer. Product polish.
- Product launcher: give the viewer an input-only channel instead of the full QMP monitor.
- CUDA: not planned. It needs an aperture at fixed host addresses, which QEMU can't place.

## Decisions and constraints
- **"Unmodified ISO"** (user, 2026-12-20): the ISO boots unmodified on plain virtio-vga, then a guest tools step, like VirtualBox Guest Additions, installs the nvgpu module and the NVIDIA userspace matching the host driver.
- **Trust model** (2026-12-21): NVIDIA acceleration is for trusted guests. The backend replays guest requests through the host driver and shares guest RAM with QEMU; its sandbox limits damage but isn't an isolation boundary. Unfamiliar images run on virtio-vga by default, and virtio-nvgpu is an explicit per-VM choice.
- **Guest PAT:** on Intel hosts every VMM must honour it (QEMU 11+ with `honor-guest-pat=on`), or the GPU never sees guest writes.
- **ABI tables:** guest tools must ship them for every supported host driver. Generating them is mechanical.
- **No LINEAR buffers:** NVIDIA can't render to them, so the whole path is block-linear, and every frame carries stride, offset and modifier per plane.
- **Test host:** RTX 4070 Laptop, driver 595.112.07 (open modules), i9-14900HX, Ubuntu 26.04.1, GNOME 50.1 Wayland. Light load drops the GPU to a low-power state, so comparisons need locked clocks.

## Done (details in the findings)
- **Exp 0, baseline and audit** (2026-12-20): VirGL and Venus cap at about 35–45 fps on this host, and Venus shears widths that aren't pitch-aligned.
- **Exp 1, upstream on nesbox** (2026-12-20): the guest renders on the RTX 4070 at near-native speed, after three fixes.
- **Exp 2, zero-copy frames in a host window** (2026-12-20): export proven by CRC, 180/180; the guest is paced by host present events. Its performance gate became task 12.
- **Exp 3 so far:**
  - QEMU smoke test (2026-12-20): Exp 1 and Exp 2 results reproduced on QEMU 11.2.50, after four fixes.
  - Stock Pop!_OS guest (2026-12-21): overlay disk, guest tools v0, launcher, input forwarding; offscreen-draw 5/5.
- **Exp 4 so far:**
  - Virtual KMS spike (2026-12-20): Weston's desktop through guest page-flips, 997/997 flips completed by host events.
  - COSMIC session (2026-12-21): greeter, login and apps. The viewer uses explicit sync with Mutter and survives failed imports and resizes.
  - Fence forwarding (2026-12-21, patch 0007): Chrome's tab-switch flicker is gone, 0 back-and-forths; atomic kmscube and Weston's explicit sync work.
  - Hyprland on Arch (2026-12-22): unattended install, guest tools on a second distro and kernel (7.3.9), session with working input; the SEQ frame check and the Chromium tab-switch test pass. Frame rate and latency moved to N3.
- **Exp 5 so far:** `measure-control.sh`, `frameloop`, per-frame viewer CSVs, presenter event counters.
- **Exp 7 so far** (2026-12-22): N1 unattended NixOS install, N2 guest tools as a module, N3 Hyprland (SEQ and tab-switch tests pass, frame rate and latency measured), N4 switching between Hyprland and niri with one command.
