# desklab

A VM for trying Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA
host, with the guest rendering on the real GPU and its frames shown in a host
window without copies. The goal is a maintainable alternative to virt-manager or
VirtualBox for desktop experiments: close to native, built on standard pieces
(KVM, QEMU, vhost-user, DRM/KMS, Wayland), with small local patches.

Status: before 0.1. Fedora (GNOME, KDE), Pop!_OS (COSMIC) and NixOS (Hyprland, niri) run at the
host display's rate, up to 120 Hz, from a manager or a command. Tested on one computer and one
driver version. What is left is in [the plan](docs/plans/2026-12-23-desklab-0.1.md); results and
measurements are in [the findings](docs/findings/README.md).

**Documentation:** [using desklab](docs/guide.md) · [setup from the repository](docs/setup.md) ·
[building, tests, packages](docs/building.md) · [the service and its API](docs/api.md) ·
[NVIDIA driver versions](docs/driver-versions.md) · [the GPU part for other VM
managers](docs/gpu.md)

## Architecture

```
+------------------------------------------------------------------------------+
| Host: Linux, NVIDIA driver (open modules), Wayland desktop                   |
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
|  |    - virtual display (KMS)          |       |  host buffer as a dma-buf | |
|  +-------------------------------------+       +-------------+-------------+ |
|                                       dma-buf fds, PRESENT   |   ^           |
|                                       (dlp socket)           v   | FRAME_DONE|
|                                                +-------------+---+ RELEASE   |
|                                                | desklab-viewer    |         |
|                                                | wl_buffer per     |         |
|                                                | dma-buf           |         |
|                                                +---------+---------+         |
|                                                          v                   |
|                                      the desktop composites on the GPU       |
+------------------------------------------------------------------------------+
```

A frame's path:

1. A guest app renders with NVIDIA's own Vulkan/EGL userspace (the same version
   as the host's). Its ioctls go through `virtio_gpu_nv.ko` to the backend, which
   replays them on the host driver; GPU memory is mapped straight into the guest,
   so rendering runs at host speed.
2. The guest's desktop flips a page on the virtual display (test programs use
   `NVGPU_PRESENT` on the render node). Only a descriptor crosses: handle, format, stride, modifier.
3. The backend exports the host object behind that buffer as a dma-buf (once per
   buffer) and passes it to the viewer over a Unix socket (`tools/present/dlp.h`).
4. The viewer wraps it in a `wl_buffer` and commits it; the host's desktop composites it.
   No CPU copy anywhere.
5. The viewer's frame callbacks, buffer releases and presentation feedback travel
   back to the guest as DRM events, so the guest renders when the host display
   wants a frame and reuses a buffer only once the host has let go of it.

The guest needs its own kernel module, and NVIDIA's libraries of exactly the host driver's
version. Both are on the "guest tools" disk that desklab attaches to every VM: installed once in
the guest, they keep themselves current, like VirtualBox's Guest Additions.

```
desklab command ─┐
manager ─────────┼─ HTTP + JSON on a Unix socket ─ desklab-service ─ a supervisor per VM ─ backend, QEMU, viewer
tests ───────────┘
```

A VM doesn't depend on the service, and the service not on its clients.

