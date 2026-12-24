# Plan: VM-first feasibility experiments (QEMU + virtio-nvgpu + zero-copy viewer)

> **Closed 2026-12-23**, replaced by [desklab 0.1](2026-12-23-desklab-0.1.md). Kept as history, and for the details of the open tasks that plan refers to.

How this file works: **To do** holds only open work, in order. When a task passes, it becomes one line under **Done**, and its details go to [the findings](../findings/README.md).

## End goal
- A maintainable tool to use instead of virt-manager or VirtualBox for experimenting with Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA host.
- Performance has to feel close to native, not hit a number by every means. Choose standard interfaces (KMS, upstream Wayland protocols, vhost-user) and small local patches over bespoke tricks, and drop work that only improves a benchmark.

## Where we are (2026-12-23)
- The stock Pop!_OS COSMIC session runs on QEMU with the guest rendering on the RTX 4070. Its frames reach a host window with no CPU copy, paced by the host display. Login, panel, dock, Firefox and Chrome work through forwarded input.
- Feasibility is shown. What remains is correctness under pressure, recovery, latency, the other desktops, and the performance gate.
- A minimal Hyprland session on Arch also runs, on the first boot and with no driver changes.
- The NixOS desktop lab works: Hyprland and niri are configurations of one guest, and switching takes about 10 s.
- Noctalia 5 runs in the same guest on Hyprland and on niri, and passes N6's checks on both.
- Guest desktops run at the host panel's 120 Hz: the guest gets a mode at that refresh and flip times on the host's vblanks (task 8, taken early by the user, 2026-12-23).
- Dux Modular Shell, built on a Quickshell fork, runs on the Arch guest with Hyprland at the panel's 120 Hz. It takes the place of the plain Quickshell test (N5), dropped by the user 2026-12-23.
- **Next: Exp 8** (the new set of guests), which takes in tasks 2 and 3. Task 13 is postponed.

## To do, in order

### Exp 7: NixOS desktop lab (N1–N4 and N6 done, N5 dropped)
One NixOS guest in which each desktop is a small config file, so trying another compositor or shell is a rebuild instead of a new VM. Hyprland is the base; Noctalia runs on it and on niri. A desktop is a file in `nix/desktops/` plus a line in `nix/flake.nix`; `scripts/nixos-deploy.sh <configuration>` switches to it.

- **N6. Noctalia** — **passed** 2026-12-23 on Hyprland (`hyprland-noctalia`) and on niri 26.04 (`niri-noctalia`).
  - Noctalia 5 (5.6.0 in nixpkgs) is a native rewrite that no longer uses Quickshell; nixpkgs has removed the old Quickshell-based version. So it says nothing about Quickshell; the DMS run on Arch covers that.
  - niri is a new compositor for us, built on smithay like cosmic-comp. Bare niri passes the SEQ and tab-switch tests; the white page centre seen at first was the pointer, a fault in the test.
  - Pass, on each compositor: bar, launcher, notifications and lock screen work (`scripts/noctalia-check.sh`); the SEQ and tab-switch tests pass.
- **Record for each desktop:** what needed changing in the driver, backend or guest tools. Problems with buffers, pointer or timing go to tasks 5–8 instead of being worked around here.

### Exp 8: four guests, one command (agreed 2026-12-23, not started)
Fewer systems to look after, each with one job. Arch retires; KDE neon was considered and dropped in favour of Fedora KDE.

- **`nixos`**: experiments with compositors and shells (Hyprland, niri, Noctalia, Dux). All customizing happens here, in `nix/`.
- **`fedora-gnome`** and **`fedora-kde`**: Fedora 45, stock GNOME 51 and Plasma 6.8.
- **`pop`**: stock Pop!_OS 26.04 with COSMIC, the Debian-based guest. It keeps the guest tools honest on a second distro family.
- **Stock** means the distro's defaults plus only our SSH key, the guest tools, automatic login and no idle lock. Each stock guest is a clean base disk with an overlay, so a reset throws the overlay away.

