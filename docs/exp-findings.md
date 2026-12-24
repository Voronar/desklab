# Exp findings (2026-12-20)

## Host
- CPU: Intel i9-14900HX (the KVM guest-PAT caching note applies).
- GPU: GeForce RTX 4070 Max-Q / Mobile (AD106M, 10de:2860). Single dGPU; no iGPU listed by lspci.
- Driver: 595.112.07, **open** kernel modules (DKMS).
- Kernel 7.0.0-28-generic, Ubuntu 26.04.1, GNOME Shell 50.1 on Wayland.
- QEMU 10.2.1 (Ubuntu package). Toolchain: cargo/rustc, gcc 15.2, ninja present; meson and vulkaninfo missing.

## Upstream sources (cloned into `upstream/`, not built yet)
- nestrilabs/virtio-nvgpu @ 90b3ce4 (2026-12-03), Apache-2.0 / GPL-2.0 / BSD-3.
- nestrilabs/nesbox @ eb915b0 (2026-12-15), Apache-2.0.

## What the audit confirmed or corrected
1. **ABI coverage.** Tables exist for 535.129.03, 580.178.04, 595.71.05, 595.104.02, 615.71.09 and 620.73.04. A release without its own table uses the nearest older one, so 595.112.07 resolves to 595.104.02. Still to verify with the rig probe set; the fallback refuses where an old table would be wrong.
2. **Guest DRM is a real render node with proxied GEM objects.** The guest module forwards nvidia-drm GEM ioctls (ALLOC_NVKMS_MEMORY, IMPORT/EXPORT_NVKMS_MEMORY, EXPORT_DMABUF_MEMORY, MAP_OFFSET) to a host render-node fd held by the backend. Each guest GEM object is a proxy that stores the host handle (`owner_handle`).
   → **Exp 2, path A is now concrete:** the backend can resolve a guest proxy to its host GEM handle and call `DRM_IOCTL_PRIME_HANDLE_TO_FD` on its own render-node fd to get a real host dma-buf. No new memory plumbing is needed, only a new "export for present" message and handing the fd to the viewer. This becomes the primary path; path B (host-allocated buffers) is the fallback.
3. **Synchronization is the real gap.** `supports_sync_fd` and `supports_semsurf` are off: PRIME fence ioctls (0x05/0x06) and SEMSURF (0x14–0x17) are not forwarded. Guest buffers carry no exportable fences. First implementation: the guest agent waits for render completion on the CPU, then sends present. Wake cost is about 0.02 ms per the architecture doc. Later: forward the fence ioctls and map them to a host `drm_syncobj` for `wp_linux_drm_syncobj_v1`.
4. **The backend only opens render nodes, never card nodes.** That matches our design: the host viewer does presentation, not the backend.
5. **A QEMU path already exists in upstream:** `device/bin/vhost-user-nvgpu.rs` serves virtio device ID 45 over vhost-user. It places GPU mappings through the vhost-user **SHMEM_MAP/UNMAP** backend requests and needs `memory-backend-memfd,share=on`.
   → **Blocker for Exp 3 on the packaged QEMU:** Ubuntu's 10.2.1 has no `vhost-user-device-pci` and no SHMEM_MAP support (checked with `-device help` and the binary's symbols). Exp 3 needs a QEMU built from upstream with the vhost-user SHMEM series, or a small dedicated `vhost-user-nvgpu-pci` device.
6. **Security** matches the paste: per-VM non-root backend, seccomp and Landlock, generated RM allowlists, capability gating (`--caps`), approximate `--vram-limit-mib`. There is no hardware isolation; the host NVIDIA driver is trusted.

## Blocked in session 1 (resolved in session 2)
The Claude Code nono sandbox has no access to `/dev/kvm` or `/dev/dri`. The Venus/VirGL control measurement, Exp 1 and every GPU step need a session started with those devices allowed (`--allow-file /dev/kvm --read /dev/dri`, plus write access to the render node and `/dev/nvidia*`), or the commands must be run by hand.

## Device access and first build (session 2, claude-desklab profile)
- Read-write open works for /dev/kvm (KVM API 12, EPT on), /dev/dri/renderD128 and /dev/nvidia{ctl,0,-modeset,-uvm}. The Wayland socket connects.
- `nvidia-smi`: RTX 4070 Laptop GPU, 595.112.07, 8188 MiB.
- virtio-nvgpu builds cleanly with rustc 1.100.1. Use `CARGO_HOME=~/.cache/cargo-desklab`, because ~/.cargo is read-only in the sandbox. Output goes to `build/target`. `vhost-user-nvgpu` needs `--features vhost-user`.
- `nvgpu-sandbox-selftest`: "landlock ABI 8, 139 seccomp instructions; every check held". The backend's own sandbox works inside nono.
- `vhost-user-nvgpu` starts and waits on its socket. ABI table selection is logged only once a VMM connects (still to check in Exp 1/3).
- **The guest gets NVIDIA userspace from the host, not from the guest image.** `nvgpu-userspace --stage <dir>` exports the host's driver files (45 files, 519 MiB) over a filesystem share. So "guest tools" means the guest kernel module plus mounting this share, with no per-guest driver install.
- **Gap for our compositors:** the staging tool uses NVIDIA's manifest paths and misses Ubuntu's separately packaged GBM/EGL-Wayland: `nvidia-drm_gbm.so`, `15_nvidia_gbm.json`, `libnvidia-egl-wayland*` (1.1.21, not the manifest's 1.1.20). COSMIC, Hyprland and niri all need GBM. Fix: the guest uses its own distro's egl-gbm/egl-wayland (open source, not tied to the kernel ABI), or we patch the staging tool to pick up the distro files.

## Control run 1: Venus on stock QEMU 10.2.1 + NVIDIA 595.112.07 (2026-12-20)
- Config: `virtio-vga-gl,hostmem=4G,blob=on,venus=on`, `-display gtk,gl=on`, Pop!_OS 26.04 (COSMIC) installer, i9-14900HX host.
- About 7 minutes into the install (17:22:21), QEMU's host GL context died: `eglMakeCurrent failed` about 5,500/s (over 1M total) and `Failed to create fence sync object`. QEMU's GPU memory dropped to 6 MiB and it spun about 8 cores.
- Effect: guest fences never complete, so the COSMIC compositor freezes. The guest ignored ACPI power-off. The VM had to be quit over QMP; the qcow2 checked clean.
- Probable causes, not yet confirmed: (a) the Intel-host guest-PAT issue with blob mappings (this QEMU has no option for it), (b) an NVIDIA EGL context reset. The host kernel log (NVRM Xid) can't be read from the sandbox (`dmesg_restrict`), so check `journalctl -k | grep -i xid` outside it.
- **This is the stock Venus path failing on exactly our target setup, and it supports the virtio-nvgpu direction.** Next: repeat with VirGL (no blob) on the installed disk to separate the Venus/blob path from QEMU's GTK/EGL display path.
- Installs now use `scripts/run-control-vm.sh safe ...` (no host 3D).

## Correction: control runs so far rendered on llvmpipe, not NVIDIA
- With VirGL, the guest reports `virgl (LLVMPIPE (LLVM 22.1.2, 256 bits))`. The host side of virglrenderer was using Mesa's software rasterizer. es2gears_wayland ran with QEMU at about 918% host CPU.
- Cause: the nono sandbox granted the device files but not a directory read of `/dev/dri`. EGL device enumeration (`openat("/dev/dri", O_DIRECTORY)` → EACCES) fails, NVIDIA EGL finds no device, and libglvnd/Mesa fall back to llvmpipe. `eglinfo` segfaults on the same path. Vulkan is unaffected (vulkaninfo lists the RTX 4070).
- So **the Venus freeze in control run 1 is not yet attributable to NVIDIA**: QEMU's GTK/EGL was most likely on llvmpipe too. Both runs must be redone with `/dev/dri` readable (draft: profile-drafts/system-common.json).
- Check for every future run: the guest's `eglinfo -B` renderer must contain "NVIDIA".

## Control run 2: VirGL and Venus on the NVIDIA GPU (2026-12-20, /dev/dri readable)
Guest: Pop!_OS 26.04, COSMIC session (cosmic-comp on virtio-gpu, GL through virgl), 1280x800 QEMU GTK window, host GNOME 50.1 Wayland. Raw output is in `build/results/`.

- **Host renderer is NVIDIA in both modes:** the guest reports `virgl (NVIDIA GeForce RTX 4070 Laptop GPU/PCIe/SSE2)`.
- **VirGL** (`virtio-vga-gl`, no blob): es2gears_wayland gives 39 → 40 → 36 → 35 → 30 FPS in 5 s windows. QEMU uses about 1 host core. No GL errors.
- **Venus** (`blob=on,venus=on,hostmem=4G`): es2gears gives 39 → 32 → 31 → 31 → 31 FPS. Venus vkcube on NVIDIA: 1,800 frames in 46.9 s = **38.4 FPS**. QEMU uses about 1 core. No freeze in 45+ minutes, so the run-1 freeze was the llvmpipe setup.
- Venus exposes every host Vulkan ICD. With lavapipe installed on the host, the guest's first device was `Venus (llvmpipe)`. The launcher now sets `VK_DRIVER_FILES` to the NVIDIA ICD in venus mode.

**Conclusion:** GL through VirGL and Vulkan through Venus both stall at about 31–40 FPS, below 60 Hz, on trivial scenes, with QEMU near one saturated core. The cap doesn't depend on the guest graphics API, which points at the shared part: the scanout and present path (guest page flip → virtio-gpu resource flush → QEMU GTK/EGL blit on QEMU's main thread). That is exactly the part Exp 2 and Exp 4 replace. It is the baseline to beat: **about 35 FPS presented, falling over time.**

