# The desklab command, tests and the manager

## desklab 0.1, milestones 1-3: build, command, tests (2026-12-23)
- **Build:** `scripts/build.sh` from an empty copy of the repository, downloads included: sources 6 s, QEMU 42 s, everything else about 20 s. `patches/` plus the pinned revisions reproduce `upstream/` exactly; the one thing no patch had recorded was a line in QEMU's `configure` (now `qemu/0002`).
- **Start to SSH:** NixOS 6-7 s, Pop 12 s. Shutdown 1-3 s.
- **NixOS passes the pixel-exact check** too: 140/140 frames. So does Pop again.
- **A guest reboot works**, on NixOS (back in 7 s) and Pop (14 s), with correct frames afterwards. The experiment plan expected a hang here (its tasks 6 and 9). A device reset *without* a reboot has not been tried.
- **Fence A/B control (old task 4): confirmed.** Pop with `fences=0`: Chrome's old tab came back 2 times in 24 switches; with fences, 0 in 29. The heavy `wlsync` check passes either way, so the tab test is the one that catches missing fences.
- **Pressure on Pop, picture still correct:** one "no free hold slot" during the browser test, and `event_vq full` for a moment when the session starts after a reboot. Both are milestone 5.
- **Performance, NixOS with niri and Noctalia, one run, unlocked clocks:** 119.7 fps on the panel against 118.5 for the same client on the host, 2.1 late frames per 1000. Sporadic commit to presented p50/p95 1.8/39.2 ms (host 13.8/27.1). The p95 was 9.9 ms in the run for patch 0008; not explained.

## GPUI Kit 1.1 trial for the manager (2026-12-24)

One screen, the guest list with Start and Shut down, on the hidden GNOME screen (virtual 120 Hz monitor); source in `build/research/manager-trial` (not in git).
- Idle: 62 MiB of video memory, 192 MiB of memory, under 1% of one core while it asks for the list every 2 s. The same video memory while a guest runs.
- A guest's test client, one run of 9 s each: 116.9 and 119.6 fps with the manager open, 118.6 without; 6.0, 1.9 and 8.3 late frames per 1000. No difference beyond the spread. Not measured on the real screen.
- It started and stopped a guest with key presses alone. The release build takes about 3 minutes with 6 jobs, and the program is 49 MB.

## The manager, first part (2026-12-24)

On the hidden GNOME screen, release build, with nothing running: 50 MiB of video memory, 225 MiB of memory, 0.4% of a core. The service beside it: 4 MiB and 0.2% of a core. The manager is a 49 MiB program.

## Shutting a guest down without SSH (2026-12-24)

The virtual power button only asks the desktop. Pressed on an idle desktop:
- NixOS with Hyprland: off in 2 s.
- KDE: shows its shutdown screen and waits; still on after 60 s.
- COSMIC: asks with a countdown of 60 s; off after 63.5 s.

So the service asks QEMU's guest agent first, which the guest tools now install; Fedora has it already. Through it, on throwaway copies: Pop off in 2.8 s, KDE in 3.9 s, NixOS in 1.8 s, all clean. Fedora GNOME, started and stopped from the manager with key presses alone, took 12 s.

## The viewer's bar (2026-12-24)

The viewer draws it itself, as a surface beside the picture, so frames still go to the compositor untouched. The code is `viewer/src/bar.rs` (what is where), `draw.rs` (pixels and text) and `window.rs` (surfaces and layout). It isn't shared with the manager: that one is drawn by GPUI. Sizes, icons and colours are copied from GPUI Kit's title bar instead.
- **Checked** on a hidden GNOME 50.1 with simulated pointer and keys, against a stand-in for QEMU: every button and most menu items, moving, resizing, tiling, maximizing, full screen, 150% and 200% scaling, and a guest that draws once a second.
- **Cost:** none measurable. Old and new viewer in turn, three runs of 7 s each at 120 Hz: 118.6-119.8 fps against 118.2-119.8, received to shown 6.4-7.1 ms (p50) for both.
- **Mutter and full screen:** it centres a full-screen window by its largest surface. A black surface behind the whole picture therefore moves the picture; the viewer uses one on each side of it. At exactly y = 0 Mutter found no surface of ours when one began there, so the upper one begins a pixel higher.
- **Untiling:** Mutter then says "choose your size", so the viewer remembers the one from before.