Steps, in order:
- **G1. The `desklab` command.** `list`, `up`, `down`, `ssh`, `reset` and `switch <desktop>` (NixOS only), each taking a guest's name. It replaces passing disk paths, `KNOWN=` and the COSMIC-named launcher.
  - A small file per guest holds its disk, SSH port and sizes; each guest gets its own port and known_hosts. Includes task 3 (private run directory, explicit backend limits).
  - One guest at a time, as today: `up` refuses while another runs. `reset` asks first.
  - Pass: every existing guest starts, answers SSH and shuts down cleanly by name; the test scripts take a guest's name.
- **G2. Dux on NixOS**, as `hyprland-dux` (`dux-shell` 2.1.2 in our nixpkgs; Arch had 2.2.1).
  - Pass: `scripts/shell-fps.sh` within noise of the Arch numbers in the findings; SEQ and tab-switch tests pass.
- **G3. Retire Arch.** Remove its install scripts and the Arch branch of the guest tools; the findings stay. Delete `arch.qcow2` and `arch-dms.qcow2` (6 GB) only after the user confirms.
- **G4. Guest tools for Fedora.** Add a Fedora branch: dnf, dracut, `/usr/lib64` and SELinux left enforcing. Do task 2 in the same pass, so Debian and Fedora share the safer order (build first, then remove).
  - Fedora's releases are fixed but its kernel moves within one (7.2 now, 7.3 expected). Test one kernel update: DKMS must rebuild the module, and a failed build must leave the old kernel bootable.
- **G5. Fedora GNOME**, installed unattended from Fedora's unmodified network installer with a kickstart file, so it can be rebuilt.
  - Pass: login, input, Firefox and Chrome work; the CRC, SEQ and tab-switch tests pass; frame rate measured at 120 Hz. First run of Mutter as a guest compositor, so expect cursor and GPU-selection problems (task 10).
- **G6. Fedora KDE**, from the same kickstart with the KDE package set. Same pass criteria, first run of KWin.
- **G7. Bring Pop into line.** Rename `cosmic-nvgpu` to `pop`, script its automatic login and idle settings (made by hand today), and measure COSMIC at 120 Hz.

### Exp 3: finish the stock guest and guest tools
1. **CRC check in the stock guest** — **passed** 2026-12-23, see Done. With it, the Exp 3 pass criteria are met.
2. **Harden the guest tools installer** (`guest-tools-guest.sh`). Done as part of G4.
   - Build the DKMS module before removing the distro's NVIDIA packages. Today it purges first, so a failed build leaves the guest with no driver.
   - Snapshot the overlay before installing, and document rollback.
   - Pin the tested combination (host driver 595.112.07, guest kernel 7.2.15-76070215-generic) and refuse others unless forced.
3. **Harden the launcher** (`cosmic-nvgpu-run.sh`). Done as part of G1.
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
8. **Real refresh timing in flip events** — **passed** 2026-12-23 (patch 0008), see Done.
   - Left over: Hyprland doesn't take a new mode on a connected output, so moving the viewer to a monitor with another refresh needs a new guest session. COSMIC has the 0008 module but hasn't been remeasured; its session restores a saved 60 Hz mode until 120 is picked in its display settings.
9. **Device reset recovery.** On a virtio reset, the backend tears down the guest's RM clients, exports and fences, and answers again.
   - Pass: held framebuffers and pending fences end with errors, not hangs, and QEMU shuts down cleanly. Task 6 decides how large this is.
10. **Validate the remaining desktops:** COSMIC on Pop (G7), then GNOME and KDE Plasma on Fedora (G5, G6). Hyprland, niri and Noctalia are in Exp 7.
    - COSMIC: recheck cosmic-term, and measure viewer-paced runs with the host screen on.
    - All: mode from the viewer's window size, and hotplug. Report a physical size on the virtual connector (Hyprland's auto scale picked 2 without one). Mutter and KWin may need dumb buffers for cursors.
    - Watch for GBM/EGL device-selection issues. Use Sway and Weston only for debugging.