Still to measure for a full baseline: Hyprland guest, per-frame times (p95/p99) rather than 5 s averages, and `-display dbus` instead of GTK (QEMU's dmabuf display path), to see how much of the cap is GTK-specific.
- **Correctness: Venus vkcube on NVIDIA shows only stripes** (user observation, default swapchain modifiers). Its 38.4 FPS counts frames presented, not correct frames. Hypotheses: (1) modifier/tiling mismatch, where the NVIDIA block-linear swapchain image is sampled as linear by the guest compositor's virgl GL import; (2) the Intel guest-PAT caching issue on blob mappings. Test: `MESA_VK_WSI_DEBUG=linear` (forces linear WSI images). If the cube renders correctly, it's (1).
- `MESA_VK_WSI_DEBUG=linear` **did not fix it** (still zigzag tearing), so a WSI modifier mismatch is unlikely. **Leading hypothesis: Intel guest-PAT.** By default KVM ignores guest PAT on Intel (`KVM_X86_QUIRK_IGNORE_GUEST_PAT`), so the guest's WC mappings of host-visible blob memory become WB and GPU reads see stale cache lines. The packaged QEMU 10.2.1 can't turn the quirk off.
- **Upstream QEMU master (11.2.50, e3245de, 2026-12-20) has both things we need:** `-accel kvm,honor-guest-pat=on` (default off; it disables the quirk through KVM_CAP_DISABLE_QUIRKS2) and the vhost-user SHMEM_MAP/UNMAP support virtio-nvgpu requires (Exp 3). The generic device is now `vhost-user-test-device-pci`, not `vhost-user-device-pci` as virtio-nvgpu's docs say.
- Next: build QEMU master (`upstream/qemu`) and rerun Venus with `honor-guest-pat=on`. If the cube is correct, guest-PAT is confirmed and must be on for every NVIDIA blob path, including virtio-nvgpu's shared-memory window.

## Control run 3: QEMU 11.2.50 (master) + honor-guest-pat=on, Venus on NVIDIA
- Build: `upstream/qemu` @ e3245de into `build/qemu`. Sandbox workarounds: Nix Python 3.14 base venv (`build/pybase`) with meson/pip unpacked; the configure `tooling` group (pip, blocked by /etc/debian_version) made non-fatal locally. Launcher: `QEMU_BIN=build/qemu/qemu-system-x86_64 PAT=on scripts/run-control-vm.sh venus ...`.
- Every requirement in Mesa's Venus docs for NVIDIA with an Intel CPU is met: driver ≥ 570.86, kernel ≥ 6.16, QEMU ≥ 11 with `honor-guest-pat=on`.
- Performance (COSMIC guest): es2gears 43–45 FPS steady (vs 39 → 31 on QEMU 10.2.1); Venus vkcube 43.5 FPS; QEMU 1.1–1.7 host cores. Still below 60.
- **Root cause of the "stripes": row-pitch mismatch in the Venus → compositor buffer hand-off.** Guest screenshots (`scripts/guest-shot.sh`, files in `build/shots/`) show diagonal shear for vkcube at 500 px wide (2,000 B/row), with default modifiers and with `MESA_VK_WSI_DEBUG=linear` alike, and a **correct cube at 512 px wide (2,048 B/row)**. guest-PAT is not the cause. NVIDIA pads image rows (probably to 256 B or more), and somewhere between the guest WSI's dma-buf params and the compositor's virgl GL import of the blob resource that pitch is lost and tight packing is assumed. Not yet pinned to guest Mesa virgl vs virglrenderer 1.2.0 (Ubuntu package).
- Consequence: stock Venus on NVIDIA mis-renders any Vulkan window whose width × 4 isn't pitch-aligned. That makes it unusable as a general desktop path on our target hardware, separate from the FPS cap. Our own path (virtio-nvgpu + host dma-buf export) must carry stride/offset/modifier explicitly per plane, which is already in the Exp 2 FrameDescriptor design.

## Exp 1 setup
- No virtiofsd and no root, so we don't use upstream's run-guest.sh/stage-guest.sh flow. Instead:
  - `scripts/exp1-build-rootfs.sh`: Ubuntu 26.04.1 base tarball, sha256-verified, built with fakeroot + `mkfs.ext4 -d`, so files are root-owned without a loop mount. The host NVIDIA userspace (`nvgpu-userspace --stage`, dereferenced) is copied into `/mnt/nvidia` in place of the virtiofs share, plus the Ubuntu GBM/EGL-Wayland files, vulkaninfo, the Vulkan loader, libdrm and `offscreen-draw`. 1.2 GB image, builds in 11 s.
  - `scripts/exp1-guest-probe.sh` (init): insmod, env check, nvidia-smi, vulkaninfo, offscreen-draw pixel check, poweroff.
  - `scripts/exp1-run.sh`: backend as the normal user (it refuses root anyway) plus nesbox, with no tap and no virtiofs.
- Upstream notes: `run-guest.sh` passes `--config` but nesbox takes the config file as a positional argument. The `--cost` frame-time benchmark tool (`nesprobe`) is not in this repo, so Exp 1 checks correctness with `offscreen-draw` (host: all PASS on the RTX 4070) and gets a frame-time loop of our own later.
- Guest kernel: Linux 7.2.15 (sha256-verified, the same version as the Pop!_OS guest), built with upstream's `driver/guest-kernel.config` (flex/bison installed by the user; vmlinux builds in 1m30s). `virtio_gpu_nv.ko` built against it.

## Exp 1 result: virtio-nvgpu renders on the RTX 4070 from a nesbox guest (2026-12-20)
**Gate passed.** Guest (Linux 7.2.15, 2 vCPU / 2 GiB, nesbox) sees `NVIDIA GeForce RTX 4070 Laptop GPU`, driver `595.112.07`, through the host's own userspace. `offscreen-draw`: discrete GPU, fence signalled, centre red, corner blue, 18.1% coverage; **5/5 PASS**. Logs: `build/exp1/logs/ninth.*`.

It took three fixes, two of them in upstream. Patches are in `patches/` and apply in order to virtio-nvgpu @ 90b3ce4 / nesbox @ eb915b0:

1. **No ABI tables for 595.112.07** (`patches/virtio-nvgpu/0001-…`). The fallback to 595.104.02 is deliberately strict: a control is refused unless *every* release agrees on its size. RM control `0x214` is 256 bytes in 535 and 384 bytes elsewhere, so it was refused, and the Vulkan ICD couldn't initialise (`vk_icdGetInstanceProcAddr` failed). I generated the tables from NVIDIA's open kernel modules at tag 595.112.07 using upstream's five generators. They're byte-identical to 595.104.02 apart from the version, and `cargo test -p abi` passes 61/61. Two test fixtures that hard-coded "newest table below 600 = 595.104.02" were updated.
   - Product note: we'll need tables for every host driver users have. Generating them is mechanical, a few seconds per release. Shipping them, or generating them at install time, is a packaging task.
2. **Upstream bug: NVKMS `REGISTER_SURFACE` hard-coded as command 16** (`0002-…`). `enum NvKmsIoctlCommand` is positional. `NVKMS_IOCTL_CHECK_LUT_NOTIFIER` precedes it in 580.x and 595.x only, so REGISTER_SURFACE is **17** there and 16 in 535/615/620. Upstream validated on 615, so on 595 neither the guest driver nor the backend translated the surface's memFd. NVKMS got a meaningless fd and returned EPERM. Worse, command 16 on 595 is DECLARE_DYNAMIC_DPY_INTEREST, which would have been rewritten at offset 16. The fix picks the number by release on both sides, and a unit test pins all seven releases.
3. **Intel-only: KVM ignored the guest's PAT** (`patches/nesbox/0001-…`). The symptom: vkCreateDevice → `VK_ERROR_DEVICE_LOST`, after repeated ~11 s stalls (VID_HEAP_CONTROL + MAP_DMA, then silence, then RM_FREE). The backend maps every GPU allocation write-combined into the window. VMX's default `KVM_X86_QUIRK_IGNORE_GUEST_PAT` makes that write-back, so pushbuffer and GPFIFO writes stay in the CPU cache, and the GPU never sees the non-snooped sysmem. Upstream only tested on a Ryzen host, and AMD SVM always honours guest PAT. nesbox now disables the quirk (`KVM_CAP_DISABLE_QUIRKS2`, bit 9) before creating vCPUs, as QEMU 11 does with `honor-guest-pat`. **Exp 3 consequence:** the QEMU path needs `-accel kvm,honor-guest-pat=on` (QEMU ≥ 11) on Intel hosts. The distro's QEMU 10.2.1 lacks this option.

Smaller items:
- The minimal rootfs needed the GLVND dispatch libs (`libEGL.so.1`, `libGLX.so.0`, `libGLdispatch.so.0`, `libGL.so.1`, `libOpenGL.so.0`). Nothing links them, but `libGLX_nvidia` (the Vulkan ICD) resolves `ErrorF`, `__malloc_hook` and similar through them. Without them `vk_icdGetInstanceProcAddr` fails.
- Guest shutdown: `echo o > /proc/sysrq-trigger` is asynchronous, so init must stay alive (`sleep`) until the ACPI S5 write lands. Otherwise the kernel halts and nesbox waits until its timeout.
- `nvidia-smi` still prints only `Failed to initialize NVML: N/A`. NVML isn't on our path, so this is low priority.
- The backend refuses `NV2080_CTRL_CMD_GPU_GET_PIDS` (host information) by design. There are also benign `UNMAP_MEMORY: no mapping` warnings on teardown.
- The host GPU also drives the GNOME session, and that caused no conflict (upstream's rigs were headless).

### Exp 1 frame-time loop: guest vs host (same binary, same GPU, 1920x1080)
`scripts/build-frameloop.sh` builds upstream's offscreen-draw with its checks unchanged, plus a timed loop. Each frame is submit → `vkWaitForFences`; `INSTANCES` overdraws for GPU load. Host: `scripts/exp1-host-frameloop.sh`. Guest: the same specs run from the probe. Two runs each, both shown as run 1 / run 2. Logs: `build/exp1/logs/{host,guest}-frameloop-{1,2}.txt`.

| frame | host mean | guest mean | host p99 | guest p99 | in-process CPU/frame host → guest |
|---|---|---|---|---|---|
| clear + 1 triangle | 0.036 / 0.038 ms | 0.041 / 0.047 ms | 0.21 / 0.23 | 0.12 / 0.12 | 0.008 → 0.007-0.010 ms |
| + 8 MB readback | 0.84 / 0.77 ms | 0.78 / 0.80 ms | 1.07 / 1.11 | 1.08 / 1.10 | 0.06-0.08 → 0.03-0.05 ms |
| 1000× overdraw | 3.56 / 3.57 ms | 3.78 / 3.76 ms | 3.77 / 3.80 | 4.00 / 3.98 | 0.12-0.13 → 0.11-0.13 ms |
| 4000× overdraw (≈60 fps budget) | 13.20 / 13.22 ms | 13.39 / 13.50 ms | 13.47 / 13.57 | 13.66 / 13.82 | 0.29-0.35 → 0.26 ms |

- The completion path adds about **0.01 ms per round trip** when the wait spins, and **0.2-0.3 ms** when the frame is long enough for the driver to sleep and be woken through the backend's event queue. That's 1.5-2% of a 13 ms frame, and the tails are as tight as the host's. Rendering itself runs at native speed, which is expected: the same GPU runs the same command buffers.
- The guest process doesn't spin: its CPU per frame matches the host's. What this doesn't count is the CPU used by nesbox's vCPU threads and the backend. That gets measured with the presentation path in Exp 2/5.
- **Conclusion for the plan:** GPU execution and completion are not the bottleneck; they run at near-native speed. Whether we reach 60 fps depends on presentation: getting frames out of the guest without copies (Exp 2) and into a compositor (Exp 4). The control runs capped there at 35-45 FPS.

## Exp 2 Step 0: host-only presenter → viewer, no VM (2026-12-20)
Pieces (build with `scripts/build-exp2.sh`, run with `scripts/exp2-host-baseline.sh TAG [viewer args]`; logs and per-frame CSVs in `build/exp2/logs/`):
- `tools/present/dlp.h`: the present protocol between a frame producer and the viewer. SOCK_SEQPACKET, fixed little-endian layouts, dma-buf fds by SCM_RIGHTS. The producer listens (in Step 1 that's the sandboxed backend, which already binds its socket before entering the sandbox) and the viewer connects. Messages: HELLO (the compositor's format/modifier pairs), IMPORT (buffer + FrameDescriptor: fourcc, w/h, per-plane offset/stride, modifier), PRESENT, DESTROY; and back: FRAME_DONE, RELEASE, PRESENTED.
- `tools/present/presenter.c`: host Vulkan producer. Picks a modifier both the device and the compositor take, makes 3 exportable images, renders a test pattern (45° stripes that bend under a stride error, a bar that steps 8 px per frame, a binary frame counter), then CPU-waits on the fence and sends PRESENT (sync v1).
- `viewer/` (Rust, wayland-client 0.31): one wl_buffer per IMPORT via zwp_linux_dmabuf_v1 v4 (`create_immed`), wp_presentation feedback, wl_buffer.release → RELEASE, mailbox replace if a frame arrives before the next frame callback. Optional `--target-fps` pacing through wp_commit_timing_v1.

Results (RTX 4070 Laptop, 595.112.07, GNOME 50.1 / Mutter 18, 2560x1600 eDP at 120 Hz):
- **Mutter imports NVIDIA block-linear dma-bufs from a client directly.** The compositor offers 322 format/modifier pairs, 14 of them for XR24. The device's six exportable render modifiers (`0x0300000000606010`–`…15`) are all among them, and the driver picks `0x0300000000606014`. 1080p: stride 7680. **Width 500: stride 2048** (rows padded to 2,048 B), imported and shown with the stride we declare. That's the case Venus loses (Exp 0, run 3).
- **NVIDIA can't render into LINEAR-modifier images.** LINEAR's tiling features are `0x1dc03` (sampled, storage, blit, transfer), with no COLOR_ATTACHMENT. So zero-copy means block-linear, and a linear buffer would cost a GPU blit. Neither Mutter nor our design needs linear.
- **Full rate (120 Hz), 1080p windowed, first 10 s:** 119.4–119.8 fps presented, all frames shown, 0 discarded. Missed vblanks: 1–5 per 1000, single misses (one 16.7 ms gap). **This is only the GPU's boost period; see the next item.**
- **Sustained runs (2 min, 40 s): about 115 fps, 42–44 missed vblanks per 1000, submit→presented p50 21.8 ms, p99 31 ms.** About 10 s in, the driver moves the GPU from P4 (1.6 GHz) to **P5: 225–285 MHz graphics, 810 MHz memory, about 37% utilization, 7.3 W** (`nvidia-smi` sampled every 2 s, `build/exp2/logs/s0-clocks.txt`). Render+wait then triples (1.1 → 3.2–3.6 ms) and stays there, and Mutter's composite on the same GPU slows too. On AC power, platform profile `balanced`. **For measurements:** compare host and guest with locked clocks (`sudo nvidia-smi -lgc <min>,<max>`, undo with `-rgc`) to isolate the VM's cost, and separately with default power management for what a user sees. Latency: submit→presented p50 23.0 ms, p99 23.7–24.0 ms; viewer recv→commit 0.014 ms. The ~22 ms recv→presented (≈2.7 refreshes) is Mutter's queue depth when a client renders on every frame callback; it's the same for host and guest, so the gate compares against it.
- **Fullscreen at the native 2560x1600:** 119.8 fps, 2 misses per 1000 in 10 s, but **no direct scanout** (no ZERO_COPY in any feedback): Mutter still composites. Still zero CPU copies, at the cost of a GPU blit. Leaving direct scanout for later.
- **Heavy frames:** a 7.3 ms render (400× full-screen overdraw) gives 105 fps and 120 misses per 1000 at 120 Hz. Sync v1 renders after the frame callback and CPU-waits, so render time adds directly to Mutter's 8.3 ms budget. For a 60 fps gate the scene must stay well under one refresh.
- **Pacing to 60 fps on a 120 Hz panel doesn't work cleanly on this host** (tried: wall-clock sleep 57/1000 misses; frame-callback ticks; presentation-anchored timer with leads; wp_commit_timing targets: all 16–45% of frames at 25 ms). Two host causes, neither related to the VM:
  1. Mutter sends frame callbacks when it starts compositing (not at vblank), and it presents a commit-timing target at the vblank *after* the target plus one extra frame of queue.
  2. Light, intermittent load lets the laptop GPU drop to a low-power state. Render+wait for a trivial frame goes from 0.4 ms (p99 0.6) at 120 fps to 2–3 ms (p99 10–12 ms) at 60, and Mutter's own composite on the same GPU slows the same way. Presentation intervals that aren't multiples of 8.33 ms (11.1, 13.6, 19.9 ms) also suggest the panel runs variable refresh.
  → **The gate should run at the display's own rate**: either with the panel set to 60 Hz (the gate as written), or at 120 Hz judged against this host baseline (stricter on throughput, but the host already shows 1–5 misses per 1000).
- Mutter 50 offers `wp_commit_timing_manager_v1`, `wp_fifo_manager_v1` and `wp_linux_drm_syncobj_manager_v1`, so sync v2 (explicit sync) has its compositor side.
- **Panel at 60 Hz (user switched, 2026-12-20; the gate mode):** visual check at 500x400, stride 2048 passed. The user's screenshot (`bin/Screenshot From 2026-12-20 20-45-02.png`) shows straight 45° stripes, a crisp bar and crisp counter cells (the counter is at the *top*; Vulkan's y points down). GNOME draws the 500x400 buffer at about 667x533: the buffer is scale 1 and gets upscaled by the display scale, so pixel-exact output and direct scanout will need wp_viewporter/fractional-scale in the viewer. Run `look` (1200 frames): 58.7 fps, 17 misses per 1200; 13 of them are the screenshot itself (a 117 ms stall at 12 s, render+wait 18–23 ms) and the seconds after it. The other 4 (≈3.3 per 1000) land at 5.02, 8.02, 18.02 and 20.02 s, on whole seconds, so probably a periodic host repaint; still to identify. submit→presented p50 46 ms (≈2.7 refreshes, the same Mutter queue depth as at 120 Hz).

## Exp 2 Step 1: export proof, guest → host dma-buf (2026-12-20) — PASSED
Changes: `patches/virtio-nvgpu/0003-desklab-present.patch` (applies after 0001/0002; checked on a clean worktree):
- **Guest driver:** `DRM_IOCTL_NVGPU_PRESENT` (`_IOWR('d', 0x70, 96 bytes)`, in the driver range, clear of nvidia-drm's 0x40–0x5f) on the render node. It resolves the guest GEM handle to the proxy's (owner handle, host handle) and sends **MsgType::Present = 9** on the owner's handle, with the descriptor (fourcc, w/h, per-plane offset/stride, modifier, seq, guest times). Userspace header: `tools/present/nvgpu_present.h`.
- **Backend:** `--present-socket PATH` (bound before the sandbox; the seccomp filter already allows accept4/sendmsg). `device/src/present.rs` calls `DRM_IOCTL_PRIME_HANDLE_TO_FD` on the owner's host render-node fd, caches the dma-buf per (owner, host handle), and sends IMPORT (fd by SCM_RIGHTS) once per viewer, then PRESENT by id with host receive timestamps. The export is dropped on GEM_CLOSE (hooked in the ioctl path) or when the file closes, and the viewer gets DESTROY. With no viewer connected, presents still succeed and are counted.
- **Tools:** `presenter /dev/dri/renderD128` (guest mode: Vulkan dma-buf → PRIME_FD_TO_HANDLE → NVGPU_PRESENT), `dlp-check` (host: imports into Vulkan with the explicit plane layout, reads back, CRC-32), `scripts/exp2-run.sh` (nesbox + backend + dlp-check or `VIEWER=1`), `scripts/exp2-guest-init.sh`. The rootfs script now takes `OUT`, `EXTRA_BINS` and `PROBE`.
- `cargo test -p device`: 188 pass and 3 fail, and the same 3 fail on upstream + 0001/0002 alone (real-GPU mapping tests: `maps_turing_usermode_aperture_for_real`, `repeated_map_unmap_…`, `closing_the_fd_…`). They predate our change; not investigated.

Results:
- **CRC check, guest → host: 180/180 frames identical** at 500x400, 512x400 and 1920x1080 (modifier `0x0300000000606014`, strides 2048/2048/7680). The guest's own readback CRC equals the host's readback of the backend's exported dma-buf. Logs: `build/exp2/logs/s1-first.*`. Host-only control (presenter → dlp-check) also 120/120 at each size.
- **Zero copy:** the presented GEM objects saw only GEM_IMPORT_NVKMS_MEMORY (0x41) and GEM_CLOSE (0x09), 9 each, and no GEM_MAP_OFFSET, so they were never placed in the window or CPU-mapped. 9 exports for 180 presents. The 171 mmaps in the run are the driver's RM setup (about 57 per process).
- **NVGPU_PRESENT round trip: p50 0.15–0.20 ms, p99 ≤0.47 ms** (guest ioctl → backend export/send → reply).
- "Linear and block-linear" from the plan: NVIDIA can't render to LINEAR (Step 0), so only block-linear was tested.
- Guest CHECK readback is slow (≈70 ms per frame at 500x400, 720 ms at 1080p): the guest CPU reads the readback buffer through the window, which is write-combined under honour-guest-PAT. That's test-only, not the present path.
- **Guest frames on the host screen** (`VIEWER=1`, 1080p, open-loop 60 fps, panel 60 Hz): 59.5 fps for 10 s, 598/599 presented, 4 misses per 1000, recv→presented p50 38.8 ms. Without Step 2's feedback the guest isn't paced to the compositor: frames wait up to 15 ms for the frame callback (recv→commit p95 9.5 ms), with one mailbox replace. One end-of-run race: GEM_CLOSE becomes DESTROY while a queued frame still names that buffer ("PRESENT of unknown buffer"). Step 2 should hold DESTROY until the buffer is released.

## Exp 3 smoke test: the Exp 1/Exp 2 guests on QEMU (2026-12-20) — PASSED
Setup: `scripts/exp3-qemu-run.sh` (`EXP1=1` for the Exp 1 rootfs, `VIEWER=1` for the viewer). QEMU 11.2.50 (`build/qemu`) with `-accel kvm,honor-guest-pat=on`, q35, `memory-backend-memfd,share=on`, the same Linux 7.2.15 `vmlinux` booted directly (PVH), the same rootfs images, serial console. The backend is attached with `vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024`. Logs: `build/exp3/logs/`.

What it took (four problems, each found by a run):
1. **The backend advertised SHMEM but didn't answer GET_SHMEM_CONFIG.** nesbox hardcodes the region sizes; QEMU's generic device asks for them. The backend now reports the 1 GiB window (shmid 1). The aperture (shmid 2) is left out: it needs UVM pools at fixed host addresses, which QEMU can't place, and it only serves CUDA; the guest driver treats a missing aperture as "no CUDA".
2. **QEMU caps vhost-user device config at 256 bytes** (`VHOST_USER_MAX_CONFIG_SIZE`, an assert); virtio-nvgpu's is 4024. The vhost-user spec sets no limit and virtio-pci gives device config a 4 KiB region, so the constant is now 4096. The shmem-config message already makes the payload union about 2 KiB.
3. **"VIRTIO Shared Memory mapping overlap."** The device code treats a window placement as "replace whatever is there" (nesbox's mapper uses MAP_FIXED) and never withdraws RM mappings when it frees them. QEMU refuses overlapping SHMEM_MAPs and only unmaps an exact (offset, len). Fixes: the vhost-user transport tracks its live mappings and unmaps any overlap before placing or withdrawing, and the three places that free RM mappings (UNMAP_MEMORY, fd close, teardown) now withdraw them from the window. Without the second fix QEMU would keep holding host GPU mappings until their offset was reused.
4. **"vhost_set_mem_table failed: No buffer space available"** (hundreds), then **a deadlock on process exit** once REPLY_ACK was on. QEMU listed every SHMEM mapping (fd-backed RAM) in the back-end's mem table: past the memslot limit that fails, and when the table shrinks back under the limit, a SHMEM_UNMAP triggers SET_MEM_TABLE while the back-end's worker holds its lock waiting for the unmap ack. QEMU's `vhost_section()` now skips memory regions owned by a `virtio-shared-memory-mapping` (the back-end placed them; it already has the memory). REPLY_ACK stays on in the backend so a mapping is in place before the guest is told about it.

Patches: `patches/qemu/0001-vhost-user-config-4k-and-skip-shmem-in-mem-table.patch` (items 2 and 4, 17 lines), `patches/virtio-nvgpu/0004-qemu-shmem-config-and-window-replace.patch` (items 1 and 3; applies after 0001–0003, checked on a clean worktree). Both QEMU changes look upstreamable. Regression: nesbox Step 1 still passes (60/60), `cargo test -p device` is 188 pass and the same 3 pre-existing failures.

Results:
- **Exp 1 on QEMU:** offscreen-draw 5/5 PASS. Frame loop at 1080p (QEMU vs nesbox, single runs, unlocked clocks): light draw p50 0.051 vs 0.046 ms (p99 0.50 vs 0.12), readback p50 0.86 vs 0.76 ms, 1000 instances 3.89 vs 3.75 ms, 4000 instances 13.42 vs 13.48 ms; CPU per frame the same. Light round-trip tail is looser under QEMU; recheck with locked clocks in the gate.
- **Exp 2 Step 1 on QEMU: 180/180 frames have the same CRC** on the host at 500x400, 512x400 and 1920x1080 (block-linear, strides 2048/2048/7680); 9 exports for 180 presents; NVGPU_PRESENT round trip p50 0.13–0.36 ms, p99 ≤0.58 ms. QEMU's own log is empty.
- **Viewer on QEMU** (1080p, open-loop 60 fps, panel 60 Hz, 10 s): 59.3 fps, 595/599 presented, 7 drops (11.8 per 1000, vs 4 on nesbox), recv→presented p50 36 ms. Still unpaced (Step 2) and short, so not yet a QEMU-vs-nesbox comparison. The end-of-run "PRESENT of unknown buffer" race shows up here too.
- Graphics only: CUDA under QEMU would need the aperture, which needs a dedicated QEMU device that maps pools at fixed host addresses. Not needed for the desktop goal.

## Exp 2 Step 2: host→guest present events, sync v1 (2026-12-20) — DONE, on QEMU
Changes: `patches/virtio-nvgpu/0005-desklab-present-events.patch` (after 0001–0004; checked on a clean worktree), `tools/present/presenter.c` (guest mode), `tools/present/nvgpu_present.h`, `scripts/exp2-update-image.sh` (swaps the module and presenter into `build/exp2/rootfs.ext4` with debugfs, root-owned, no full rebuild), `scripts/exp3-qemu-run.sh` (`VIEWER=none`, `KILL_AFTER=N`).
- **Protocol:** `MsgType::PresentEvent = 10`, host→guest on the event queue, a 48-byte `PresentEventMsg` (kind FRAME_DONE / RELEASE / PRESENTED, buffer id, seq, host time, refresh, flags). `PresentResp.flags` bit 1 says a viewer is connected, so events will follow.
- **Backend:** the viewer socket moved out of `Presenter` into a `ViewerLink` behind its own lock. A relay thread (`nvgpu-present`, started and stopped with the event pump) polls the viewer socket and the listener and pushes events onto the event queue as they arrive; it never takes the backend's big lock, which is held across guest ioctls. Events that meet a full queue wait in order and are retried every 1 ms. The link tracks what the viewer holds: **DESTROY is held until RELEASE** (fixes the Step 1 "PRESENT of unknown buffer" race), and when the viewer goes away every held buffer gets a RELEASE plus one FRAME_DONE, flagged VIEWER_GONE, so a guest can't wait forever.
- **Guest driver:** event buffers grow to the largest message; `NVGPU_MSG_PRESENT_EVENT` becomes a driver-private DRM event (`0x80000070`, 40 bytes) queued with `drm_event_reserve_init`/`drm_send_event` on the render-node file that presented last, read with the existing `drm_poll`/`drm_read`. The target file is cleared in a `.release` wrapper, because `drm_file_free()` releases pending events *before* `postclose`. An event nobody can take is dropped (rate-limited warning), never queued on a dying file. Exp 4's page-flip events replace this routing for compositors.
- **Presenter (guest):** render on FRAME_DONE into a buffer the viewer released; FPS>0 additionally caps the rate. No viewer (no VIEWER bit) → buffers free at once and a 60 fps timer paces. One second without any event counts as a stall and frees every buffer.

Results (QEMU, 1080p, panel 60 Hz, unlocked clocks, 10 s):
- **Viewer-paced:** 600/600 presented, 0 discarded, **0 replaced** (open loop: 4), 59.5 fps, 5 drops (8.35 per 1000), interval p99 20.3 ms. **recv→commit p50 0.013 ms** (open loop 5.0 ms; host Step 0 baseline 0.014 ms): frames now arrive when the compositor asks. submit→presented p50 42.8 ms, p99 48.2 ms (host at 60 Hz: 46 ms, Mutter's queue depth). Guest: 59.8 fps, render+wait p50 3.2 / p99 12.3 ms (the GPU low-power pattern Step 0 saw on the host at 60 fps), NVGPU_PRESENT p50 0.21 ms, CPU 0.49 ms/frame, FRAME_DONE→present p50 3.4 ms; 599 FRAME_DONE, 598 RELEASE, 597 PRESENTED events, 0 stalls. Only 2 of the 3 buffers were needed.
- **CRC check, paced by dlp-check:** 60/60 at 500/512/1920 (QEMU) and 60/60 on nesbox. dlp-check releases at once, so the presenter reuses buffer 0 each frame; the ring is exercised by the viewer run.
- **No viewer:** 120 frames at 60.5 fps, all unpaced, 0 stalls.
- **Viewer killed mid-run** (`KILL_AFTER=8`): 332 paced frames, then 2 VIEWER_GONE events (RELEASE + FRAME_DONE) and 568 unpaced frames; 900 frames at 60.1 fps, 0 stalls.
- Tests: protocol 16 pass; backend binary 4 pass; `device` 188 pass with the same 3 pre-existing failures.
- Not tested yet: a viewer reconnecting mid-run (the VIEWER bit should switch the guest back to paced mode).

## Exp 4 Step 0: NVIDIA GBM on the guest's `nvidia-drm` device, no KMS yet (2026-12-20) — PASSED
Tools: `tools/gbmprobe/gbmprobe.c` (what a GBM compositor does up to the atomic commit: `gbm_create_device` → EGL on the GBM platform → GBM window surface → GLES2 draw → `eglSwapBuffers` → `gbm_surface_lock_front_buffer` → `NVGPU_PRESENT` of the bo on the same fd, paced by the viewer's events), `scripts/exp4-build.sh` (module from the patched tree, gbmprobe, rootfs `build/exp4/rootfs.ext4`), `scripts/exp4-guest-init.sh`, `scripts/exp4-qemu-run.sh` (QEMU as in Exp 3; `VIEWER=1|check|none`). The guest needs `GBM_BACKENDS_PATH` and `__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS` pointing at the staged NVIDIA GBM/EGL-GBM files.
- **NVIDIA's GBM backend accepts the guest's card node** (and the render node): backend `nvidia`, XR24/AR24 scanout|rendering supported, `gbm_bo_create(SCANOUT|RENDERING)` and GBM surfaces with and without explicit modifiers give block-linear `0x0300000000606014`, stride 7680 at 1080p, 2048 at width 500. NVIDIA EGL initialises on the GBM platform, renders on the RTX 4070 (GLES 3.2), and reports its device as `/dev/dri/card0` + `renderD128`. So the largest Exp 4 risk is retired: KMS goes on this same device.
- **No native fence sync in the guest:** `EGL_ANDROID_native_fence_sync` is missing (present on the host), because the guest reports `supports_sync_fd`/`supports_semsurf` = 0. `EGL_KHR_fence_sync`/`wait_sync` work (CPU wait). Compositors will get no in-fence from EGL; that is the open sync question for Step 3.
- **CRC, guest GBM bo → host:** 60/60 at 500x400 (card node, with and without modifiers), 20/20 at 1920x1080. The bo's handle, stride, offset and modifier describe the host buffer exactly.
- **Viewer-paced, 1080p, panel 60 Hz, 2×600 frames:** 60.0 fps in the guest, viewer 1200/1200 presented, 0 discarded, 0 replaced, recv→commit p50 0.012 ms, 4.17 drops per 1000 (unlocked clocks; one 267 ms gap is the restart between the two cases). GBM rotates 3 bos; 3 exports per run.
- Side note: libdrm's `drmIsKMS` probe hits `MODE_GETRESOURCES` (0xa0), which the core refuses on a non-KMS device (-EOPNOTSUPP on card0, -EACCES on the render node), logged by the driver's core-ioctl warning.

## Exp 4 Steps 1–3: virtual KMS on the guest's `nvidia-drm` device, kmscube and Weston (2026-12-20) — spike PASSED
Driver (in `upstream/virtio-nvgpu/driver/virtio_gpu_nv.c`, to become `patches/virtio-nvgpu/0006-desklab-kms.patch`): the same DRM device gains `DRIVER_MODESET | DRIVER_ATOMIC` (module parameter `kms=0` restores the render-only driver) with one virtual connector (always connected, `drm_add_modes_noedid` up to 4K, preferred 1920x1080 by `kms_width`/`kms_height`), one encoder, one CRTC and one primary plane (XR24/AR24/XB24/AB24). Atomic helpers throughout; framebuffers from `drm_gem_fb_create` over the GEM proxies; the plane accepts only our own single-plane proxies. `NVGPU_PRESENT`'s body became `nvgpu_present_send()`, shared by the ioctl and the page-flip.
- **IN_FORMATS** is nvidia-drm's own list computed from the host's GET_DEV_INFO (page kind 6, generation 2, sector layout 1 → `0x0300000000606010–15`), **without LINEAR**: kmscube's default linear surface made NVIDIA GBM blit into a linear bo, and Mutter on the host refused that dma-buf ("Could not bind the given EGLImage to a CoglTexture2D"), a fatal Wayland protocol error that took the viewer down. Nothing in this path can render to or show linear, so it isn't offered.
- **Flip = present.** The CRTC's `atomic_flush` presents the new primary framebuffer (stride/offset/modifier from the fb) and takes the flip event that `drm_atomic_helper_commit` always attaches. The event is held until the viewer has sent a FRAME_DONE since this present *and* RELEASEd the previous framebuffer, so the next commit (which waits on it) is paced by the host display, and a compositor never renders into a buffer the host still reads. The driver holds a framebuffer reference per buffer until its RELEASE (dropped in a work item, since the release arrives in the event-queue callback). A same-fb commit completes at once. No viewer: a timer on a fixed refresh grid completes flips (the first version restarted the timer from each flush and ran at 45–55 fps). A 100 ms watchdog (`kms_watchdog_ms`) completes a flip the host never answers; VIEWER_GONE completes it at once. The commit tail is the default one without fake vblank, waiting for flip-done before cleaning up planes. The in-fence (`IN_FENCE_FD`) is already waited on by `drm_atomic_helper_commit`. No vblank counters/timestamps yet (flip events carry the guest send time, seq 0, like virtio-gpu).
- Bug found on the way: `drm_atomic_helper_commit_planes` calls the plane's `atomic_update` unconditionally (NULL-pointer oops in the first kmscube run); an empty one is enough, since the present lives in the CRTC flush.
- Guest image: `scripts/fetch-debs.py` resolves Ubuntu packages and dependencies from the archive indexes (no apt, no root), unpacked into a tree that `exp1-build-rootfs.sh` merges (`EXTRA_TREE`): drm-info, libdrm-tests, kmscube, weston, seatd (199 packages, Mesa drivers and systemd excluded). `exp4-build.sh update` now runs `e2fsck -fy` before its debugfs writes: a guest killed mid-run leaves the journal dirty, and the guest's replay then corrupted the updated init script.
- `dlp-check` gained `DUMP=dir DUMP_EVERY=N`: every Nth frame's readback (detiled by Vulkan) as a PPM.

Results (QEMU, 1080p, panel 60 Hz, unlocked clocks):
- **drm_info/modetest:** the pipe enumerates as designed; DUMB_BUFFER 0, ADDFB2_MODIFIERS 1, atomic supported.
- **kmscube, legacy page-flips** (`-m 0x0300000000606014`): 59.8 fps in the guest; viewer 601/601 presented, 0 discarded, 0 replaced, 3.33 drops per 1000, recv→commit p50 0.011 ms; 3 exports. **Atomic kmscube refuses to run** without `eglDupNativeFenceFDANDROID` (the expected sync gap).
- **Weston 14** (`--backend=drm`, seatd, `--continue-without-input`, desktop shell) with `weston-simple-egl` inside: Weston reports atomic modesetting, GBM modifiers, the NVIDIA GL renderer, and *"Disabling render GPU timeline and explicit synchronization due to missing EGL_ANDROID_native_fence_sync"*. Guest: 1000 flips = 997 presents + 2 same-fb + the modeset; **all 997 completed by host events** (timer 0, watchdog 0), present errors 0, **cpu-mapped scanout 0** (no scanout buffer ever placed in the window: zero copy); events frame_done 997, release 996, presented 995. Viewer (30 s): 1741/1741 presented, 0 discarded, 0 replaced, 55.4 fps over the run including a 1.27 s idle gap before the client starts (Weston repaints only on damage), 27.6 drops per 1000, recv→commit p50 0.014 ms, submit→presented p50 29.5 ms. Picture: `build/exp4/shots/s3-weston/seq-000300.png` (panel, wallpaper, clock, simple-egl's triangle).
- Observations for later, not yet explained: Weston's drop rate (27.6 per 1000) is well above kmscube's (3.3). Candidates: holding flip-done until RELEASE adds about a refresh to Weston's repaint loop; flip timestamps are guest send times with no vblank counter; unlocked clocks. Measure in Exp 6, don't tune now.
- Not done in the spike (as planned): cursor plane, dumb buffers, mode from the viewer's window size and hotplug, vblank timestamps, explicit sync. The viewer still dies on any failed dma-buf import (it uses `create_immed`); it should use the non-fatal `create` + `failed` path.

## Exp 4: COSMIC on the virtual KMS, and whether it needs sync (2026-12-20) — COSMIC runs; native fences NOT needed
Question: does COSMIC need native fences (`EGL_ANDROID_native_fence_sync` / sync_file / syncobj) in the guest, which the stack does not have? Answer: no, not for correct frames and not for 60 fps. Nothing was implemented on the sync side.

Getting cosmic-comp (Pop!_OS `cosmic-comp 0.1~1797510484`, standalone with seatd) to start:
- It failed with "Failed to add device /dev/dri/card0: Failed to initialize graphics context for device". The package is built with `tracing`'s `max_level_info`, so `RUST_LOG=debug` prints nothing more. `tools/smithayprobe` (Rust, smithay at cosmic-comp's pinned rev `f978275`) repeats cosmic-comp's `init_egl` step by step and prints the full error: `EGLDevice::device_for_display` needs `EGL_EXT_device_query` in the *client* extensions. NVIDIA's EGL in the guest lists only `EGL_EXT_device_base` there; on the host, GLVND's list also comes from Mesa's vendor. Fix: the guest image now carries Mesa's EGL vendor (`libegl-mesa0`, `mesa-libgallium`, LLVM, the `libdrm-*` helpers), listed after NVIDIA's (`__EGL_VENDOR_LIBRARY_DIRS`), as on any real desktop. NVIDIA stays the vendor for every display; the EGL device resolves to `renderD128`, hardware.
- Then cosmic-comp runs: GLES renderer on the RTX 4070, scans out **AB24** (it prefers AR30/AB30, which the plane doesn't offer), 2 scanout buffers, no flip errors. Harmless warnings: no EDID property; "failed to create signaled syncobj" (EOPNOTSUPP: no `DRIVER_SYNCOBJ`); "Failed to restore previous state: EINVAL" when smithay probes the device. Picture: `build/exp4/shots/c11-cosmic/seq-000300.png` (vkcube in a COSMIC window with server-side decorations, cursor).
- dlp-check now reads AB24/XB24 (it only knew XR24/AR24).
- Clients: `weston-simple-egl` and `vkcube --wsi wayland` run. `cosmic-term` panics in `iced_winit` ("`async fn` resumed after completion"), not looked into yet.

How frames stay correct without native fences:
- **NVIDIA's EGL waits on the CPU in `eglSwapBuffers`** when the device has no sync-file support. Measured with gbmprobe `LOAD=20000` (about 65 ms of GPU work per frame): `eglSwapBuffers` takes 65–100 ms, `gbm_surface_lock_front_buffer` under 1 ms. wlsync on Wayland (egl-wayland): swap average 102 ms when the viewer paces at 10 Hz, 16.7 ms at 60 Hz. So a buffer leaves the client, or the compositor's GBM surface, only after its rendering has finished.
- cosmic-comp (smithay) also CPU-waits on its own render fence before the commit, since the plane has no `IN_FENCE_FD` (`needs_sync()`), and offers clients no `wp_linux_drm_syncobj` (no syncobj eventfd).
- The cost is no CPU/GPU overlap within a client's own frame. Throughput isn't hurt at desktop loads (below).

Tests (QEMU, 1080p):
- New: `tools/wlsync` (Wayland EGL client, maximized or fullscreen; each frame runs a slow shader over the whole window and ends in one colour encoding the frame counter) and `dlp-check SEQ=1` (on every scanned-out frame, samples an 8×8 grid in the middle: a half-drawn window shows as mixed samples, a stale buffer as the counter going back).
- **wlsync under cosmic-comp, read back by dlp-check: SEQ PASS in all 6 runs**, 0 mixed, 0 went back: ITER 400 (584 frames), 2000 (516), 20000 (~65 ms GPU, 233), and fullscreen at 2000 (532) and 20000 (236). Every client frame reached the scanout (advanced 510/510 etc., one repeat in total).
- **Throughput without a viewer** (guest's 60 Hz flip timer): wlsync 59.8 fps at ITER 0 and 400, **59.6 fps at ITER 4000 (~13 ms of GPU per frame)**.
- Control, gbmprobe straight to `NVGPU_PRESENT` with `SYNC=none` vs `SYNC=wait` at LOAD 20000: both SEQ PASS at the same 11.5 fps, because the swap already waits. So the GBM/EGL paths give no way to hand over an unfinished buffer, and the SEQ check was never seen failing. It is checked by construction only.
- Fullscreen wlsync was still composited (only cosmic-comp's 2 buffers exported): **direct scanout of client buffers doesn't happen yet**. If it is enabled later, rerun SEQ: smithay then relies on the client buffer's implicit fences, which our dma-bufs don't carry.
- Not covered: Vulkan clients with SEQ (vkcube looks right in 3 dumps; NVIDIA's Vulkan WSI is closed and wasn't timed). Real-viewer frame rates: the host screen was locked and blanked (`org.gnome.ScreenSaver` active, Mutter PowerSaveMode 3), so Mutter sent the viewer no frame callbacks, and the guest ran on its 100 ms watchdog (about 10 fps; 0 presented, all replaced). That is the designed fallback, not a COSMIC problem. Rerun with the screen on.

When native fences would still matter: atomic kmscube refuses to run without them; Weston disables explicit sync; and GPU-heavy clients lose CPU/GPU overlap. Forwarding NVIDIA's fence ioctls (sync_file backed by a host fence, `supports_sync_fd`) remains the route if a desktop needs it, but COSMIC doesn't.

## Exp 3 rest: the stock Pop!_OS COSMIC install on virtio-nvgpu (2026-12-20) — in progress
Disk: `build/disks/cosmic-nvgpu.qcow2`, a qcow2 overlay on the Exp 0 install (`cosmic.qcow2` stays untouched for the Exp 6 controls). Guest: Pop!_OS 26.04, kernel `7.2.15-76070215-generic`. The user enabled passwordless sudo in the overlay (`/etc/sudoers.d/90-desklab`).
- **The Pop!_OS NVIDIA install carries NVIDIA's own driver (595.104.02, `nvidia-driver-595` + `nvidia-dkms-595`).** Under virtio-nvgpu it can't stay: nvidia.ko would take char major 195 (`/dev/nvidiactl`) from virtio_gpu_nv, and the host driver (595.112.07) refuses userspace from another release. The guest tools remove those 21 packages (an `apt-get -s` dry run removed nothing else) and keep the version-independent `libnvidia-egl-wayland1` and `nvidia-settings`.
- **Guest tools v0** (`scripts/guest-tools-install.sh` on the host, `scripts/guest-tools-guest.sh` as root in the guest; 1 min 20 s): modprobe.d blocks nvidia*, nouveau and spi_virtio; `virtio_gpu_nv` (patches 0001–0006) installed by DKMS for the guest kernel (`virtio-gpu-nv/0.1`, rebuilt on kernel updates; build-essential, dkms and headers were already on the Pop install); the host's staged userspace in `/opt/desklab/nvidia`, registered in the standard places (`ld.so.conf.d/00-desklab-nvidia.conf`, `/etc/glvnd/egl_vendor.d`, `/etc/vulkan/icd.d` + implicit layer, `/etc/egl/egl_external_platform.d` from the host, the GBM backend symlink in `/usr/lib/x86_64-linux-gnu/gbm`). No environment variables are needed: Mesa's EGL vendor is already on the system (the `EGL_EXT_device_query` fix from the Exp 4 rootfs comes for free).
- **Virtio device id 45 collides with virtio-spi.** The virtio spec and Linux (`VIRTIO_ID_SPI`) assign 45 to SPI; Pop's kernel ships `spi_virtio` as a module, which bound the device first (the minimal kernel had no SPI). The guest tools block spi_virtio. Product consequence: virtio-nvgpu needs an id the spec doesn't assign, or a vendor-specific transport, before it can ship to stock kernels (libkrun picked 45).
- Unbinding spi_virtio and binding virtio-gpu-nv on the live device hung the bind (the probe waits on a backend that doesn't answer after the device reset), and QEMU's main thread then deadlocked with the backend on `quit`. A clean boot works. Device reset after first use isn't handled; not needed now.
- Launcher `scripts/cosmic-nvgpu-run.sh`: UEFI (per-disk OVMF vars), QEMU 11 `honor-guest-pat=on`, memfd `share=on`, the backend + present socket, `-vga none` (the virtual KMS output is the only screen; `VGA=1` adds virtio-vga in a GTK window), virtio keyboard + tablet, SSH, QMP, serial console (`console=ttyS0` added with kernelstub).

Results (QEMU, unlocked clocks):
- Boot: `virtio_gpu_nv` binds by its virtio alias (no initramfs or modules-load entry needed): `/dev/nvidia0`, `nvidiactl`, `nvidia-modeset` (0666), `card0` + `renderD128`, the desklab KMS output at 1920x1080. cosmic-greeter starts on it under logind (no seatd), and the viewer imports its two AB24 block-linear scanout buffers.
- `vulkaninfo`: NVIDIA GeForce RTX 4070 Laptop GPU, driver 595.112.7 (llvmpipe listed second). `eglinfo -B`: NVIDIA vendor and renderer on the GBM, Wayland, X11, surfaceless and device platforms.
- `offscreen-draw`: **5/5 PASS** in the stock guest.
- Benign kernel log: logind's SET_MASTER/DROP_MASTER on card0 answered locally with -EACCES (cosmic-comp runs anyway); syncobj ioctls -EOPNOTSUPP (no `DRIVER_SYNCOBJ`, as in Exp 4).
- Still to run: the Step 1 CRC check (needs `dlp-check` as the consumer in place of the viewer), login and session through forwarded input.

Viewer changes (`viewer/src/input.rs`, `main.rs`): `--qmp SOCK` forwards wl_keyboard/wl_pointer as QMP `input-send-event` (keys as qnum, absolute pointer scaled over the shown buffer, buttons, wheel; one command per wl_pointer.frame), hides the host cursor over the window, inhibits host shortcuts while focused (a Right Ctrl tap toggles). Imports use `create` + roundtrip instead of `create_immed`: a refused buffer is logged and its frames are handed straight back (PRESENTED discarded + RELEASE + FRAME_DONE), so the guest doesn't stall.

### First session through the viewer (user, 2026-12-20)
Login, panel, dock and apps work through forwarded input (2036 QMP input commands in one viewer run). The user reported three things:
1. **Viewer crash on window resize:** `guard.read()` returned WouldBlock (the Wayland socket woke poll with no complete message for the queue), which the viewer treated as fatal. Fixed: WouldBlock is ignored. The VM survived; a new viewer attaches to the running backend (the guest reconnect path works).
2. **Flicker with Chrome:** the guest's scanout is clean. `dlp-check DUMP` (57 consecutive frames across a Chrome launch) shows no window or decoration toggling. cosmic-comp logs "Failed to render texture ... import for wrong devices" 13 times in 5 min, for single client buffers (including Chrome's compressed `0x0300000000e08014`). But `tools/dmabufimport` (GBM alloc per advertised modifier, EGL import + readback in the same process, in another process, and after the producer freed its buffer) passes 144/144 in the guest, compressed modifiers included, so EGL import itself is fine; those rare log lines aren't the flicker. Leading cause, on the host side: under implicit sync, Mutter's wl_buffer.release can come before its GPU composite has finished reading, and the guest's rendering isn't ordered by dma-buf fences, so cosmic-comp (2 scanout buffers) can draw into a buffer Mutter is still reading, most visibly under GPU load. Fix: the viewer uses **explicit sync** (`wp_linux_drm_syncobj_v1`, `viewer/src/sync.rs`): an acquire point signalled at once, a release point per buffer on its own timeline, watched with `DRM_IOCTL_SYNCOBJ_EVENTFD`; RELEASE goes to the guest only when Mutter signals it. Guest flips: last 1000 all done by host events, watchdog 0. vkcube 12 s: 56.1 fps (sync) vs 56.8 fps (`DLP_NO_SYNCOBJ=1`), recv→presented p50 22.3 vs 28.3 ms, p99 44.6 vs 32.6 ms, drops 27 vs 9 per 1000 (single short runs, unlocked clocks; Exp 6 measures). Waiting for the user's recheck of the flicker.
3. **Pointer feels delayed:** expected with the current design. The cursor is part of the guest's composited frame, so pointer-to-photon = QMP → guest compositor frame (≈1 refresh) → present → Mutter's queue (recv→presented p50 22–28 ms). Fix: a KMS cursor plane forwarded to the viewer as its wl_pointer cursor image, so the host draws the pointer at host latency (what SPICE/virtio-gpu do). Planned as the next Exp 4 item.

### Latency in the COSMIC session (user: typing in Chrome and tab switches lag, 2026-12-20)
- Chrome is fully accelerated (CDP `SystemInfo.getInfo` from a second Chrome instance): ANGLE on OpenGL ES, RTX 4070, 595.112.07, GPU compositing and raster on, Vulkan off; no `EGL_ANDROID_native_fence_sync` in its EGL list. The guest isn't CPU-bound (load 0.4 on 8 vCPUs, Chrome GPU process ~4%). So the lag is pipeline latency, not slow rendering.
- `tools/wlsync` now reports commit→presented from the guest compositor's wp_presentation feedback, and `GAP_MS` gives sporadic updates like typing. In the COSMIC session (panel 60 Hz): continuous p50 25 ms, p95 30 ms; sporadic (one frame per 200 ms) p50 31–36 ms, p95 55–60 ms. On bare metal this stage is about one refresh. The guest's "presented" is the flip event, which we complete on the viewer's FRAME_DONE plus the host's RELEASE of the previous buffer, i.e. around the time Mutter latches the frame; the host's own queue (recv→presented p50 22 ms) partly overlaps it. Explicit sync in the viewer doesn't change these numbers (implicit: 25.1 / 34.0 ms; explicit: 25.0 / 36.4 ms).
- What a keypress waits for, in order: QMP → guest evdev → Chrome renders on its next frame callback (Chrome's own pipeline, 1–2 frames) → cosmic-comp schedules a repaint (its frame clock, driven by our flip events, which carry the guest send time and no vblank sequence) → flip → viewer → Mutter (≈1.5 refreshes). Every refresh-bound step costs 16.7 ms at 60 Hz.
- Candidates, cheapest first: (1) run at the panel's 120 Hz (the panel was set to 60 Hz for the Exp 6 gate; the guest's KMS mode list has only 60 Hz modes, so add a mode at the viewer's refresh), which halves every refresh-bound wait; (2) a cursor plane shown as the host's pointer (pointer at host latency); (3) real vblank timestamps and sequence in the flip events (host presented time on the guest clock), so cosmic-comp's frame clock schedules repaints right after a vblank instead of guessing.

### Chrome flickers on input and tab switches; Firefox doesn't (2026-12-21) — cause: no native fences in the guest
- Reproduced without a person: `tools/seqpage`-style capture with Chrome's DevTools protocol (a second Chrome, temp profile, `--remote-debugging-port`) switching between a red and a blue tab every 400 ms while `dlp-check DUMP_EVERY=1` keeps every scanned-out frame. After a switch the content goes back and forth between the old and the new tab for a few frames (B R B R). Unchanged Chrome: 18 back-and-forths in 89 frames; `--disable-gpu-compositing` (shm buffers, no GPU work to race): 2 in 90. (`--ozone-platform=x11` didn't start in this session.)
- Steady GPU animation passes: a fullscreen WebGL page with a slow shader ending in the frame counter colour (`tools/seqpage/seq.html`, `scripts/seq-browser.sh`) gives `dlp-check SEQ=1` PASS, 600 frames, 0 back, 0 mixed. The race shows at transitions, when Chrome hands over a buffer right after starting new work in it.
- Why Chrome and not Firefox: Firefox presents with `eglSwapBuffers`, and NVIDIA's EGL CPU-waits there when the device has no sync files (Exp 4). Chrome's Ozone/Wayland path renders into its own GBM dma-bufs and attaches them itself; it needs `EGL_ANDROID_native_fence_sync` (absent in the guest: `supports_sync_fd`/`supports_semsurf` = 0) to pass or wait on an acquire fence, and our dma-bufs carry no implicit fences for cosmic-comp to wait on. So cosmic-comp can sample a Chrome buffer before Chrome's GPU work is done.
- Consequence for the plan: "COSMIC doesn't need native fences" holds for COSMIC itself and EGL/Vulkan-WSI clients, not for Chromium-based apps (Chrome, Electron: VS Code, Slack, Discord). Fence forwarding moves up: forward NVIDIA's sync-file/semaphore-surface fence ioctls (guest `dma_fence` exported as `sync_file`, signalled when the backend's host fence signals), so the guest reports `supports_sync_fd` and NVIDIA EGL exposes native fence sync. Interim workaround: Chrome with `--disable-gpu-compositing`.
- Other findings in the same session: cosmic-comp logged "Failed to render texture ... import for wrong devices" 35 times in ~45 min (various client buffers, Chrome's compressed `0x0300000000e08014` among them; the import error itself is logged by smithay only at debug level). `tools/dmabufimport` can't reproduce an import failure (144/144), so the cause is still open. The backend logged `event_vq full` bursts (up to 324 deferred events) during browser use: events to the guest queue up and are retried every 1 ms, which can delay GPU completions.

## Exp 4: fence forwarding (2026-12-21) — Chrome's tab-switch flicker gone
Patch `patches/virtio-nvgpu/0007-desklab-fences.patch` (after 0001–0006; a clean apply reproduces the tree). The host (Ada, 595.112.07) reports `supports_semsurf` and `supports_sync_fd`; NVIDIA's userspace then uses only the four semaphore-surface ioctls (0x54–0x57), never PRIME_FENCE (0x45/0x46).
- **Guest driver:** GET_DEV_INFO passes the host's two fence bits through (module parameter `fences`, default 1; 0 restores the old behaviour). SEMSURF_FENCE_CTX_CREATE goes through the existing nested GEM forwarder; its NVKMS block names the RM client and semaphore surface by handle, which mean the same on both sides, so there is no fd to swap. The proxy is typed as a fence context with its own `dma_fence` context (one per host context, as on the host). FENCE_CREATE and ATTACH make a guest `dma_fence` (seqno = wait value) and send `MsgType::Fence` CREATE with an id the guest chose and entered in its table first, so a signal can't overtake the reply. CREATE returns it as a `sync_file`; ATTACH adds it to the proxy's `dma_resv`, which its dma-buf shares, so dma-buf poll and KMS prepare_fb see it. FENCE_WAIT on a fence the host still has passes the host's own fence; anything else is waited on in the guest (dma_fence callback → worker), then the host waits on a stub. Device removal fails pending fences with -ENODEV. `DRIVER_SYNCOBJ | DRIVER_SYNCOBJ_TIMELINE` are on (core code over our `dma_fence`s; parameter `syncobj`). Counters: `/sys/module/virtio_gpu_nv/parameters/fence_stats`.
- **Backend:** `device/src/fence.rs`. CREATE calls the host's SEMSURF_FENCE_CREATE on the owner's render-node file and keeps the sync_file. If it has already signalled, the reply says so and nothing is watched. Otherwise the `nvgpu-fences` thread polls it and sends `FenceSignal` (up to 8 ids + sync_file status per event-queue message). WAIT uses the pending sync_file or a stub (a syncobj created signalled, exported as a sync_file, cached). Host fences time out by themselves (≤5 s, error status), so the table can't grow without bound. Raw 0x45/0x46/0x55–0x57 ioctls are refused, since a raw FENCE_CREATE would leave a host fd in the backend.
- Tests: protocol 16, device 190 (+2 fence) with the same 3 pre-existing failures, backend binary 4.

Results (QEMU, unlocked clocks):
- **Minimal image** (`CASES=fences`): `EGL_ANDROID_native_fence_sync` now present in the guest. `tools/fenceprobe` PASS: flush → sync_file readable p50 7.3 ms vs glFinish 6.9 ms on the same load (host: 7.1 vs 6.9); host-side wait then draw p50 13.9 ms (host 14.0); 0 bad status, 0 timeouts. offscreen-draw 5/5 with semsurf on (Vulkan makes a fence context at device creation). **Atomic kmscube now runs** (59.9 fps; it refused before); its KMS out-fences exercise the guest-side wait path (299 waits). NVIDIA gives every fence of a process one fence context, so merged sync_files collapse to one fence and don't test that path.
- **Weston 14:** reports `explicit sync: yes` and no longer disables the render GPU timeline. 993 flips, about 4 fences per frame, 0 errors.
- **cosmic-comp + wlsync, `dlp-check SEQ=1`:** PASS with fences only (ITER 2000: 600 frames, 0 back, 0 mixed; ITER 20000: 362, 0/0) and with syncobjs too (same). Frame rates unchanged.
- **Stock Pop!_OS COSMIC session:** guest tools rebuilt with 0007 (DKMS). Greeter, login and session run with fences (5511 made, 0 errors, no `event_vq full`).
  - `scripts/tabs-chrome.sh` (new: red and blue tabs switched every 400 ms through Chrome's DevTools HTTP endpoint; `dlp-check CENTRE=1` prints every frame's centre colour and time): **0 back-and-forths** in two runs (42 switches → 41 colour changes, one clean change per switch).
  - The same classifier on the pre-fence capture (`build/exp4/shots/tabs-base`) shows the bug: 37 colour changes in 81 frames, e.g. `R1 B1 R2 B4 R1 B2`.
  - Chrome WebGL `SEQ=1`: PASS (600 frames, 0 back, 0 mixed); 59.2 fps through the viewer.
  - Firefox WebGL `SEQ=1`: PASS (600, 0/0) once Firefox is started before dlp-check. `seq-browser.sh firefox` saw no window because the fresh profile isn't up before the frames run out.
- **A/B control is not clean yet.** `tools/nofence` (LD_PRELOAD, hides the two fence bits from one process) works on eglinfo. But Chrome under it, with cosmic-comp keeping fences and syncobjs, froze on its first tab (0 changes in 42 switches) instead of flickering: probably the compositor offering explicit sync to a client that can't make fences. That mix can't occur in practice, since every NVIDIA client gets fences. A clean control needs a guest booted with `fences=0` (one login).
- New open item, not caused by fences: Firefox's WebGL page runs at 20–30 fps through the viewer (p95 interval 73–100 ms) while Chrome holds 59. The same with and without fences (nofence 20.3/22.9 fps, fences 22.5/23.5 fps).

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
- This did not carry over to NixOS, whose egl-wayland2 1.0.2 paces by the reported refresh (see Exp 7), until task 8 below.
- Fences: 63273 made, 0 errors. No `event_vq full`, no "no free hold slot".
- **Flickering stripe at the top of the window: a `wlsync` bug, fixed.** It never resized its buffer after Hyprland's second configure, so in a tiled window the top 86 rows (1080 − 994) were never drawn. Before the fix 90 of 90 scanned-out frames had it, after it 0 of 90. Chromium on the same desktop: 0 of 90 frames with a change in its top 140 rows. Fullscreen runs (`desk-latency.sh`, `seq-wlsync.sh`) were not affected.

## Exp 4 task 8: real refresh timing (2026-12-23) — PASSED
Patch `patches/virtio-nvgpu/0008-desklab-refresh-timing.patch` (driver, backend, protocol), plus the viewer and `dlp.h`.
- **Refresh:** a new dlp message, OUTPUT, carries the viewer's output refresh to the backend, which sends it on as a present event (kind 4). The connector offers the preferred size at that refresh and prefers it; a change is a hotplug event. Before the first frame the viewer names its fastest output, and presentation feedback corrects that. Hyprland and niri pick 1920x1080@120 on their own.
- **Flip times:** each flip event names the host vblank before the flip completed, on the guest's clock, with a sequence that counts refreshes. The clock offset is the least (arrival − host time) of recent FRAME_DONEs. The grid comes from PRESENTED and is extrapolated for up to 5 s.
  - This is not the frame's own presentation time, which the plan asked for. A flip completes about two refreshes before its frame is on the panel, so that time isn't known yet, and waiting for it would leave one frame in flight. The error is a near-constant latency.
- Module parameters: `kms_hz` (fixed refresh), `kms_host_vblank=0` (old behaviour), `kms_lag` (below).

`desk-latency.sh`, external 4K monitor at 120 Hz, 1080p guest, unlocked clocks, ITER 1 / 400:

| Guest | Before, client fps | After, client fps | After, on the panel (ITER 400) | Sporadic p50 / p95 |
|---|---|---|---|---|
| NixOS, Hyprland | 46 / 46 | 110 / 112 | 117 fps, 22 late of 920 | 3.4 / 16.9 ms (was 8.7 / 24.8) |
| NixOS, niri + Noctalia | 60 | 119 / 120 | 119.8 fps, 2 late of 939 | 1.5 / 9.9 ms (was 5.1 / 16.2) |
| Arch, Hyprland + Waybar | 114 / 109–114 | – / 115 | 4 late of 973 | 3.0 / 16.4 ms (was 6.9 / 46.4) |

The "was" values and niri's 60 are from Exp 7, on the laptop panel at 120 Hz.
- niri's "running faster than expected" messages are gone.
- **Arch with DMS**, new times on and off in turn (`shell-fps.sh`, two runs each): the same with the shell idle (119.5–119.7 fps); with panels animating 119.4 and 117.7 fps on, 115.6 and 113.6 off.
- **What is left on Hyprland:** 2–4 % of frames are a refresh late. egl-wayland2 1.0.2 asks for each frame to be held until 0.5 ms before the vblank after the last one (its comment says 5 ms), and Hyprland then has little time left before the host's deadline. On the same guest the older egl-wayland, which has no commit timing, gets 119.7–120.0 fps.
  - `kms_lag=1` or `2` names an earlier vblank, which ends the hold: 117–120 fps on the panel. But frames then read as presented before they were committed (p50 −1.9 ms at 1, −5 to −10 ms at 2), so the default is 0.
  - Tried and dropped: shifting the grid by a fixed amount, or following the completions. Neither beat the variation between runs.
  - The 120 Hz mode without the new times: 90–92 fps.
- **Checks:** SEQ passes on NixOS with Hyprland and niri (600 and 250 frames each). Chromium tab switches on Hyprland: 0 back-and-forths (58 switches). No `event_vq full`, no kernel warnings, no "no free hold slot". Fence errors: 3 of 14408 on NixOS, in the boot that ran the tests that kill their client; 0 of 25083 on Arch.
- **Refresh change while running**, with a stand-in viewer reporting 60 Hz: the connector's mode went 120 → 60 → 120 Hz with a hotplug event each time. Hyprland kept its old mode list; it doesn't re-read modes on a connected output.
- The backend's unit tests: 190 pass, 3 fail, the same 3 as before the change (GPU mapping: "no SHM offset").
- Not run: COSMIC, a real change of the monitor's refresh, guest reboot.

## Exp 3 task 1: CRC check in the stock guest (2026-12-23) — PASSED
Guest: `cosmic-nvgpu.qcow2` (Pop!_OS 26.04, kernel 7.2.15-76070215), guest tools reinstalled with 0008 (36 s, DKMS). Snapshot `before-0008` in the qcow2 is the state before that.
- **180/180 frames identical**, 60 each at 500x400, 512x400 and 1920x1080 (modifier `0x0300000000606014`, strides 2048/2048/7680), and all 180 CRCs differ from each other. NVGPU_PRESENT round trip p50 0.22–0.27 ms, max 0.76 ms. Logs: `build/run/cosmic-nvgpu/logs/task1.*`.
- How: `cosmic-greeter` stopped so that only the test presents, `dlp-check` in place of the viewer, the host-built `presenter` in the guest (`FPS=30 CHECK=1`, `SEQ0` from 1000000).
- Over SSH the user has no access to the render node (a desktop login gets it through its seat). NVIDIA's Vulkan then lists the GPU but refuses the device with `VK_ERROR_EXTENSION_NOT_PRESENT`. The presenter ran as the user with the `render` group.
- COSMIC stores a mode per output (`~/.local/state/cosmic-comp/outputs.ron`). The user's session has 60 Hz stored from before 0008, so it won't take the 120 Hz mode by itself.
- **No login screen** (2026-12-23, set on this disk, after the snapshot): `[initial_session]` in `/etc/greetd/cosmic-greeter.toml` starts `start-cosmic` as `user` at boot (original: `cosmic-greeter.toml.before-autologin`). COSMIC's idle screen-off, which also locks, and its idle suspend are set to `None` in `~/.config/cosmic/com.system76.CosmicIdle/v1/`. Logging out still shows the login screen. The login keyring stays locked, because no password is typed.

## Open: the VM stops when the host has been idle (2026-12-23)
The Arch guest was found paused by QEMU at 18:03:30: `error: kvm run failed Bad address`, state `internal-error`, about two minutes after the last test. QEMU refuses to continue from that state, so the VM is lost. Log: `build/run/arch-dms/logs/t8arch2.qemu.log`. No earlier run's log has the error.
- Seven CPUs were idle. The eighth was in a user program, reading offsets 0x80 and 0x84 of a mapping (high, low, high: a 64-bit GPU timer), so in GPU memory placed in the window. No guest kernel code was running, so patch 0008 isn't suspected.
- Likely cause, from the code and the timing, not reproduced: both of the host's screens are on the NVIDIA GPU, GNOME blanks after 5 idle minutes, and runtime D3 is enabled (53 minutes suspended since boot). On suspend the driver revokes its mappings. Its fault handler (`nvidia_fault`) then only schedules the wake-up and returns `VM_FAULT_NOPAGE`; KVM's `hva_to_pfn_remapped` looks once more, finds nothing and returns `-EFAULT`; QEMU stops the VM.
- **One attempt to reproduce it, inconclusive** (2026-12-23). A COSMIC guest (0008 module, throwaway overlay) was started at 18:29:23, and `scripts/host-blank-test.sh` was due to turn the host's screens off for 80 s about 25 s later. The monitor lost its signal, which is what the test does; the user restarted the computer before the 80 s were over (next boot 18:30:43). So it is unknown whether the host had failed or only its screen was off, and whether the GPU slept.
- The host's kernel log of that boot ends at 18:00:25, with no NVIDIA, KVM or PCIe errors. So nothing was logged when the Arch guest stopped at 18:03 either; messages from the last minutes before the restart may be missing.

## desklab 0.1, milestones 1-3: build, command, tests (2026-12-23)
- **Build:** `scripts/build.sh` from an empty copy of the repository, downloads included: sources 6 s, QEMU 42 s, everything else about 20 s. `patches/` plus the pinned revisions reproduce `upstream/` exactly; the one thing no patch had recorded was a line in QEMU's `configure` (now `qemu/0002`).
- **Start to SSH:** NixOS 6-7 s, Pop 12 s. Shutdown 1-3 s.
- **NixOS passes the pixel-exact check** too: 140/140 frames. So does Pop again.
- **A guest reboot works**, on NixOS (back in 7 s) and Pop (14 s), with correct frames afterwards. The experiment plan expected a hang here (its tasks 6 and 9). A device reset *without* a reboot has not been tried.
- **Fence A/B control (old task 4): confirmed.** Pop with `fences=0`: Chrome's old tab came back 2 times in 24 switches; with fences, 0 in 29. The heavy `wlsync` check passes either way, so the tab test is the one that catches missing fences.
- **Pressure on Pop, picture still correct:** one "no free hold slot" during the browser test, and `event_vq full` for a moment when the session starts after a reboot. Both are milestone 5.
- **Performance, NixOS with niri and Noctalia, one run, unlocked clocks:** 119.7 fps on the panel against 118.5 for the same client on the host, 2.1 late frames per 1000. Sporadic commit to presented p50/p95 1.8/39.2 ms (host 13.8/27.1). The p95 was 9.9 ms in the run for patch 0008; not explained.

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

## Fedora 45 GNOME, first run of Mutter as a guest (2026-12-23)
- **Install:** `scripts/fedora-install.sh gnome`, from the unmodified network installer. It reads its answers (`scripts/fedora.ks`) from a second disk labelled `OEMDRV`. About 7 minutes, then 1-2 minutes for the guest tools. GNOME 51 came up on the NVIDIA path at 1920x1080@120 without changes to the driver; SELinux stays enforcing, no denials seen.
- Found on the way, now in the scripts: a text-mode install boots to a console unless told otherwise; installing `dkms` upgraded `libzstd` but not `zstd`, which then refuses to run and breaks `dracut`; files copied from `/tmp` need `restorecon`.
- The guest tools now do a trial build of the driver before changing anything, on every distro, and refuse an untested host driver without `FORCE=1`. A kernel update inside the guest has not been tried yet.
- Mutter logs "Couldn't find suitable cursor plane format" and draws the pointer into the frame (milestone 6).
- **An idle desktop showed nothing to a new viewer: fixed** (patch 0009). Frames were only sent when the guest drew one, and an idle GNOME draws none; the other desktops hid it with a blinking cursor or a clock with seconds. The backend now keeps the last frame and sends it after the viewer's HELLO.
- Mutter doesn't let programs take screenshots, so `desklab shot` saves a frame on the host there.
- **"no free hold slot" on Pop: fixed** (patch 0010). When a program exited while the viewer showed its buffer, the backend kept the later RELEASE to itself; the guest's display lost one of four slots and stalled 100 ms. Per 1000 flips on Pop: 15 watchdog stalls before, 0 after.
- **GNOME often runs at half rate** (`wlsync` fullscreen, ITER=400, windowed viewer): it settles at either about 120 or about 55-60 fps, and can switch by itself. With `kms_host_vblank=0` it ran at 85-120 fps, with our host-based flip times mostly at 55. Likely cause, not proven: the flip event names the right vblank but arrives so late in the refresh that Mutter plans for the one after. Milestone 6. (A KDE install was running at the same time, so the exact numbers are rough.)

## Fedora 45 KDE, first run of KWin as a guest (2026-12-23)
- `scripts/fedora-install.sh kde` from an empty disk to a ready guest in one command. Plasma 6.8 came up at 1920x1080@120 at the first start.
- The first-run setup (`plasma-setup`) had to be skipped with `/etc/plasma-setup-done`; the login manager is `plasmalogin`, not SDDM.
- **Half rate, as on GNOME:** 150-154 frames after each viewer restart, where 300 would be the full rate.

## Fedora kernel update, and what it showed (2026-12-23)
- Tested on throwaway copies, `dnf upgrade 'kernel*'` from 7.2.11 to 7.3.10, about 1 minute:
  - normal (GNOME): DKMS built our module for the new kernel, the guest rebooted into it on the NVIDIA path, frames correct;
  - with our driver's source broken on purpose (KDE): the build failed, `/etc/kernel/install.d/99-zz-desklab.install` kept 7.2.11 as the default, and the guest rebooted into it with a working desktop.
- The first Fedora disks had pulled in half of kernel 7.3.10 through `kernel-devel`. The guest tools now install `kernel-devel-matched` for the running kernel, and a fresh install has one kernel.
- **After a guest reboot the desktop offered only 60 Hz** (patch 0011). The viewer says its refresh once, when it connects; the backend now remembers it and repeats it when the guest's driver asks for the host's proc files, which it does once per start. (A first version hung it on the relay thread's start; that thread outlives a guest reboot.) The reboot check had missed it, and now compares the mode before and after.
- **A reinstalled guest refused SSH:** the old install's host key was still in `build/run/<guest>/known_hosts`. The install scripts now remove it, and the old UEFI settings.

## desklab 0.1, milestone 5: robustness (2026-12-23)
- **A hard reset leaked the old session: fixed** (patches 0012 and QEMU 0003). QEMU's `vhost-user-base` never passed the reset on, so the backend kept the old guest's handles and memory (641 MiB and 483 handles after one reset). It now drops them: 240-380 handles at each reset, the same number every time.
- **Buffers could be reused while the host still read them: fixed** (patch 0013). The 100 ms watchdog completed a flip even when the previous buffer had not been released, and with all hold slots full the driver called every buffer free. Pace and ownership are now separate: a timer can stand in for the host's request for a frame, never for its RELEASE. Exception: after 5 s without a release the flip is forced, since the DRM core gives up at 10 s. `/sys/module/virtio_gpu_nv/parameters/kms_stats` counts it as `forced`; about 17,500 flips in the full tests had none.
  - A first version held a buffer twice when its RELEASE beat the present's reply (the host often releases within microseconds), and stalled for 5 s. The full tests caught it.
- **Hidden window or dark screen:** the compositor sends no frame callbacks then, and releases a buffer only when it gets a newer one. The viewer commits a waiting frame after 100 ms anyway, so the guest goes on at about 10 fps. Tested with `DLP_NO_CALLBACKS=1`, not yet with a really locked host.
- **Event queue:** releases and fence signals have the last eighth of it to themselves; waiting pace and timing events are merged; a guest can have 1024 fences pending.
- **Host GPU sleep: written, not tested** (QEMU 0004). QEMU runs the vCPU again for up to 10 s after "Bad address" instead of stopping the VM.
- New full checks: `hidden`, `ownership`, `hard-reset`. All four guests passed the full tests (174-218 s each, on scratch copies of their disks), before patch 0014.
- **Tests open no window on the desktop any more:** the viewer runs on a headless GNOME Shell with a virtual 120 Hz monitor (`private_screen` in `cli/checks.py`). A covered window on the real desktop gets no frames, and each new window asked about host shortcuts. The virtual monitor doesn't flag its frames as vsynced, so the viewer says so for it (`DLP_ASSUME_VSYNC`); without that the guest uses its fallback timing and results don't carry over.

## desklab 0.1, milestone 6: half rate on GNOME (2026-12-23) - cause found
- **Cause: egl-wayland2.** It starts a program's next frame only when the last one is reported as shown. A real display reports that at the vblank; here it comes some ms later, and the program misses the next refresh. Same guest and boot, only the library changed (`wlsync` fullscreen, ITER=400, private screen, 3 runs each): 71, 47 and 46 fps with egl-wayland2 1.0.1; 120.0, 120.0 and 120.0 with egl-wayland 1.1.21.
- **Worked around:** the guest tools don't register egl-wayland2 when egl-wayland is there, and the NixOS module leaves it out. A program that waits for presentation feedback by itself can still be slowed down.
- **Ruled out on the way:** GPU clocks (half rate at 1605 MHz, full rate at 210 MHz, also with a trivial client), and Mutter's own deadlines (its log shows it waking up with nothing new to draw).
- With the change, on the private screen: Pop 120.0 fps, NixOS 119.8, GNOME 118.3-119.5. The real screen agrees, see below.
- **COSMIC at 120 Hz: fixed** (patch 0014). The virtual output offered 60 Hz modes, though the host paces every mode alike, and COSMIC went back to one it had saved. Every size now has the host's refresh only.

## desklab 0.1, milestone 6: rates on the real screen (2026-12-24)
Scratch copies, 1920x1080 window on the 120 Hz desktop, `wlsync` fullscreen for 6 s, two runs each (KDE four; its last two in the resized window, 1280x720). "To screen" is from the viewer receiving a frame to the host showing it (median).

| Guest | fps | late per 1000 | to screen |
|---|---|---|---|
| Pop | 120.0, 119.8 | 0, 1.5 | 19-22 ms |
| NixOS | 119.8, 119.8 | 1.5, 1.5 | 17 ms |
| GNOME | 118.0, 118.2 | 15, 15 | 21-22 ms |
| KDE | 98.0, 112.3, 108.8, 102.2 | 225, 58, 82, 166 | 9-13 ms |
| KDE, `kms_vblank_us=3500` | 115.1, 117.4, 117.5, 118.9 | 38, 21, 18, 9 | 13-16 ms |

- **KDE:** most of its late frames leave the guest late already. A longer vertical blank (set at boot; KWin doesn't take it over later) was better in every run here, but not on the private screen (104.3 and 114.4 fps), whose monitor has no fixed refresh. To become the default once the other guests are checked with it.
- **Open:** a frame waits about two refreshes in the host before it is shown. Not looked into.
- **The viewer's window can be resized** (`viewer/src/window.rs`): the host's compositor scales the picture. Tests on the desktop open in the right half: Wayland has no way to ask for a position and GNOME centres new windows, so an invisible, click-through strip of the same width stands to the left of the picture. A scaled window may give slightly different frame times than the table above.
- **Calmer test colours:** `wlsync` and `gbmprobe` count frames in small steps of a dark blue (12 bits) instead of sweeping red to magenta. `dlp-check` still finds stale frames: 10 of 10 shown on purpose.

## desklab 0.1, milestone 6: the host draws the pointer (2026-12-24)
- **How:** a cursor plane in the driver (patch 0015), whose image goes to the viewer, which gives it to the host's compositor. The pointer moves with the host's own and needs no guest frame: 754 moves on GNOME made 6 new frames.
- **The hotspot** isn't in what compositors send (Mutter never asks for the hotspot property, and offering it hides the plane from Mutter). The viewer knows where it sent the pointer and where the guest put the image; once both are still for 60 ms, the difference is the hotspot. It is remembered per image, so a new shape can sit a few pixels off until the pointer first rests.
- **Used by all four desktops** on the private screen: COSMIC, Hyprland, GNOME and KDE. KDE needed one more thing: NVIDIA can't render to linear buffers, so KWin passes a dumb buffer through a dma-buf, and our import refused what wasn't host memory.
- **Hyprland** still draws a frame for nearly every pointer move (728 frames in the same test). Not looked into.
- **`kms_vblank_us=3500` is the default now.** Private screen, two runs each: Pop 120.0 and 119.8 fps, NixOS 119.7 and 120.0, GNOME 118.5 and 119.5, all as before. KDE 104.5 and 99.6 there; its gain shows on the real screen only (table above).
- `kms_lead_us` (flip times ahead of the host's vblank) made no reliable difference and is gone.
- **KDE is slower with it, cause not found.** Real screen, 4 runs each, a reboot between settings: 105.2-114.4 fps with the pointer plane, 114.8-119.3 without (`kms_cursor=0`). Private screen: 90-102 (6 runs) against 97-120 (8 runs). To turn the plane off in a guest: `virtio_gpu_nv.kms_cursor=0` on its kernel command line.
  - Not our driver's pointer code: with the pointer hidden it takes under 1 us per frame, and KDE is as slow.
  - KWin's direct display of a fullscreen program's buffers: inconclusive. With `KWIN_DRM_NO_DIRECT_SCANOUT=1` KDE wasn't faster (84-94 fps against 95-108), but it wasn't confirmed that KWin got the variable.
- **Full tests with all of this:** no failures on scratch copies of the four guests (177-217 s), with the new `pointer` check.
- **Installed on the real guests:** all four boot with the new driver and pass the full tests on throwaway copies (175-218 s).