## The assistant, from an ISO to an accelerated desktop (2026-12-24)

Done as a person would, with a pointer and keys alone, in the manager on a hidden GNOME 50.1. No SSH, no command on the host.
- **Fedora 45 Workstation** (network installer): works. Guest tools installed in about 1.5 minutes. "Restart with acceleration": off after 2.6 s, the guest tools' module connected after 14 s, the login screen's first picture after 20 s. `nvidia-smi` in the guest shows the RTX 4070 with the 6 GiB limit, and no system service failed.
- **Fedora's mirror list** had no usable address for the updates repository at that moment, and the installer stopped at "Error setting up repositories". Choosing the release's own versions on that page got past it.
- **Pop!_OS 26.04, NVIDIA edition:** works, the first Pop that never had guest tools. Installed in about 2.5 minutes, without encryption. The guest tools took under 2 minutes and removed the 21 packages of the NVIDIA driver the ISO brings. After the restart: off after 5 s, module connected after 9.5 s, first picture after 22 s. The same GPU and limit in the guest, no failed service.
- **Disk encryption** is Pop's default. Accelerated VMs have no virtual graphics card, so nothing can show before the guest's module is loaded, the question for the disk's password included. Not tried; the assistant advises against encryption.
- **The manager closed and opened** during the installation: the VM went on, and the assistant was at the same step.
- **Save and go back** with that Fedora: a file made after saving was gone after going back. Later starts showed a picture after 14-15 s.
- **How the manager knows:** the supervisor reads the backend's log for the module's first request and the first exported buffer. That says that a picture arrives, not that it is the right one, so the assistant still asks.

## The viewer's theme and button order (2026-12-30)
- The bar follows the desktop's light or dark setting and GNOME's `button-layout`, live, from the same portal settings as the manager. "No preference" is light, as there. A thread with a small D-Bus client of our own (`viewer/src/desktop.rs`) reads them, so nothing waits for the bus: with no bus, no portal or a bus that never answers, the first frame came after 26-37 ms (old viewer: 31-38 ms). No new dependency.
- **Checked** on a hidden GNOME 50.1 with software rendering, a viewer copy patched to show `wl_shm` pictures, and a stand-in for the portal's front end before GNOME's real backend: light, dark, buttons on the left, only Close, switching while running, every button at its new place. The final viewer showed all four guests' frames on the GPU in the smoke tests; its bar with the real portal hasn't been looked at.
- **For tests:** moving a simulated pointer through the top left corner opens GNOME's overview, which scales the windows; turn `enable-hot-corners` off.

## The command and the tests on the service (2026-12-30)
- `desklab` is now a program in Rust and a client of the service, like the manager. The Python that ran VMs is gone; the tests keep a small client (`cli/guest.py`).
- **Version reports without SSH:** the guest's module says its protocol number, and the backend notes which release's libraries a program asks NVIDIA's driver with. The backend has always turned NVIDIA's own version check into a query, so before this nobody noticed a mismatch.
- **Screenshots** come from the backend, which hands the current frame to a second client without disturbing the viewer. Before, the viewer had to be closed for one. The first version closed its socket with unread data, which made the kernel drop the frame before the client read it.
- **The service replaces itself** with a newer build and keeps its process and socket.
- Tests of programs copied while other tests start processes fail with "Text file busy" now and then: the copy is still open in the other's child. Another process has to do the copying.

