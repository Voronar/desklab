# Plan: desklab for end users (guest tools, manager, packages)

**Goal:** install one package, open the manager, create a VM from an ISO and get an accelerated desktop, with nothing compiled on the host. A driver or kernel update never leaves an unexplained black screen.

**Starting point:** the backend and guest module already choose their NVIDIA tables at run time. Only the guest's NVIDIA libraries must match the host exactly, and only the guest module needs compiling, for the guest's kernel.

## Where it stands (2026-12-30)
- **Built and tested here:** steps 1-8. All four guests pass the full and the safe mode tests. The `.deb` and the Nix package each start a prepared guest with acceleration.
- **Open:** `desklab shot` from the `.deb` failed in the test container ([findings](../findings/tools-and-manager.md)); check it on a real installation.
- **Never tried:** a real change of the host's driver, the manager and the viewer's bar on the real screen, a guest with an encrypted disk, a second computer.

## Next, in this order
1. **A real driver change.** This computer already has 595.112.13 installed and still runs 595.112.07; the next restart is that test. Then `desklab test smoke`, and `test full` before 595.112.13 is called tested. That finishes 0.1.
2. **The manager and the viewer's bar on the real screen,** by you.
3. **The packages on a second computer,** from the `.deb` to an accelerated Fedora with the manager alone. That finishes 0.2.
4. **Before anything is published:** a licence, and QEMU's source next to the packages (GPL). Your choice; nothing is published until then.

## 0.1: guests that survive updates
1. **Version checks at `desklab up`.** Compare the host driver with the supported list and with what the guest last used; on a mismatch, say what to do. Add `up --safe`: virtio-vga in QEMU's own window, no acceleration.
   - **Done** 2026-12-24: tested on all four guests with `desklab test safe` and `test smoke`. An unknown newer driver gets a note, not a refusal, as in [the driver versions plan](2026-12-24-nvidia-versions-and-nix.md). Not tried with a real driver change: the mismatch was made by editing the version in a throwaway guest.
2. **Guest tools disk.** A read-only ISO with the host's NVIDIA libraries, the EGL files, the module source and an installer. `desklab up` makes it for the host's current driver, keeps it, and attaches it as a CD at every start, in safe mode too.
   - **First install:** start with `--safe`, open the disk in the guest and run its installer once. No SSH, no key, no change to `sudo`.
   - **Every start:** a boot service mounts the disk and uses the libraries straight from it, so a host driver update needs no step in the guest. If a distro blocks that (SELinux), the service copies them instead.
   - **Module:** DKMS builds it for the guest's kernel, so the first install and kernel updates need a compiler and headers from the distro. When the disk brings newer source, it is rebuilt in the background and used from the next start.
   - **Done** 2026-12-24 for Fedora, Pop and NixOS: the four test guests and the install scripts use the disk, and the old way over SSH is gone. NixOS can't use the libraries from the disk, so a service copies and adapts them when the disk changes.
   - **Done:** `desklab test` updates a guest whose kernel module is older than ours before it tests.
   - **Done** 2026-12-30: the libraries come from the driver file NVIDIA publishes (`.run`, unpacked, never installed), so every host gives the same files.
3. **The host knows without SSH.** The backend reports what `up` needs, and SSH becomes optional: for `desklab ssh`, the tests and unattended installs.
   - Ready: the guest's module has connected, and the first frame has arrived.
   - Protocol: the module and the backend each report a version; a mismatch gives a clear message. **Done** 2026-12-30.
   - Libraries: NVIDIA's libraries check their version with the driver when a program starts, and that call passes through the backend, which reports it. **Done** 2026-12-30; the mismatch itself is only tested with a made-up log.
   - **Done** in the service: shutdown through QEMU's guest agent, which the guest tools install; the virtual power button when none answers. The button alone only makes KDE and COSMIC ask their user ([findings](../findings/tools-and-manager.md)).
   - The SSH check that step 1 added to `up` is gone.

## 0.2: service, manager and package
4. **Service and API.** Move `cli/vm.py` into a Rust service that runs as your user and starts on demand. JSON over HTTP on a Unix socket, plus an event stream; no network port.
   - Each VM keeps its own supervisor, so a service crash doesn't stop it.
   - VMs and settings move from `build/` to your user folders, and can be created through the API instead of per-distro scripts.
   - The `desklab` command becomes the first client, and the tests go through it.
   - **Done** 2026-12-30: the service with all calls, the `desklab` command and the tests as its clients, the user folders for an installed copy, the guest tools disk made by the service. `cli/vm.py` is gone. Design: [the service and its API](../api.md). The systemd socket is in the `.deb` but hasn't been started by a real systemd.
5. **GPUI Kit trial.** One screen: the VM list with start and stop, on the private test desktop. Check idle video memory and smoothness while a guest runs. If it fails: Slint, or a web page.
   - **Passed** 2026-12-24 on the hidden screen: 62 MiB of video memory, no measurable effect on a guest's frame rate ([findings](../findings/tools-and-manager.md)). Not tried on the real screen.
