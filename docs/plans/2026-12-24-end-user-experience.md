# Plan: desklab for end users (guest tools, manager, packages)

On approval this becomes `docs/plans/2026-12-24-end-user-experience.md`, linked from the 0.1 plan.

**Goal:** install one package, open the manager, create a VM from an ISO and get an accelerated desktop, with nothing compiled on the host. A driver or kernel update never leaves an unexplained black screen.

**Starting point:** the backend and guest module already choose their NVIDIA tables at run time. Only the guest's NVIDIA libraries must match the host exactly, and only the guest module needs compiling, for the guest's kernel.

## 0.1: guests that survive updates (still in Python)
1. **Version checks at `desklab up`.** Compare the host driver with the supported list and with what the guest last used; on a mismatch, say what to do. Add `up --safe`: virtio-vga in QEMU's own window, no acceleration.
   - **Done** 2026-12-24: tested on all four guests with `desklab test safe` and `test smoke`. An unknown newer driver gets a note, not a refusal, as in [the driver versions plan](2026-12-24-nvidia-versions-and-nix.md). Not tried with a real driver change: the mismatch was made by editing the version in a throwaway guest.
2. **Guest tools disk.** A read-only ISO with the host's NVIDIA libraries, the EGL files, the module source and an installer. `desklab up` makes it for the host's current driver, keeps it, and attaches it as a CD at every start, in safe mode too.
   - **First install:** start with `--safe`, open the disk in the guest and run its installer once. No SSH, no key, no change to `sudo`.
   - **Every start:** a boot service mounts the disk and uses the libraries straight from it, so a host driver update needs no step in the guest. If a distro blocks that (SELinux), the service copies them instead.
   - **Module:** DKMS builds it for the guest's kernel, so the first install and kernel updates need a compiler and headers from the distro. When the disk brings newer source, it is rebuilt in the background and used from the next start.
   - **Fedora works** (2026-12-24), GNOME and KDE: first install from the disk on a stock GNOME, and a KDE guest moved over from the SSH install. The libraries run straight from the disk without SELinux denials. A changed disk needs no step in the guest; only a real driver change is untried.
   - Fedora first, then Pop, then NixOS through `guest-tools.nix`, replacing the pinned driver version. The old way over SSH stays until all have moved.
   - Libraries come from the host at first. Then from the driver file NVIDIA publishes (`.run`, unpacked, never installed), so that every host, NixOS included, gives the same files.
3. **The host knows without SSH.** The backend reports what `up` needs, and SSH becomes optional: for `desklab ssh`, the tests and unattended installs.
   - Ready: the guest's module has connected, and the first frame has arrived.
   - Protocol: the module and the backend each report a version; a mismatch gives a clear message.
   - Libraries: NVIDIA's libraries check their version with the driver when a program starts, and that call passes through the backend, which could report a mismatch. To be confirmed.
   - Shutdown by the virtual power button (works on Fedora GNOME; the others need a test).
   - Then the SSH check that step 1 added to `up` goes away.

## 0.2: service, manager and package
4. **Service and API.** Move `cli/vm.py` into a Rust service that runs as your user and starts on demand. JSON over HTTP on a Unix socket, plus an event stream; no network port.
   - Each VM keeps its own supervisor, so a service crash doesn't stop it.
   - VMs and settings move from `build/` to your user folders, and can be created through the API instead of per-distro scripts.
   - The `desklab` command becomes the first client, and the tests go through it.
5. **GPUI Kit trial.** One screen: the VM list with start and stop, on the private test desktop. Check idle video memory and smoothness while a guest runs. If it fails: Slint, or a web page.
   - **Passed** 2026-12-24 on the hidden screen: 62 MiB of video memory, no measurable effect on a guest's frame rate ([findings](../findings/tools-and-manager.md)). Not tried on the real screen.
6. **Manager.** VM list; "New VM" assistant (ISO, safe mode install, guest tools, restart with acceleration); settings; driver and guest tools status; reset. VMs open in our own viewer, which gets a small toolbar.
7. **Driver tables.** One script generates all tables for an NVIDIA release, including the NVKMS command number patch 0002 fixed by hand, and reports what changed.
8. **Package and releases, with no paid services.** One script on your computer builds in a container of an older distro (for glibc compatibility), runs the quick tests and makes the release files: first a tarball, then a `.deb`. QEMU keeps GTK for safe mode. Another command checks for new NVIDIA releases when you run it. No hosted CI.
- **Tests on any desktop** (no number, can be done at any time). The test runner looks at which desktop you are on.
   - GNOME: as now, on the hidden GNOME screen, with its virtual monitor and simulated keys.
   - Any other: on your real desktop. The runner says so before the first window opens, and skips checks that need the hidden screen, listing them as skipped.
   - Running the tests on KDE, Hyprland or COSMIC is then also how desklab gets tested there. No hidden screens for other desktops.
   - Keeping the screen awake must work without GNOME's own tool.

## Later
9. **TUI** on the same API.
10. **Screen reader support in the manager** (Orca). Not a criterion for step 5 (decided 2026-12-24). GPUI has the basis for it on Linux; reading typed text was reported missing.
11. **Patches.** Offer QEMU 0001 and 0003 and virtio-nvgpu 0001 and 0002 upstream, after your review of each; keep the rest as a maintained fork.

## Done when
- 0.1: after a change between two supported host drivers, all four guests start and pass the smoke test with no manual step. An unsupported driver gives a clear message, and safe mode works.
- 0.2: a computer without compilers goes from the package to an accelerated Fedora guest using only the manager.
- The `desklab` command does everything the manager does, and works when the manager can't start.

## Risks
- GPUI Kit 1.0 is days old, builds on pre-1.0 GPUI, and needs Vulkan on the same GPU as the VMs. The API keeps it replaceable.
- The driver-change and GPU sleep tests affect your computer, so each needs an agreed time.
- Identical tables don't prove a release works: "supported" means the full tests passed on it.
- Fedora's SELinux may need special mount options for the libraries; tried first in step 2.

## Not included
libvirt, a browser interface, remote hosts, device passthrough, Flatpak, prebuilt guest images, and closed NVIDIA kernel modules.

## Questions for you
- Which drivers first? I suggest 595.112.07 only, then one more 595 release to prove the update path; that second one is needed to finish 0.1.
- Is a free public repository fine, with release files built on your computer and uploaded by hand? License advice: Apache-2.0 for our own code. It is permissive, includes a patent grant, and matches the viewer and GPUI Kit. QEMU patches and the guest module stay under their GPL licenses, and releases must come with that source. Choose GPL-3.0 instead only if you want modified versions that people distribute to stay open.
