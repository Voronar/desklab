# The GPU in a guest: virtio-nvgpu's first runs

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

## NVIDIA's libraries from its installer, and other releases (2026-12-30)
- **Source:** `scripts/nvidia-userspace.py` takes the guests' libraries from the `.run` file that NVIDIA publishes, checked against its checksum and never run. Compared with what Ubuntu's packages gave for 595.112.07: nothing missing, four files differ (stripped sections, another build of the OpenCL loader and of `nvidia-settings`).
- **595.112.07 against 595.112.13:** all five generated tables and all interfaces that our patches use are the same. 595.112.13 has a table now but hasn't run.
- **595.112.07 against 620.73.04:** fences, buffers and display are the same. 620.73.04 has two new nvidia-drm commands, which our module refuses; whether NVIDIA's libraries need them isn't known.
- **Bug fixed** (patch 0018): on hosts with 580.65.06 to 580.173.02 the module numbered the NVKMS command "register surface" 16 and the backend 17, because the module went by its table (535's) and the backend by the release. Found by comparing with NVIDIA's source, not on such a host.
- **After a driver update and before the restart** the installed libraries don't fit the loaded module, and no new GPU program starts on the host. It happened here on 2026-12-30 (595.112.07 loaded, 595.112.13 installed). VMs start and work all the same, since they have the loaded release's libraries. Screenshots and the tests' private screen now fall back to those, too; the manager doesn't.