6. **Manager.** VM list; "New VM" assistant (ISO, safe mode install, guest tools, restart with acceleration); settings; driver and guest tools status; reset. VMs open in our own viewer, which gets a small toolbar.
   - **Built** (2026-12-24, `manager/`): the list, start (also safe or temporary), shut down, cut power, window, problems with buttons, driver status.
   - **Assistant: built** 2026-12-24: name, installer file and sizes; install in safe mode; install the guest tools from their disk; restart with acceleration. The service remembers the step, so the manager can be closed and opened again. You confirm yourself that a step is finished; in the last one the manager waits for the guest's first picture.
   - **Built with it:** change settings, take the installer out, save a state, go back to it, delete. Going back, deleting and replacing a saved state ask first. The guest tools' status is shown while a VM runs with acceleration.
   - **The viewer's bar: built** 2026-12-24, before the assistant, at your request: the VM's name, menus (Machine, View, Keys) and window buttons that look like the manager's. Checked on the hidden screen ([findings](../findings/tools-and-manager.md)), not yet on the real one. The light theme and the desktop's own button order followed 2026-12-30; both change while it runs.
   - **Finished** 2026-12-24 by its criterion: a stock Fedora went from its ISO to an accelerated desktop with the manager alone, and so did a Pop that never had guest tools ([findings](../findings/tools-and-manager.md)). On the hidden screen; the desktop's file chooser and the dark theme couldn't be tried there.
7. **Driver tables.** One script generates all tables for an NVIDIA release, including the NVKMS command number patch 0002 fixed by hand, and reports what changed. **Done** 2026-12-30: `scripts/driver-tables.py`; [how to use it](../driver-versions.md). It made the tables for 595.112.13.
8. **Package and releases, with no paid services.** One script on your computer builds in a container of an older distro (for glibc compatibility), runs the quick tests and makes the release files: first a tarball, then a `.deb`. QEMU keeps GTK for safe mode. Another command checks for new NVIDIA releases when you run it. No hosted CI.
   - **Done** 2026-12-30: `scripts/release.sh`, `scripts/nvidia-userspace.py releases`, and `nix/packages.nix` ([building](../building.md#packages)). The `.deb` was tried in clean containers of Ubuntu 24.04 and 26.04 ([findings](../findings/tools-and-manager.md)).
- **Tests on any desktop** (no number, can be done at any time). The test runner looks at which desktop you are on.
   - GNOME: as now, on the hidden GNOME screen, with its virtual monitor and simulated keys.
   - Any other: on your real desktop. The runner says so before the first window opens. No check turned out to need the hidden screen, so none is skipped.
   - Running the tests on KDE, Hyprland or COSMIC is then also how desklab gets tested there. No hidden screens for other desktops.
   - Keeping the screen awake works without GNOME's own tool: through logind, and the viewer asks the compositor.
   - **Built** 2026-12-30; tried on GNOME only.

## Later
9. **TUI** on the same API.
10. **Screen reader support in the manager** (Orca). Not a criterion for step 5 (decided 2026-12-24). GPUI has the basis for it on Linux; reading typed text was reported missing.
11. **Patches.** Offer QEMU 0001 and 0003 and virtio-nvgpu 0001 and 0002 upstream, after your review of each; keep the rest as a maintained fork.

## Done when
- 0.1: after a change between two supported host drivers, all four guests start and pass the smoke test with no manual step. An unsupported driver gives a clear message, and safe mode works.
- 0.2: a computer without compilers goes from the package to an accelerated Fedora guest using only the manager.
- The `desklab` command does everything the manager does, and works when the manager can't start.

## Risks
- GPUI Kit is young, builds on pre-1.0 GPUI, and needs Vulkan on the same GPU as the VMs. The API keeps it replaceable.
- The driver-change and GPU sleep tests affect your computer, so each needs an agreed time.
- Identical tables don't prove a release works: "supported" means the full tests passed on it.
- Until the command uses the service, two programs start VMs. They share one lock and the same state files, but every change to how a VM starts must be made in both.

## Not included
libvirt, a browser interface, remote hosts, device passthrough, Flatpak, prebuilt guest images, and closed NVIDIA kernel modules.

## Questions for you
- The service and the manager assume three things: closing the manager leaves VMs running, there is one saved state per VM, and a VM can't be renamed in 0.2. Is that right?
- Which drivers first? I suggest 595.112.07 only, then one more 595 release to prove the update path; that second one is needed to finish 0.1.
- Is a free public repository fine, with release files built on your computer and uploaded by hand? License advice: Apache-2.0 for our own code. It is permissive, includes a patent grant, and matches the viewer and GPUI Kit. QEMU patches and the guest module stay under their GPL licenses, and releases must come with that source. Choose GPL-3.0 instead only if you want modified versions that people distribute to stay open.
