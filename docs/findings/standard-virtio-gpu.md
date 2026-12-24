# QEMU's own GPU support, for comparison: VirGL and Venus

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
