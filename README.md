# desklab

A VM for trying Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA
host, with the guest rendering on the real GPU and its frames shown in a host
window without copies. The goal is a maintainable alternative to virt-manager or
VirtualBox for desktop experiments: close to native, built on standard pieces
(KVM, QEMU, vhost-user, DRM/KMS, Wayland), with small local patches.

Status: feasibility experiments. The guest renders on the host GPU and its frames
reach a host Wayland window zero-copy, paced by the host display, under QEMU. A
virtual display output (KMS) works: Weston's desktop shows in the host window
through guest page-flips, and the stock Pop!_OS COSMIC session runs on it with native
fences and syncobjs in the guest (Exp 4). See
[the plan](docs/plans/2026-12-20-vm-first-feasibility-experiments.md) and
[the findings](docs/exp-findings.md).

## Architecture

```
+------------------------------------------------------------------------------+
| Host: Linux, NVIDIA driver 595.112.07, GNOME/Mutter (Wayland), RTX 4070      |
|                                                                              |
|  +- QEMU (KVM, honor-guest-pat=on) ----+       +- vhost-user-nvgpu --------+ |
|  |                                     |       |  (backend, sandboxed)     | |
|  |  guest Linux                        |       |                           | |
|  |    app / compositor                 | vhost-|  replays guest ioctls on  | |
|  |      | Vulkan, EGL, GBM             | user  |  /dev/nvidia*, renderD128 | |
|  |      | (NVIDIA userspace = host's)  |<----->|                           | |
|  |      v                              |control|  maps GPU memory into the | |
|  |    virtio_gpu_nv.ko                 |+event |  guest's 1 GiB window     | |
|  |    - /dev/nvidia* proxies           | queues|  (SHMEM_MAP)              | |
|  |    - render node, NVGPU_PRESENT     |       |                           | |
|  |    - present events (DRM events)    |       |  present: exports the     | |
|  |    - virtual KMS (Exp 4 spike)      |       |  host buffer as a dma-buf | |
|  +-------------------------------------+       +-------------+-------------+ |
|                                       dma-buf fds, PRESENT   |   ^           |
|                                       (dlp socket)           v   | FRAME_DONE|
|                                                +-------------+---+ RELEASE   |
|                                                | desklab-viewer    |         |
|                                                | wl_buffer per     |         |
|                                                | dma-buf           |         |
|                                                +---------+---------+         |
|                                                          v                   |
|                                             Mutter composites on the GPU     |
+------------------------------------------------------------------------------+
```

A frame's path:

1. A guest app renders with NVIDIA's own Vulkan/EGL userspace (the same version
   as the host's). Its ioctls go through `virtio_gpu_nv.ko` to the backend, which
   replays them on the host driver; GPU memory is mapped straight into the guest,
   so rendering runs at host speed.
2. The guest presents a buffer (`NVGPU_PRESENT` on the render node; in Exp 4 a
   KMS page-flip). Only a descriptor crosses: handle, format, stride, modifier.
3. The backend exports the host object behind that buffer as a dma-buf (once per
   buffer) and passes it to the viewer over a Unix socket (`tools/present/dlp.h`).
4. The viewer wraps it in a `wl_buffer` and commits it; Mutter composites it.
   No CPU copy anywhere.
5. The viewer's frame callbacks, buffer releases and presentation feedback travel
   back to the guest as DRM events, so the guest renders when the host display
   wants a frame and reuses a buffer only once the host has let go of it.

The guest needs its own kernel module and NVIDIA userspace matching the host
driver; the plan is to install those as "guest tools" on a stock distro image,
like VirtualBox Guest Additions.

## Repository layout

- `docs/plans/`: the experiment plan, with status.
- `docs/exp-findings.md`: results, measurements and what each fix was for.
- `patches/`: local patches to the upstream projects, applied in order.
  - `virtio-nvgpu/`: ABI tables for 595.112.07, an NVKMS command fix, the present
    path (0003), QEMU shared-memory support (0004), present events (0005),
    virtual KMS output (0006), fence forwarding: native fences and syncobjs in
    the guest (0007).
  - `qemu/`: vhost-user device config up to 4 KiB; shared-memory mappings kept
    out of the back-end's memory table.
  - `nesbox/`: honour guest PAT on Intel.
- `viewer/`: `desklab-viewer`, the Wayland viewer (Rust).
- `tools/present/`: the producer/viewer protocol (`dlp.h`), the test presenter
  (host and guest modes), and `dlp-check` (reads frames back for CRC checks).
- `scripts/`: builds, guest images and experiment runs. `exp3-qemu-run.sh` runs
  the guest on QEMU (`VIEWER=1` shows it in a window, `EXP1=1` runs the render
  probes). `exp4-build.sh` builds the KMS guest (module, `gbmprobe`, `wlsync`,
  an image with Weston, kmscube and cosmic-comp from `fetch-debs.py`);
  `CASES=weston exp4-qemu-run.sh` shows Weston's desktop in the viewer,
  `CASES=cosmic` cosmic-comp's (`CLIENTS=egl,vk,term,sync`).
  `arch-install.sh` installs a minimal Arch + Hyprland guest unattended;
  `guest-tools-install.sh` adds the guest tools (Pop!_OS, Arch), and
  `cosmic-nvgpu-run.sh <disk>` boots any of the guests on the NVIDIA path.
  `nixos-install.sh` installs the NixOS guest unattended, and
  `nixos-deploy.sh <configuration>` rebuilds it from `nix/` and restarts its session.
  `desk-latency.sh <vm>` measures a desktop's frame rate and latency.
- `nix/`: the NixOS guest as a flake, one configuration per desktop
  (`nix/desktops/`); `guest-tools.nix` is the guest tools as a NixOS module.
- `tools/gbmprobe/`: NVIDIA GBM + EGL on a guest DRM node, presented per frame
  (`LOAD=N`: slow frames for the sync check).
- `tools/wlsync/`: Wayland EGL client whose frames encode a counter;
  `SEQ=1 VIEWER=check` makes `dlp-check` catch half-drawn or stale frames.
- `tools/fenceprobe/`: EGL native fences in the guest (create, signal, host-side
  wait); `CASES=fences scripts/exp4-qemu-run.sh` runs it with offscreen-draw and
  atomic kmscube. `tools/nofence/`: LD_PRELOAD shim that hides the fence bits
  from one process, for A/B runs. `scripts/tabs-chrome.sh`: Chrome tab-switch
  flicker check in the COSMIC guest.
- `tools/smithayprobe/`: cosmic-comp's EGL/GBM device setup (smithay at its
  pinned revision) with the full error chain, for when cosmic-comp won't start.

Not in git: `upstream/` (clones of the projects below) and `build/` (everything
built: kernels, QEMU, rootfs images, logs).

## Upstream projects

- [virtio-nvgpu](https://github.com/nestrilabs/virtio-nvgpu) (`90b3ce4`): the
  guest driver and the vhost-user backend.
- [nesbox](https://github.com/nestrilabs/nesbox) (`eb915b0`): a small VMM, used
  for the first experiments.
- [QEMU](https://gitlab.com/qemu-project/qemu) (`e3245de`, 11.2.50): the VMM
  going forward.
