# Setting up desklab on a new computer

From a clone to running tests. Nothing here needs root except installing packages. Everything downloaded or built stays in the repository's folder, in `upstream/`, `bin/` and `build/` (not in git), plus Rust's downloads in `~/.cache/cargo-desklab`.

## 1. Check the computer

```
scripts/check-host.sh
```

It lists what is missing, with the `apt` command to install it. What it looks for:
- **NVIDIA driver 595.112.07 with the open kernel modules.** It is the only one tested. `cli/driver.py` lists the other releases the backend has tables for; those get a note at each start, and so do unknown newer ones, which are treated like the nearest older release. Older than 535.129.03, or the closed modules, is refused.
- Read and write access to `/dev/kvm`, `/dev/nvidia*` and `/dev/dri/renderD128`.
- A Wayland session, 16 GiB of memory or more, and about 80 GiB of free disk for all guests.

Tested on one computer only: RTX 4070 Laptop, Intel i9-14900HX, Ubuntu 26.04 with GNOME. These steps, except Pop's, were followed there in an empty copy of the repository on 2026-12-23; a computer without the packages hasn't been tried. Package names for Ubuntu 26.04, all at once:

```
sudo apt install git patch gcc ninja-build pkgconf python3-venv python3-pip-whl \
  glslang-tools libwayland-bin wayland-protocols libwayland-dev libdrm-dev libgbm-dev libegl-dev \
  libgles-dev libvulkan-dev libgtk-3-dev libslirp-dev libvirglrenderer-dev libepoxy-dev \
  libpixman-1-dev xorriso curl openssh-client qemu-system-x86 qemu-utils ovmf
```

Rust comes from [rustup](https://rustup.rs) (built with 1.100). Ubuntu's own QEMU is used for installing guests; the one that runs them is built in the next step.

## 2. Build

```
scripts/build.sh
```

About a minute, plus Rust's downloads the first time. It creates the SSH key for the guests, downloads virtio-nvgpu and QEMU at the revisions in `patches/sources`, applies `patches/`, builds everything, and collects the host's NVIDIA libraries for the guests. More in [building](building.md).

```
./desklab test quick
```

must end with `passed`. It needs no guest. Three backend tests are known to fail and are shown as `known`.

## 3. Install a guest

One is enough to start; NixOS and Fedora need no clicks. The ISOs are listed with their checksums in `guests/images`; the scripts download and verify them, or do it beforehand with `scripts/images.sh fetch`.

| Guest | Command | Time here, on a fast connection | Disk |
|---|---|---|---|
| NixOS (Hyprland, niri, shells) | `scripts/nixos-install.sh` | 2 minutes | 15 GiB |
| Fedora GNOME | `scripts/fedora-install.sh gnome` | about 8 minutes | 9 GiB |
| Fedora KDE | `scripts/fedora-install.sh kde` | about 8 minutes | 12 GiB |
| Pop!_OS (COSMIC) | by hand, below | about 30 minutes | 28 GiB |

Each guest has a user `user` with the password `user` and passwordless `sudo`, and answers SSH only on `127.0.0.1`. An install refuses to overwrite an existing disk. If a Fedora install is interrupted, delete its unfinished disk in `build/disks/` before trying again.

### Pop!_OS
Pop has no unattended installer.
1. Download it, make a disk and start the installer:
   ```
   scripts/images.sh fetch pop
   mkdir -p build/disks && qemu-img create -f qcow2 build/disks/pop-base.qcow2 64G
   scripts/run-control-vm.sh safe build/disks/pop-base.qcow2 "$(scripts/images.sh path pop)"
   ```
   Click through it: erase the disk, no encryption, user `user`, password `user`. Shut down at the end.
2. Start the disk without the ISO: `scripts/run-control-vm.sh safe build/disks/pop-base.qcow2`. In a terminal in the guest, with the contents of `build/ssh/desklab_ed25519.pub` in place of `KEY`:
   ```
   sudo apt install -y openssh-server
   mkdir -p -m 700 ~/.ssh && echo 'KEY' >> ~/.ssh/authorized_keys
   echo 'user ALL=(ALL) NOPASSWD: ALL' | sudo tee /etc/sudoers.d/90-desklab
   ```
   Also install Chrome or Chromium; the tab-switch test needs one of them.
3. On the host:
   ```
   scripts/guest-tools-install.sh
   scripts/pop-prepare.sh
   scripts/gssh sudo systemctl poweroff
   ```

## 4. Run it and test it

```
./desklab up nixos              # opens a window; ./desklab down nixos when done
./desklab test smoke nixos      # about 20 seconds
./desklab test full nixos       # about 3 minutes
```

The tests open no window on your desktop: the viewer runs on a private, invisible GNOME Shell. Only `./desklab test perf` shows its window, because it measures your real screen. It opens in the right half of the screen and doesn't ask about shortcuts, but each new window takes the keyboard focus.

The viewer's window can be resized by its edges and corners (just outside the picture), tiled and maximized; the picture is scaled and keeps its shape.

`./desklab test full` without a name tests every guest in `guests/`, so name the ones you installed. Keep the host's screen on and unlocked while a guest runs: if the GPU goes to sleep, the guest can stop for good.

## When the host's NVIDIA driver changes

A guest needs the libraries of exactly the host's driver version. There are two ways to give it those.

**From the guest tools disk** (Fedora only so far, and new). `desklab up` attaches a CD named DESKLAB with the libraries for the host's current driver. Start the guest once with `--safe`, open a terminal in that disk's folder in the guest and run `sudo bash install` (about a minute, needs the internet). From then on the guest uses the libraries straight from the disk, and a new host driver needs no step in the guest. If a newer desklab brings a newer kernel module, the guest builds it in the background and uses it from its next start.

**Copied into the guest over SSH** (what the install scripts above still do). After an update, `desklab up` says that they differ and lists the steps for that guest. For a stock one:

```
scripts/build.sh userspace
VM=fedora-gnome scripts/guest-tools-install.sh     # while it runs
./desklab down fedora-gnome && ./desklab up fedora-gnome
```

`./desklab up --safe <guest>` starts a guest without the NVIDIA driver, unaccelerated and in QEMU's own window. Use it when the driver doesn't work or the desktop shows no picture. Closing that window does nothing; shut the guest down inside, or with `desklab down`.

## When something fails
- `scripts/check-host.sh` again, then `scripts/sources.sh check`: is `upstream/` exactly what we patch?
- A build: the log is named in the error (`build/logs/`).
- A Fedora or NixOS install: `build/run/<disk name>/serial.log`, and for its screen
  `python3 scripts/qmp.py build/run/<disk name>/qmp.sock screendump '{"filename":"/tmp/screen.png","format":"png"}'`.
- A running guest: `build/run/<guest>/logs/` has the backend's, QEMU's and the viewer's logs. Tests keep theirs in `build/results/tests/`.
