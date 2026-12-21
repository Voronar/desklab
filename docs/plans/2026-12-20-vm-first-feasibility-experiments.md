# Plan: VM-first feasibility experiments (QEMU + virtio-nvgpu + zero-copy viewer)

## End goal
- The end goal isn't 60 fps at any cost. It's a maintainable tool the user can use instead of virt-manager or VirtualBox for experimenting with Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA host.
- Performance has to feel close to native, not hit a number by every means. Choose standard interfaces (KMS, upstream Wayland protocols, vhost-user) and small local patches over bespoke tricks, and drop work that only improves a benchmark.

## Status
- DONE: Exp 0 (baseline, audit), Exp 1 (upstream on nesbox), Exp 2 (zero-copy guest frames in a host window, paced), Exp 3 smoke test (QEMU), Exp 4 KMS spike (2026-12-20: Weston's desktop in the host viewer through guest page-flips).
- Remaining, in order (agreed 2026-12-20; Exp 4 order revised 2026-12-21 after the external review):
  1. Rest of Exp 3 (about 1 week), NEXT: stock Pop!_OS + guest tools on `cosmic.qcow2`. Lower risk (Pop!_OS 26.04 runs the same 7.2.15 kernel we build against); needed for COSMIC, Exp 4's first desktop target. Left: the stock-guest CRC check, then the installer and launcher hardening (Exp 3, "From the review").
  2. Rest of Exp 4: fence forwarding (done; `fences=0` control left), then buffer ownership, the lifecycle test set, host-drawn pointer, refresh timing, device reset recovery; then desktop validation in priority order, starting with COSMIC.
  3. Exp 6 performance gate: last, and before any performance numbers are published (postponed from Exp 2 Step 3 by the user, 2026-12-20).
- Exp 5 (measurement harness) grows alongside and feeds Exp 6.

## Corrections to the pasted analysis that shape the plan
- "Unmodified ISO" and virtio-nvgpu conflict: the guest needs its kernel module plus NVIDIA userspace matching the host ABI. Realistic target: the ISO boots unmodified on plain virtio-gpu, then a "guest tools" step (like VirtualBox Guest Additions) installs the nvgpu module and the matching driver. Accepted as the definition of "unmodified ISO" (user, 2026-12-20).
- virtio-nvgpu has no KMS. The display path is the whole project; rendering speed is now confirmed on this host (Exp 1).
- Export may be easier in reverse: the host allocates scanout buffers (GBM/Vulkan, exportable DMA-BUF) and the guest RM client imports them, instead of turning guest RM allocations into host DMA-BUFs after the fact. (Not needed: path A passed in Exp 2 Step 1.)
- Host is an Intel i9-14900HX: KVM must honour guest PAT. Confirmed in Exp 1: without it the GPU never sees guest writes (DEVICE_LOST).
- Unverified claims from the paste (repo state, ABI profiles, QEMU Dec-2026 patch) were checked in Exp 0; see docs/exp-findings.md.

## Trust model (2026-12-21, from the external review)
- NVIDIA acceleration is a trusted-guest feature. The backend replays guest-originated requests through the host NVIDIA driver and shares guest RAM with QEMU. The sandbox (non-root, seccomp, Landlock, RM allowlists) limits damage but isn't an isolation boundary; QEMU's security model treats vhost-user process separation the same way.
- Unfamiliar images run on plain virtio-vga by default; virtio-nvgpu is an explicit per-VM choice. This fits the agreed "unmodified ISO" definition: the ISO boots on virtio-vga, and guest tools add acceleration.

## Exp 0: Baseline and source audit — DONE (2026-12-20)
- Host: RTX 4070 Laptop (AD106M), open kernel module 595.112.07, kernel 7.0, Ubuntu 26.04.1, GNOME 50.1 Wayland.
- Audit: path A (backend PRIME_HANDLE_TO_FD on the guest proxy's host GEM handle) is feasible; `vhost-user-test-device-pci` exists in upstream QEMU; upstream's `nesprobe --cost` tool is missing, so we wrote our own frame loop.
- Control (COSMIC guest, Pop!_OS 26.04): VirGL/Venus cap at about 35–45 FPS, with QEMU using about 1–1.7 cores. Venus mis-renders widths that aren't pitch-aligned (vkcube shears at width 500, correct at 512), so the frame descriptor must carry stride, offset and modifier per plane.
- The Hyprland control run and p95/p99 control frame times moved to Exp 6.

## Exp 1: Reproduce upstream on nesbox — DONE, gate passed (2026-12-20)
- Linux 7.2.15 guest with an Ubuntu-base rootfs (fakeroot, no root): Vulkan sees the RTX 4070; offscreen-draw passes 5/5.
- Three fixes, in `patches/`: generated ABI tables for 595.112.07; NVKMS REGISTER_SURFACE is command 17 on 580/595 and 16 elsewhere (an upstream bug); nesbox disables KVM's ignore-guest-PAT quirk (an Intel-only upstream blind spot).
- Frame loop at 1080p (same binary on host and guest): +0.01 ms per light round trip, +0.2–0.3 ms on 13 ms frames, p99 as tight as the host, and the same in-guest CPU per frame.
- Product implications: guest tools must ship ABI tables for every supported host driver (generation is mechanical), and every VMM must honour guest PAT on Intel.

## Exp 2: Guest frame to host Wayland window, zero-copy — DONE (2026-12-20; the gate moved to Exp 6)
Path A: every guest GEM proxy holds `owner_handle` + `host_handle`, so the backend calls PRIME_HANDLE_TO_FD on the owner's host render fd. Rendering never touches the window, so there is no CPU mapping. Details: docs/exp-findings.md.
- Step 0, host-only spike — DONE: the Rust viewer (`viewer/`, zwp_linux_dmabuf_v1 v4 + wp_presentation) and the host presenter (`tools/present/`) prove Mutter imports NVIDIA block-linear (`0x0300000000606014`) directly, width 500 at stride 2048 included; NVIDIA can't render to LINEAR. At 60 Hz the host misses about 3.3 vblanks per 1000 (on whole seconds, cause not yet found); light load parks the GPU in P5, so comparisons need locked clocks; pacing 60 fps on a 120 Hz panel fails on the host itself, so measurements run at the display's rate. Mutter composites even fullscreen (a GPU blit, no CPU copy).
- Step 1, export proof — PASSED with path A (patch 0003): 180/180 guest frames have the same CRC on the host at widths 500/512/1920; no GEM_MAP_OFFSET for presented buffers (zero copy); NVGPU_PRESENT round trip p50 0.15–0.20 ms. Path B isn't needed.
- Step 2, host→guest present events (sync v1) — DONE on QEMU (patch 0005): MsgType PresentEvent carries FRAME_DONE, RELEASE and PRESENTED from the viewer to the guest as DRM events; the backend holds DESTROY until release (race fixed). Viewer-paced 1080p run: 600/600 presented, 0 replaced, recv→commit p50 0.013 ms (open loop 5 ms; host baseline 0.014 ms), 8.35 drops per 1000 at unlocked clocks. No-viewer and viewer-killed runs finish without stalls. These events become the Exp 4 vblank (FRAME_DONE/PRESENTED) and flip-done (RELEASE of the previous buffer).
- Moved out of Exp 2:
  - Step 3 gate → Exp 6.
  - Sync v2 (explicit sync): in Exp 4 the guest kernel waits on the atomic commit's in-fence before presenting. Forwarding to a host drm_syncobj + wp_linux_drm_syncobj_v1 only if heavy-frame latency later shows a need.
  - Direct scanout: needs wp_viewporter/fractional-scale in the viewer; product polish, not feasibility.
  - Kill criterion and path B: no longer apply, since path A passed.

## Exp 3: Move to QEMU through vhost-user — smoke test DONE (2026-12-20); stock guest + guest tools remaining
- Smoke test — DONE (`scripts/exp3-qemu-run.sh`): QEMU 11.2.50 (`build/qemu`) with `-accel kvm,honor-guest-pat=on` and `vhost-user-test-device-pci`, the Exp 1/Exp 2 kernel and rootfs, direct kernel boot. offscreen-draw 5/5, frame loop close to nesbox, Step 1 CRC 180/180, guest frames in the host viewer. Four fixes: backend answers GET_SHMEM_CONFIG and replaces window mappings explicitly (virtio-nvgpu patch 0004); QEMU raises the vhost-user config limit to 4 KiB and keeps SHMEM mappings out of the back-end's mem table (qemu patch 0001). Graphics only: CUDA would need the aperture at fixed host addresses, which QEMU can't place.
- Remaining (after the Exp 4 spike): UEFI-boot the stock Pop!_OS COSMIC install on `build/disks/cosmic.qcow2`, then install the guest tools (module built for the distro kernel, NVIDIA userspace matching the host ABI). Pass: Vulkan in the stock guest renders on the RTX 4070 and the Step 1 CRC check passes there.
- Steps (started 2026-12-20), continuing into Exp 4's COSMIC validation:
  0. Overlay `build/disks/cosmic-nvgpu.qcow2` on `cosmic.qcow2` (the Exp 0 control disk stays untouched for Exp 6); boot `safe`, check SSH, kernel and packages.
  1. Guest tools v0 over SSH (`scripts/guest-tools-install.sh`): `virtio_gpu_nv.ko` (patches 0001–0006) for Pop's kernel; the host's staged NVIDIA userspace + GBM/EGL-Wayland in `/opt/desklab/nvidia`, registered system-wide (ld.so, GLVND EGL vendor with Mesa's kept, Vulkan ICD, GBM backend, EGL external platform, environment.d).
  2. Launcher `scripts/cosmic-nvgpu-run.sh`: UEFI, QEMU 11 + honor-guest-pat, backend + present socket, viewer, SSH, QMP. Keep `virtio-vga` at first and pin COSMIC to the nvgpu card.
  3. Exp 3 pass check in the stock guest (vulkaninfo/eglinfo, offscreen-draw 5/5, CRC 180/180).
  4. Input: `virtio-keyboard-pci` + `virtio-tablet-pci`; the viewer forwards `wl_keyboard`/`wl_pointer` as QMP `input-send-event`.
  5. Full COSMIC session (greeter → login → panel, dock, launcher); viewer `create` + `failed` instead of `create_immed`; cosmic-term, SEQ rerun, viewer-paced run with the host screen on.
- Progress (2026-12-21): steps 0–2 done; step 3: vulkaninfo/eglinfo on the RTX 4070 and offscreen-draw 5/5 in the stock guest (CRC check still to run); step 4 done (login and session through forwarded input); step 5: the session runs (greeter, login, panel, dock, Firefox, Chrome). Found on the way: virtio id 45 is the spec's SPI id (guest tools block spi_virtio), the viewer needed explicit sync with Mutter and a resize fix. Open from the user's first session: Chrome flickers on input and tab switches (no native fences in the guest; see Exp 4 sync), pointer and typing latency (cursor plane, 120 Hz, vblank timestamps).
- From the review (2026-12-21), after the CRC check:
  - Guest tools installer: build the DKMS module before removing the distro's NVIDIA packages (today `guest-tools-guest.sh` purges first, so a failed build leaves the guest with no driver). Snapshot the overlay before installing and document rollback. Pin the tested combination (host driver 595.112.07, guest kernel 7.2.15-76070215-generic) and refuse others unless forced.
  - Launcher: QMP, vhost-user and present sockets in a private 0700 per-VM directory (`$XDG_RUNTIME_DIR/desklab/<vm>/`) instead of `build/run/<disk>/`. Pass the backend's `--caps` and `--vram-limit-mib` explicitly (today neither is set). Later, in the product launcher: the viewer gets an input-only channel instead of the full QMP monitor.

## Exp 4: Virtual KMS output (about 3–4 weeks) — spike DONE (2026-12-20), passed
- Spike (minimal rootfs on QEMU) — PASSED: Weston 14 (DRM backend, NVIDIA GL renderer) shows its desktop with a guest EGL client in the host viewer; 997 of 997 presents completed by host events, no present errors, no CPU-mapped scanout buffer. Details: docs/exp-findings.md (Exp 4 Steps 0–3), patch `0006-desklab-kms.patch`.
  - Risk retired: NVIDIA's GBM backend and EGL on GBM accept the guest's `nvidia-drm` card node, so KMS lives on the same DRM device as the render node.
  - Design as built: one virtual connector/CRTC/primary plane; a flip presents through the Exp 2 path; its flip event waits for the viewer's FRAME_DONE and the previous buffer's RELEASE; a refresh-grid timer without a viewer, a 100 ms watchdog. IN_FORMATS without LINEAR (nothing in the path can render to or show it).
- Next, from the first COSMIC session (user, 2026-12-21), in order (items 2, 3 and 6 added from the external review, 2026-12-21):
  1. **Fence forwarding** (correctness): Chrome flickers on input and tab switches, because its Ozone/Wayland path hands GPU buffers to the compositor without a fence and the guest offers none (no `EGL_ANDROID_native_fence_sync`: GET_DEV_INFO reports no sync_fd/semsurf, and our dma-bufs carry no implicit fences). Reproduced by script: 18 old/new-tab back-and-forths in 89 frames, 2 with `--disable-gpu-compositing`. It affects every Chromium-based app (Chrome, VS Code, Slack, Discord). Firefox is fine: it presents through `eglSwapBuffers`, where NVIDIA's EGL CPU-waits. Route: forward NVIDIA's sync-file/semaphore-surface fence ioctls; the guest driver creates a `dma_fence`, exports it as a `sync_file` and signals it when the backend's host fence signals, so the guest reports `supports_sync_fd`. Pass: the tab-switch capture shows no back-and-forth with GPU compositing on, and the `dlp-check SEQ=1` tests still pass. Also unblocks atomic kmscube and Weston's explicit sync. Interim workaround: Chrome `--disable-gpu-compositing`.
     - DONE (2026-12-21), pass met: the tab-switch capture shows 0 back-and-forths with GPU compositing on (42 switches → 41 clean colour changes), wlsync SEQ passes with fences and syncobjs, Chrome/Firefox WebGL SEQ pass; atomic kmscube runs, Weston enables explicit sync. Still to do: a clean A/B with a guest booted `fences=0` (needs one login). Details: docs/exp-findings.md (Exp 4: fence forwarding).
     - Design (patch `0007-desklab-fences.patch`): the host reports `supports_semsurf` and `supports_sync_fd` (Ada), so forward the four SEMSURF ioctls (0x54–0x57); PRIME_FENCE (0x45/0x46) only if userspace asks.
       - CTX_CREATE: the existing nested GEM forwarder, no fd to translate (its NVKMS block names the RM client and semaphore surface by handle); the guest proxy gets its own `dma_fence` context, like the host's.
       - FENCE_CREATE / ATTACH: new `Fence` message; the guest picks the fence id before sending, so a fast signal can't beat the lookup. The backend makes the host sync file, owns it, and a `nvgpu-fences` thread polls it and sends `FenceSignal` (batched ids + status) on the event queue. The guest `dma_fence` (seqno = wait value) goes out as a `sync_file` (CREATE) or into the proxy's `dma_resv` (ATTACH, so dma-buf poll and KMS prepare_fb see it).
       - FENCE_WAIT: a guest fence still pending on the host is waited on host-side (its host sync file); anything else (signalled, foreign, merged) is waited on in the guest, then the backend waits on a pre-signalled stub sync file.
       - Host fences time out by themselves (≤5 s, error status); device removal signals all pending guest fences with -ENODEV. Module parameter `fences=0` restores today's behaviour for A/B runs.
       - Then `DRIVER_SYNCOBJ(_TIMELINE)` on the guest node (generic core code), so cosmic-comp can offer `wp_linux_drm_syncobj_v1` and use `IN_FENCE_FD`.
       - Test ladder: vulkaninfo + offscreen-draw 5/5 with semsurf on; `EGL_ANDROID_native_fence_sync` listed; a fence probe (signal latency, host-side and guest-side waits); atomic kmscube; Weston explicit sync; wlsync SEQ; then COSMIC + the Chrome tab-switch capture.
  2. **Buffer ownership under pressure** (correctness): two paths in patch 0006 break the rule that a compositor never draws into a buffer the host still reads. (a) With all four hold slots full ("no free hold slot"), the driver marks every held framebuffer released. (b) The 100 ms watchdog completes a flip without the previous buffer's RELEASE. Path (b) runs whenever Mutter stops sending frame callbacks: with the host screen locked, the guest ran on the watchdog at about 10 fps. A likely trigger for (a) is RELEASEs delayed by `event_vq full` bursts (up to 324 deferred events in browser use). The relays defer events and never drop them, but nothing bounds or orders them.
     - Design: keep frame pacing, presentation timestamps and permission to reuse a buffer separate. The watchdog may stand in for FRAME_DONE (pacing), never for RELEASE (ownership). When all slots are full, defer or drop the new present instead of releasing held buffers. A RELEASE missing far beyond the watchdog leads to session recovery, not reuse. VIEWER_GONE still releases everything. Check how cosmic-comp copes with a flip held for seconds (host locked).
     - Event queue: RELEASE and FenceSignal go ahead of pacing events, and consecutive FRAME_DONE/PRESENTED events coalesce. Cap outstanding guest fences (today `xa_limit_32b`) and queued completions, with counters when a cap is hit.
     - Pass: no flip completes without its RELEASE (new counter), 0 "no free hold slot" in a browser session, the SEQ and tab-switch tests still pass, and the session resumes cleanly after a host lock/unlock.
  3. **Lifecycle test set** (before tuning timing): host lock/unlock, viewer window resize, viewer restart, guest reboot, QEMU shutdown with the guest running. For each: no torn or stale frames (SEQ/CRC where possible), no hang, the session resumes. Known failure: a device reset after first use hangs the probe and deadlocks QEMU on `quit` (docs/exp-findings.md, Exp 3), and a guest reboot likely hits it. The results size item 6.
  4. **Host-drawn pointer** (pointer latency): the pointer is part of the guest's composited frame, so it lags by the whole pipeline (guest repaint + Mutter's queue, recv→presented p50 22–28 ms). Add a KMS cursor plane; the backend forwards its image and hotspot to the viewer, which sets it as its wl_pointer cursor, so the host draws the pointer at host latency (as SPICE does). Pointer position stays the absolute tablet's. Check how cosmic-comp fills a cursor plane (GBM bo vs dumb buffer; NVIDIA can't render LINEAR).
  5. **Real refresh timing in flip events** (typing/tab-switch latency): flip events carry the guest send time and no vblank sequence, so cosmic-comp's frame clock guesses when to repaint. Measured in the session: client commit→presented in the guest p50 25 ms continuous, 31–36 ms (p95 55–60 ms) for sporadic updates like typing (`wlsync GAP_MS`). Give flips the host's presented time on the guest clock plus a sequence counter, then remeasure.
  6. **Device reset recovery**: on a virtio reset, the backend tears down the guest's RM clients, exports and fences and answers again. Held framebuffers and pending fences end with errors, not hangs, and QEMU shuts down cleanly. Moves ahead of items 4–5 if item 3 shows that a guest reboot is broken.
- Still open from the spike:
  - Weston drops about 28 per 1000 vs kmscube's 3; measure in Exp 6 (flip-done held to RELEASE, unlocked clocks), don't tune yet.
  - For other desktops: mode from the viewer's window size and hotplug; maybe dumb buffers (Mutter/KWin use them for cursors).
  - cosmic-comp logs occasional "Failed to render texture ... import for wrong devices" (35 in ~45 min); `tools/dmabufimport` can't reproduce an import failure, cause open. The backend logs `event_vq full` bursts during browser use (ordering and caps in item 2).
  - Done: the viewer imports with `create` + `failed` (no longer fatal) and uses explicit sync with Mutter (`wp_linux_drm_syncobj_v1`).
  - Firefox's WebGL page runs at 20–30 fps through the viewer while Chrome holds 59; fences make no difference (A/B with `tools/nofence`). Cause open.
- COSMIC status (2026-12-21): the stock Pop!_OS session runs on the virtual KMS: greeter, login through forwarded input, panel, dock, Firefox, Chrome (with the flicker above). cosmic-term to recheck in the stock session; viewer-paced runs with the host screen on to measure.
- Validate in priority order (after the rest of Exp 3): 1) COSMIC, 2) Hyprland with Waybar and default keybinds, 3) Noctalia (Hyprland, then niri), 4) GNOME, 5) KDE Plasma.
- Watch for GBM/EGL device-selection issues; the rootfs already stages the NVIDIA GBM/EGL-Wayland files. Use Sway/Weston only for debugging.