## Packages (2026-12-30)
- **`.deb`** (21 MB, from a container of Ubuntu 24.04, built in under 3 minutes): installs on clean Ubuntu 24.04 and 26.04. On 26.04, without compilers or Nix, a copy of the Fedora GNOME guest had its first accelerated picture 22-27 s after `desklab up`, including the 423 MB download from NVIDIA; saving a state and going back to it worked, too. That ran in a container with the GPU's devices and without a window. A minimal system lacked certificates for the download, and `libEGL` and Wayland's libraries, which are loaded at run time; the package depends on them now.
  - **Open: `desklab shot` fails in that container.** NVIDIA's Vulkan driver finds the GPU and gives up without a reason (error -9). Docker's seccomp and AppArmor rules aren't the cause, and no library is missing any more. The container had the GPU's render node but not its display node (`/dev/dri/card*`), which may be it; not tried. The same code works on this computer from the repository and from the Nix package. To check on a real installation.
- **Nix package:** QEMU is built without its own processor emulation (TCG), which we never use. Everything in the Nix store is read-only, and so were the copies of the UEFI settings made from it; QEMU then didn't start. Fixed; a copy of the NixOS guest starts from the package in 13 s and gives a screenshot, while a guest of the repository's desklab runs beside it.
- **The Nix shell** builds everything in about 4 minutes from an empty copy, with nothing from `apt`. Programs for guests are linked with `zig cc` for glibc 2.34 and the standard loader; they ran in Debian 12 and Fedora 45 containers. NixOS and Fedora GNOME pass the smoke test with these builds.

## The GPU part on its own (2026-12-30)
What makes the GPU work in a guest moved out of the service into `gpu/`, with a command for other VM managers ([how to use it](../gpu.md)).
- **desklab behaves as before:** `test full` passes on all four guests (14 minutes), with the module unchanged, so guests rebuild nothing. After the last fixes below, `test quick` and `test smoke` on all four.
- **Without the service:** `examples/gpu-vm.py` had NixOS's first accelerated picture 7 s after its start.
- **Two VMs at once:** NixOS from the repository's build and Fedora KDE from the unpacked `desklab-gpu` tarball.
- **In BoxCraft** (2820eb9, local branch in `build/boxcraft/repo`, patch beside it): a display choice "NVIDIA GPU" started a copy of the Fedora GNOME guest, with the first picture after 16-17 s in our window and a clean shutdown. It took one new file and some 60 changed lines. Using it from another program showed four things that desklab had hidden, all fixed on our side but the second:
  - The backend cleaned up when QEMU had gone and then waited for ever; desklab's supervisor always stopped it. It ends its process now (patch 0020).
  - A machine's folder there is too deep for a Unix socket's 107 bytes, so the sockets belong in `$XDG_RUNTIME_DIR`.
  - Our QEMU came without the keyboard tables that VNC needs.
  - If the manager killed `desklab-gpu`, the backend stayed. It goes along now.
- **Status without logs:** the backend writes JSON lines to a descriptor that it inherits. A socket would have needed an accept loop inside its sandbox, and the reader wouldn't notice as easily that the backend is gone.
- **From a review of the interface,** both fixed:
  - `ended` claimed that QEMU had ended, but came after a SIGTERM to `run` too. It has a `reason` now, `disconnected` or `stopped`, and speaks only of `run`. With a real guest, QEMU ran on after `run` was stopped; `examples/gpu-vm.py` had cut its power there.
  - `disk` gave the path of a disk in the cache, which the next one made could remove before QEMU opened it. It writes a copy to `--output FILE` instead (546 MB in 0.3 s). `run` was never affected, as it holds its disk.
- **Packages:** `desklab-gpu` (7 MB) and `desklab` (15 MB), which needs it, install and go away cleanly on Ubuntu 24.04 and 26.04. The Nix packages build, and `check` runs from there.
- **Open, older than this:** where systemd doesn't start the service, `desklab list 2>&1 | head` waits for ever, as the service that `desklab` starts keeps the caller's error output open.

## All guests, all checks (2026-12-30)
- `desklab test full` passes on Fedora GNOME, Fedora KDE, NixOS and Pop in one run of 14 minutes, on the private screen; `test safe` on all four in 2 minutes. No known failure showed up. Driver 595.112.07, module `f355e429536b`.
- An earlier run that day failed 7 checks per guest with "no NVIDIA device". That was the test runner: `dlp-check` on the host used the newly installed libraries, which don't fit the loaded driver. It gets the matching ones now, as the private screen did already.
