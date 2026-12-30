# Setting up desklab from the repository

From a clone to running tests, for working on desklab. To only use it, see [the guide](guide.md). Nothing here needs root except installing Nix. Everything downloaded or built stays in the repository's folder, in `upstream/`, `bin/` and `build/` (not in git), plus Rust's downloads in `~/.cache/cargo-desklab`.

## 1. Check the computer

Install [Nix](https://nixos.org/download). It brings the compilers and libraries, on Ubuntu as on NixOS, and is the only supported way to build. Then, in the clone:

```
nix develop                  # with --extra-experimental-features 'nix-command flakes' if flakes are off
scripts/check-host.sh
```

The rest of this page happens in that shell. The check lists what Nix can't bring:
- **An NVIDIA driver with the open kernel modules,** 535.129.03 or newer. 595.112.07 is tested. `service/drivers.txt` lists the releases with tables of their own; an unknown newer one is treated like the nearest older one, with a note at each start.
- Read and write access to `/dev/kvm`, `/dev/nvidia*` and `/dev/dri/renderD128`, and a KVM that can keep the guest's memory types (Linux 7.0).
- A Wayland session, 16 GiB of memory or more, and about 80 GiB of free disk for all guests.

**On NixOS** the system's configuration needs:
```nix
nix.settings.experimental-features = [ "nix-command" "flakes" ];
services.xserver.videoDrivers = [ "nvidia" ];
hardware.nvidia.open = true;
hardware.graphics.enable = true;
users.users.<you>.extraGroups = [ "kvm" "video" "render" ];
```
Not tried on NixOS yet. Tested on one computer only: RTX 4070 Laptop, Intel i9-14900HX, Ubuntu 26.04 with GNOME.

## 2. Build

```
scripts/build.sh
```

About 4 minutes, downloads included. It creates the SSH key for the test guests, downloads virtio-nvgpu and QEMU at the revisions in `patches/sources`, applies `patches/` and builds everything into `build/nix/`. More in [building](building.md).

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
2. Start the disk with the guest tools disk instead of the ISO: `TOOLS=1 scripts/run-control-vm.sh safe build/disks/pop-base.qcow2`. In a terminal in the guest, with the contents of `build/ssh/desklab_ed25519.pub` in place of `KEY`:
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

`./desklab test full` without a name tests every guest in `guests/`, so name the ones you installed. Keep the host's screen on and unlocked while a guest runs ([why](findings/robustness.md)).

**On another desktop than GNOME** the tests open their windows on your real desktop and say so first; leave those windows uncovered. That is also how desklab gets tested on KDE, Hyprland or COSMIC.

The window, the manager (`build/nix/target-manager/release/desklab-manager`) and VMs of your own are described in [the guide](guide.md). In the repository those VMs are in `build/vms/` and `build/disks/`.

## When the host's NVIDIA driver changes

Nothing to do in the guests. They need the libraries of exactly the host's driver version. The service gets them from NVIDIA's installer, which is downloaded once and never run, and attaches them as a CD named DESKLAB, made for the driver that runs now. Fedora and Pop!_OS use them straight from the disk; NixOS copies them at its next start.

A newer desklab can also bring a newer kernel module. Fedora and Pop!_OS build it in the background and use it from their next start; NixOS needs `./desklab switch nixos <desktop>`. `desklab test` does this by itself before testing: it runs on throwaway copies, which would otherwise start with the old module every time.

## When something fails
- `scripts/check-host.sh` again, then `scripts/sources.sh check`: is `upstream/` exactly what we patch?
- A build: the log is named in the error (`build/logs/`).
- A Fedora or NixOS install: `build/run/<disk name>/serial.log`, and for its screen
  `python3 scripts/qmp.py build/run/<disk name>/qmp.sock screendump '{"filename":"/tmp/screen.png","format":"png"}'`.
- A running guest: `./desklab logs <guest> backend` (or `qemu`, `viewer`, `serial`, `supervisor`), or all of them in `build/run/<guest>/logs/`. Tests keep theirs in `build/results/tests/`.