What makes the GPU work in a guest (the driver check, the guest tools disk, the backend and its
reports, QEMU's options, the viewer) is a part of its own, `gpu/`. The service uses it as a
library. Any other program that starts QEMU can use the same through the command
[`desklab-gpu`](docs/gpu.md).

## Getting started

[Setup](docs/setup.md) goes from a clone to running tests. In short:

```
nix develop                    # everything needed to build
scripts/check-host.sh          # what is missing here that Nix can't bring?
scripts/build.sh               # downloads and patches the upstream projects, builds everything
./desklab test quick
scripts/nixos-install.sh       # or scripts/fedora-install.sh gnome|kde
./desklab up nixos
```

`./desklab --help` lists the commands and [the guide](docs/guide.md) explains them.
`scripts/release.sh` makes `.deb`s and tarballs, `nix run` starts the manager from a Nix
package ([building](docs/building.md#packages)).

**Keep the host's screen from blanking while a guest runs:** if the GPU goes to sleep, the
guest can stop for good ([findings](docs/findings/robustness.md)).

## Testing

```
./desklab test quick                  # no VM, about half a minute
./desklab test smoke [guest...]       # starts, right driver and mode, input, picture, shutdown
./desklab test safe [guest...]        # the desktop in safe mode
./desklab test full [guest...]        # plus correct frames, browser, viewer restart, reboot
./desklab test perf [guest...]        # frame rate and latency against the host; on your real screen
```

Tests run on a throwaway copy of the guest's disk. `--compare` shows what changed since the
last good run; results and logs are in `build/results/tests/`. Failures we know about are in
`tests/known-failures.toml`.

## Repository layout

- `docs/`: the pages above; `docs/plans/`: what is planned and its status; `docs/findings/`:
  results, measurements and what each fix was for, by topic.
- `patches/`: local patches to the upstream projects, applied in order on the revisions
  pinned in `patches/sources`. `scripts/sources.sh check` verifies that `upstream/` is
  exactly that.
  - `virtio-nvgpu/`: tables for 595.112.07 and 595.112.13 (0001, 0019), an NVKMS command's number
    by release (0002, 0018), the present path (0003), QEMU shared-memory support (0004), present
    events (0005), the virtual display (0006), native fences and syncobjs in the guest (0007), the
    host's refresh rate and flip times (0008, 0011, 0014), the current frame for a new viewer
    (0009), who owns a buffer (0010, 0013), device resets (0012), the host-drawn pointer (0015),
    version reports (0016), a frame for screenshots (0017), the guest's status for programs (0020).
  - `qemu/`: vhost-user device config up to 4 KiB; shared-memory mappings kept out of the
    back-end's memory table; device resets passed on; a sleeping host GPU survived (not tested).
  - `nesbox/`: honour guest PAT on Intel.
- `gpu/`: the GPU part, as a library and as the command `desklab-gpu`. `drivers.txt` lists the
  NVIDIA releases we have tables for. `examples/gpu-vm.py`: a small VM manager built on it.
- `viewer/`: `desklab-viewer`, the Wayland viewer with its title bar and menus (Rust).
- `service/`: `desklab-service`, which runs the VMs (`src/`), the `desklab` command (`cli/`), and
  what they share with the manager (`api/`): types, file locations, a client.
- `manager/`: `desklab-manager`, the window to make, set up, start and stop VMs (Rust, GPUI Kit).
- `tools/present/`: the producer/viewer protocol (`dlp.h`; [explained](docs/frame-protocol.md)), the test presenter
  (host and guest modes), and `dlp-check` (reads frames back for CRC checks).
- `desklab`: starts the built command. `cli/`: the tests (`checks.py`), their client for the
  service (`guest.py`), and the driver check that works before anything is built (`driver.py`).
- `guest-tools/`: what goes on the guest tools disk, next to NVIDIA's libraries and the module's
  source: the installer and the part that runs at each start. For Fedora, Ubuntu and Pop!_OS;
  `nix/guest-tools.nix` is the same for NixOS. `gpu/` makes the disk.
- `packaging/`: menu entries, systemd units, the release container.
- `guests/`: one small file per guest: disk, SSH port, sizes. `images`: the installer ISOs,
  with addresses and checksums.
- `tests/`: unit tests of the scripts, and the list of known failures.
- `scripts/`:
  - host: `check-host.sh`, `build.sh`, `sources.sh`, `install.sh` and `release.sh` (packages);
  - drivers: `nvidia-userspace.py` gets NVIDIA's libraries, `driver-tables.py` makes the tables
    for a release;
  - test guests: `images.sh` downloads the ISOs, `fedora-install.sh` and `nixos-install.sh`
    install unattended, `guest-tools-install.sh` and `pop-prepare.sh` finish a Pop install,
    `nixos-deploy.sh` is behind `desklab switch`;
  - tests by hand: `host-lock-test.sh`, `host-blank-test.sh` (both affect your computer),
    `noctalia-check.sh` and `shell-fps.sh`;
  - `exp*`: the feasibility experiments, kept for reference.
- `nix/`: the NixOS guest as a flake, one configuration per desktop
  (`nix/desktops/`: Hyprland and niri, each bare or with the Noctalia shell);
  `guest-tools.nix` is the guest tools as a NixOS module. `flake.nix` at the top is another flake:
  the development shell (`nix/dev/`) and desklab's own packages (`nix/packages.nix`).
- `tools/gbmprobe/`: NVIDIA GBM + EGL on a guest DRM node, presented per frame
  (`LOAD=N`: slow frames for the sync check).
- `tools/wlsync/`: Wayland EGL client whose frames encode a counter;
  `SEQ=1 VIEWER=check` makes `dlp-check` catch half-drawn or stale frames.
- `tools/fenceprobe/`: EGL native fences in the guest (create, signal, host-side
  wait); `CASES=fences scripts/exp4-qemu-run.sh` runs it with offscreen-draw and
  atomic kmscube. `tools/nofence/`: LD_PRELOAD shim that hides the fence bits
  from one process, for A/B runs.
- `tools/smithayprobe/`: cosmic-comp's EGL/GBM device setup (smithay at its
  pinned revision) with the full error chain, for when cosmic-comp won't start.

Not in git: `upstream/` (clones of the projects below), `bin/` (installer ISOs) and `build/`
(everything made here: QEMU, guest disks, the guests' SSH key, logs).

## Upstream projects

- [virtio-nvgpu](https://github.com/nestrilabs/virtio-nvgpu) (`90b3ce4`): the
  guest driver and the vhost-user backend.
- [nesbox](https://github.com/nestrilabs/nesbox) (`eb915b0`): a small VMM, used
  for the first experiments.
- [QEMU](https://gitlab.com/qemu-project/qemu) (`e3245de`, 11.2.50): the VMM
  going forward.
