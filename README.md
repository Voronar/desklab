# desklab

A VM for trying Linux desktops (COSMIC, Hyprland, niri, GNOME, KDE) on an NVIDIA
host, with the guest rendering on the real GPU and its frames shown in a host
window without copies. The goal is a maintainable alternative to virt-manager or
VirtualBox for desktop experiments: close to native, built on standard pieces
(KVM, QEMU, vhost-user, DRM/KMS, Wayland), with small local patches.

Status: the feasibility experiments are done, and work towards a 0.1 has started. The guest renders on the host GPU and its frames
reach a host Wayland window zero-copy, paced by the host display, under QEMU. A
virtual display output (KMS) works: Weston's desktop shows in the host window
through guest page-flips, and the stock Pop!_OS COSMIC session runs on it with native
fences and syncobjs in the guest (Exp 4). See
[the plan](docs/plans/2026-12-23-desklab-0.1.md) and
[the findings](docs/findings/README.md).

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
driver. The "guest tools" install those on a stock distro, like VirtualBox Guest
Additions.

## Getting started

[Setup on a new computer](docs/setup.md) goes from a clone to running tests. In short:

```
scripts/check-host.sh          # what is missing here? Tested with NVIDIA driver 595.112.07 (open modules)
scripts/build.sh               # downloads and patches the upstream projects, builds everything
./desklab test quick
scripts/nixos-install.sh       # or scripts/fedora-install.sh gnome|kde
./desklab test smoke nixos
```

## Using it

```
./desklab list                 # the guests and what runs
./desklab up pop               # start one and open its window (one at a time)
./desklab up --safe pop        # without the NVIDIA driver or acceleration, for repairs
./desklab ssh pop [command]
./desklab shot pop             # screenshot
./desklab switch nixos niri    # another desktop on the NixOS guest
./desklab down pop
./desklab reset pop            # throw away everything changed in a stock guest
```

A tap on Right Ctrl switches whether shortcuts such as Super and Alt+Tab go to the guest.
Closing the window leaves the guest running; `desklab view` opens it again.

**Keep the host's screen from blanking while a guest runs:** if the GPU goes to sleep, the
guest can stop for good ([findings](docs/findings/robustness.md)).

## Testing

```
./desklab test quick                  # no VM, about a second
./desklab test smoke [guest...]       # starts, right driver and mode, input, picture, shutdown
./desklab test safe [guest...]        # the desktop in safe mode
./desklab test full [guest...]        # plus correct frames, browser, viewer restart, reboot
./desklab test perf [guest...]        # frame rate and latency; fills the host's screen for a while
```

Tests run on a throwaway copy of the guest's disk. `--compare` shows what changed since the
last good run; results and logs are in `build/results/tests/`. Failures we know about are in
`tests/known-failures.toml`.

## Repository layout

- `docs/setup.md`: from a clone to running tests. `docs/building.md`: changing upstream code.
  [`docs/driver-versions.md`](docs/driver-versions.md): adding a new NVIDIA driver version.
- `docs/plans/`: the 0.1 plan with status, and the closed experiment plan.
- `docs/findings/`: results, measurements and what each fix was for, by topic.
- `patches/`: local patches to the upstream projects, applied in order on the revisions
  pinned in `patches/sources`. `scripts/sources.sh check` verifies that `upstream/` is
  exactly that.
  - `virtio-nvgpu/`: ABI tables for 595.112.07, an NVKMS command fix, the present
    path (0003), QEMU shared-memory support (0004), present events (0005),
    virtual KMS output (0006), fence forwarding: native fences and syncobjs in
    the guest (0007), a mode at the host output's refresh and flip times on the
    host's vblanks (0008), the current frame for a new viewer (0009), releases of closed
    buffers (0010), the refresh again after a guest reboot (0011).
  - `qemu/`: vhost-user device config up to 4 KiB; shared-memory mappings kept
    out of the back-end's memory table.
  - `nesbox/`: honour guest PAT on Intel.
- `viewer/`: `desklab-viewer`, the Wayland viewer with its title bar and menus (Rust).
- `service/`: `desklab-service`, which runs the VMs and serves [the API](docs/api.md); `service/api`
  has the API's types and a client for it (Rust). New, and not yet used by the `desklab` command.
- `manager/`: `desklab-manager`, the window to make, set up, start and stop VMs, a client of the
  service (Rust, GPUI Kit). New.
- `tools/present/`: the producer/viewer protocol (`dlp.h`), the test presenter
  (host and guest modes), and `dlp-check` (reads frames back for CRC checks).
- `desklab`, `cli/`: the command below. `cli/vm.py` starts and stops guests, `cli/checks.py`
  holds the tests, `cli/driver.py` knows the NVIDIA drivers.
- `guest-tools/`: what goes on the guest tools disk, next to NVIDIA's libraries and the module's
  source: the installer and the part that runs at each start. `cli/tools.py` makes the disk, and
  `desklab up` attaches it as a CD. For Fedora, Pop!_OS and NixOS.
- `guests/`: one small file per guest: disk, SSH port, sizes. `images`: the installer ISOs,
  with addresses and checksums.
- `tests/`: unit tests of the command, and the list of known failures.
- `scripts/`: `check-host.sh` says what this computer lacks. `build.sh` builds everything the
  host needs. `images.sh` downloads and verifies the ISOs. `guest-tools-install.sh` adds the guest tools to a stock
  guest (Pop!_OS, Fedora). `fedora-install.sh` installs a Fedora guest unattended, tools
  included. `nixos-install.sh` installs the NixOS guest unattended,
  `nixos-deploy.sh` is behind `desklab switch`. `noctalia-check.sh` and `shell-fps.sh` test
  two desktop shells. The `exp*` scripts are the feasibility experiments, kept for reference:
  `exp3-qemu-run.sh` and `exp4-qemu-run.sh` run a minimal guest without a distro.
- `nix/`: the NixOS guest as a flake, one configuration per desktop
  (`nix/desktops/`: Hyprland and niri, each bare or with the Noctalia shell);
  `guest-tools.nix` is the guest tools as a NixOS module.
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