## Exp 5: Measurement harness (grows alongside the experiments)
- Have: `measure-control.sh` (in-guest es2gears/vkcube FPS, QEMU CPU), `frameloop` (submit→fence latency, p50/p95/p99, CPU per frame), viewer per-frame CSVs (wp_presentation feedback, misses, recv→commit/presented), presenter event counters (FRAME_DONE→present latency, stalls).
- To add: guest page-flip timestamps, VMM and backend CPU%, GPU%. Optional: camera-based input-to-photon latency.

## Exp 6: Performance gate — LAST, required before publishing any performance numbers
Postponed from Exp 2 Step 3 (user, 2026-12-20). Until it runs, the numbers above are development observations, not claims. Runs on QEMU, panel at 60 Hz, locked GPU clocks (`sudo nvidia-smi -lgc <min>,<max>`, run by the user; undo with `-rgc`); host and guest back to back in the same session.
- Host baseline first: 10 min at 60 Hz, locked clocks, same loads (the host presenter, Exp 2 Step 0).
- Present path: 10 min at 1080p, guest presenter paced by the viewer. Loads defined by render time, not overdraw count (1000× overdraw would exceed 16.7 ms on the host alone): one light run and one at about 5 ms.
- Pass: 0 CPU readbacks (Step 1's ioctl trace); guest misses at most host baseline + 1 per 1000 (wp_presentation gaps over 1.5× refresh); under 1 frame of added latency, comparing the same interval on both sides (host clocks: producer hand-off → presented).
- Record CPU for the backend, QEMU's vCPUs and the viewer, plus one run with default power management for what a user sees.
- Also re-run with locked clocks: the Exp 1 frame loop on QEMU (its light round-trip p99 was looser than nesbox's), and the controls left from Exp 0 (Hyprland, p95/p99 presented frame times) for a like-for-like comparison with VirGL/Venus.
- Once Exp 4 works: the same measurements through a real compositor's page-flips (COSMIC first).
- Plus one real-desktop run at the panel's native refresh (120 Hz), with default clocks and sporadic input (`wlsync GAP_MS`, typing), next to the controlled 60 Hz runs. The steady-state runs measure presentation overhead; this one measures the responsiveness the project aims for. It needs a guest KMS mode at the viewer's refresh (today only 60 Hz modes).

## Upstreaming (decided 2026-12-21: open issues now, send independent fixes as small PRs)
- Fixes: virtio-nvgpu 0001 (ABI tables), 0002 (REGISTER_SURFACE command per release), 0004 (GET_SHMEM_CONFIG, explicit window replace); nesbox 0001 (guest PAT on Intel). Split qemu 0001 into two patches: the 4 KiB vhost-user config limit, and SHMEM mappings kept out of the back-end's mem table.
- Device identity, raised early with virtio-nvgpu: id 45 is the spec's SPI id (the guest tools block spi_virtio as a workaround), and QEMU documents `vhost-user-test-device-pci` as a development tool. A product needs a reserved virtio id and a named QEMU device.
- Each issue and PR is drafted here and posted only after the user reviews it.
