# Plan: desklab for end users (guest tools, manager, packages)

On approval this becomes `docs/plans/2026-12-24-end-user-experience.md`, linked from the 0.1 plan.

**Goal:** install one package, open the manager, create a VM from an ISO and get an accelerated desktop, with nothing compiled on the host. A driver or kernel update never leaves an unexplained black screen.

**Starting point:** the backend and guest module already choose their NVIDIA tables at run time. Only the guest's NVIDIA libraries must match the host exactly, and only the guest module needs compiling, for the guest's kernel.

## 0.1: guests that survive updates (still in Python)
1. **Version checks at `desklab up`.** Compare the host driver with the supported list and with what the guest last used; on a mismatch, say what to do. Add `up --safe`: virtio-vga in QEMU's own window, no acceleration.
2. **Guest tools disk.** A read-only ISO with the module source, the host's NVIDIA libraries, the EGL files and an installer; cached per driver version, attached at every start.
   - Fedora and Pop: a boot service uses the libraries from the disk, and DKMS rebuilds the module only when needed.
   - First install: start with `--safe` and run the installer from the disk.
   - NixOS: the same disk through `guest-tools.nix`, replacing the pinned driver version.
3. **Module and backend handshake.** Both report a protocol version; a mismatch gives a clear message.

## 0.2: service, manager and package
4. **Service and API.** Move `cli/vm.py` into a Rust service that runs as your user and starts on demand. JSON over HTTP on a Unix socket, plus an event stream; no network port.
   - Each VM keeps its own supervisor, so a service crash doesn't stop it.
   - VMs and settings move from `build/` to your user folders, and can be created through the API instead of per-distro scripts.
   - The `desklab` command becomes the first client, and the tests go through it.
5. **GPUI Kit trial.** One screen: the VM list with start and stop, on the private test desktop. Check idle video memory, smoothness while a guest runs, and a Linux screen reader. If it fails: Slint, or a web page.
6. **Manager.** VM list; "New VM" assistant (ISO, safe mode install, guest tools, restart with acceleration); settings; driver and guest tools status; reset. VMs open in our own viewer, which gets a small toolbar.
7. **Driver tables.** One script generates all tables for an NVIDIA release, including the NVKMS command number patch 0002 fixed by hand, and reports what changed.
8. **Package and releases, with no paid services.** One script on your computer builds in a container of an older distro (for glibc compatibility), runs the quick tests and makes the release files: first a tarball, then a `.deb`. QEMU keeps GTK for safe mode. Another command checks for new NVIDIA releases when you run it. No hosted CI.

## Later
9. **TUI** on the same API.
10. **Patches.** Offer QEMU 0001 and 0003 and virtio-nvgpu 0001 and 0002 upstream, after your review of each; keep the rest as a maintained fork.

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
