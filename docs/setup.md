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

### The guest's window

- **Size:** pull its edges and corners (just outside the window), tile it or maximize it. The picture is scaled and keeps its shape, with black beside it where it doesn't fit.
- **Closing it leaves the guest running;** `./desklab view <guest>` opens it again. To end the guest, use Machine > Shut down.
- **Machine:** shut down, reset, cut the power. The last two need a second click.
- **View:** full screen, and the picture's actual size. In full screen, rest the pointer at the middle of the top edge to get the bar.
- **Keys:** who gets Super, Alt+Tab and the like, and combinations that the host would take for itself.
- **Right Ctrl:** a tap on it alone switches who gets the shortcuts; Right Ctrl + F is full screen, there and back. So the guest never gets Right Ctrl + F; Left Ctrl + F goes to it as usual.

`./desklab test full` without a name tests every guest in `guests/`, so name the ones you installed. Keep the host's screen on and unlocked while a guest runs: if the GPU goes to sleep, the guest can stop for good.

## A VM of your own, with the manager

```
build/target-manager/release/desklab-manager
```

It starts the service by itself. **New virtual machine** asks for a name, the installer (an ISO file) and sizes, and then leads through three steps:
1. **System.** The VM starts in safe mode, in QEMU's own window. Install as on any computer and let the installer restart. Leave the disk unencrypted: with acceleration there is no picture before the guest's module is loaded, so the question for the password would probably not show (not tried).
2. **Guest tools.** In the new system, open the disk DESKLAB in the file manager, open a terminal in that folder and run `sudo bash install`.
3. **Graphics card.** The manager shuts the VM down and starts it with acceleration, in desklab's window. If no picture comes, it leads back to step 2.

You say when a step is done; the step is kept with the VM, so the manager can be closed at any time, and VMs go on without it. It works with Fedora, Ubuntu and Pop!_OS. For NixOS, see the README on the disk; other systems stay in safe mode.

- **Settings:** processors, memory, video memory and the installer. A running VM gets them at its next start. The name and the disk's size stay as they are.
- **More** (while it is off): save the disk's present state, go back to it, delete the VM. There is one saved state per VM, and a new one replaces it. Only VMs made here can be deleted, not the test guests of section 3.
- **Guest tools,** in the details of a VM that runs with acceleration: `not connected`, `connected, no picture yet` or `working`.

These VMs have no SSH port, and the `desklab` command doesn't start them yet. Their settings are in `build/vms/`, their disks in `build/disks/`.

## When the host's NVIDIA driver changes

Nothing to do in the guests. They need the libraries of exactly the host's driver version, and `desklab up` attaches those as a CD named DESKLAB, made for the driver that runs now. Fedora and Pop!_OS use them straight from the disk; NixOS copies them at its next start.

A newer desklab can also bring a newer kernel module. Fedora and Pop!_OS build it in the background and use it from their next start; NixOS needs `./desklab switch nixos <desktop>`. `desklab test` does this by itself before testing: it runs on throwaway copies, which would otherwise start with the old module every time.

To add the guest tools to a guest that has none, start it with `--safe`, open a terminal in that disk's folder in the guest and run `sudo bash install` (about a minute, needs the internet). The install scripts above do the same over SSH.

`./desklab up --safe <guest>` starts a guest without the NVIDIA driver, unaccelerated and in QEMU's own window. Use it when the driver doesn't work or the desktop shows no picture. Closing that window does nothing; shut the guest down inside, or with `desklab down`.

## When something fails
- `scripts/check-host.sh` again, then `scripts/sources.sh check`: is `upstream/` exactly what we patch?
- A build: the log is named in the error (`build/logs/`).
- A Fedora or NixOS install: `build/run/<disk name>/serial.log`, and for its screen
  `python3 scripts/qmp.py build/run/<disk name>/qmp.sock screendump '{"filename":"/tmp/screen.png","format":"png"}'`.
- A running guest: `build/run/<guest>/logs/` has the backend's, QEMU's and the viewer's logs. Tests keep theirs in `build/results/tests/`.