13. **Survive the host GPU going to sleep.** Seen once (Arch, 2026-12-23): QEMU stopped the VM with "kvm run failed Bad address" after the host had been idle for minutes. Likely cause, not reproduced: with the host's screen blanked the GPU suspends and NVIDIA's driver revokes the mappings behind the guest's window; a guest access starts the wake-up, but KVM tries only once and QEMU treats the error as fatal.
    - **Postponed** (user, 2026-12-23). Until then the user keeps GNOME from blanking the screen while a VM runs.
    - The one attempt to reproduce it was inconclusive: the screen went off as intended, and the user, seeing no signal, restarted the computer before the test ended. Whether the host was still working is unknown. Next time, agree on the moment and the duration first, and check the host over SSH from another device.
    - Candidate fix: QEMU retries that error for a bounded time. Workaround: keep the GPU awake while a VM runs (`power/control` = `on`, needs root).
    - Pass: the guest survives 10 minutes with the host's screen blanked.

### Exp 6: performance gate (last)
11. **Extend the measurement harness** (Exp 5; grows alongside the tasks above). Add guest page-flip timestamps, VMM and backend CPU%, and GPU%. Optional: camera-based input-to-photon latency.
12. **Run the gate.** Required before publishing any performance numbers; until then, all numbers are development observations.
    - Setup: QEMU, panel at 60 Hz, locked GPU clocks (the user runs `sudo nvidia-smi -lgc <min>,<max>`; undo with `-rgc`), host and guest back to back in one session.
    - Host baseline: 10 min with the host presenter, same loads.
    - Guest: 10 min at 1080p, paced by the viewer, with one light load and one of about 5 ms render time. Then the same through a real compositor's page-flips, COSMIC first.
    - Pass: 0 CPU readbacks; guest misses at most host baseline + 1 per 1000 (wp_presentation gaps over 1.5× refresh); under 1 frame of added latency (host clocks, producer hand-off → presented).
    - Record CPU for the backend, QEMU's vCPUs and the viewer, plus one run with default power management.
    - Rerun with locked clocks: the Exp 1 frame loop on QEMU, and the VirGL/Venus controls left from Exp 0 (Hyprland, p95/p99 presented frame times).
    - Responsiveness: one real-desktop run at the panel's 120 Hz with default clocks and sporadic input (`wlsync GAP_MS`, typing). The guest has a KMS mode at the viewer's refresh since task 8.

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
- **Guests** (user, 2026-12-23): NixOS for experiments, stock Fedora for GNOME and Plasma, Pop!_OS kept as the Debian-based guest. Arch goes.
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
  - CRC check in the stock guest (2026-12-23): 180/180 frames identical.
- **Exp 4 so far:**
  - Virtual KMS spike (2026-12-20): Weston's desktop through guest page-flips, 997/997 flips completed by host events.
  - COSMIC session (2026-12-21): greeter, login and apps. The viewer uses explicit sync with Mutter and survives failed imports and resizes.
  - Fence forwarding (2026-12-21, patch 0007): Chrome's tab-switch flicker is gone, 0 back-and-forths; atomic kmscube and Weston's explicit sync work.
  - Refresh timing (2026-12-23, patch 0008): NixOS clients went from 46 to 110–112 fps on Hyprland and from 60 to 119–120 on niri, on a 120 Hz panel.
  - Hyprland on Arch (2026-12-22): unattended install, guest tools on a second distro and kernel (7.3.9), session with working input; the SEQ frame check and the Chromium tab-switch test pass. Frame rate and latency moved to N3.
- **Exp 5 so far:** `measure-control.sh`, `frameloop`, per-frame viewer CSVs, presenter event counters.
- **Exp 7 so far** (2026-12-22): N1 unattended NixOS install, N2 guest tools as a module, N3 Hyprland (SEQ and tab-switch tests pass, frame rate and latency measured), N4 switching between Hyprland and niri with one command.
