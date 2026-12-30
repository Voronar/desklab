# Plan: any supported NVIDIA driver, and `nix develop` instead of apt

**My view:** do both, driver first. Nix suits this repo: the NixOS guests already use it, and the viewer and backend link only to libc. The flake can't supply the host's kernel, NVIDIA driver, `/dev/kvm` access or desktop session, so `check-host.sh` stays for those.

**Status (2026-12-30):** sections 1, 2 and 4 are built; section 3 needs your NixOS computer. Details are marked below.

## 1. Remove the fixed driver version
- `check-host.sh` and `guest-tools-install.sh` use the running driver. Own tables: go. Only older tables: warn, since the backend then refuses some calls. Older than 535.129.03: stop. Open kernel modules stay required.
- Own tables today: 535.129.03, 580.178.04, 595.71.05, 595.104.02, 595.112.07, 615.71.09, 620.73.04. Our own patches have only run on 595.112.07.
- Take the guests' NVIDIA libraries from NVIDIA's installer for the host's version, checked against NVIDIA's checksum, not from the host's `/usr`. NixOS alters its copies to point into `/nix/store`, which breaks programs like `nvidia-smi` in Fedora and Pop. This is a 400-550 MB download per version, kept in `build/`.
- The EGL platform files come from the same installer. Fedora and Pop keep today's choice of files.
- ~~`nix/guest-tools.nix` reads version and hash from a small file that `nixos-stage.sh` writes at each deploy.~~ Not needed: NixOS guests copy the libraries from the guest tools disk.
- Compare the NVIDIA interfaces our patches use (fences, buffers, display) between 595.112.07 and your NixOS version, from NVIDIA's public source. **Done** for 620.73.04: the same, except two new commands ([findings](../findings/gpu-in-a-guest.md)).
- **All of this section is done** 2026-12-30, and `scripts/driver-tables.py` makes the tables for further releases.

## 2. Development shell
- Add `flake.nix` at the top level, with the nixpkgs revision `nix/flake.lock` already pins. `nix/` stays separate because it is copied into guests.
- It provides the compilers, Rust, Python, QEMU's libraries, UEFI firmware, xorriso and a stock QEMU for installs. `nix develop`, then `scripts/build.sh`, as now.
- Replace the fixed `/usr/share` paths (firmware, Wayland protocols, pip) with variables the shell sets.
- **Test tools for guests** (`wlsync`, `presenter`): a normal Nix build won't start in Fedora or Pop. Build them for the standard loader and an older glibc. I'd try this first, as it's the least certain part.
- **On Ubuntu**, Nix programs don't find the NVIDIA driver, so the shell points our Vulkan test tools at the libraries from step 1, and the private test screen keeps using Ubuntu's GNOME. On NixOS, GNOME comes from the shell.
- Nix builds go in new folders under `build/`. Your guest disks, SSH key and current build stay.
- Remove the apt list from `check-host.sh` and `docs/setup.md`, and describe the NixOS host settings instead. The old `exp*` scripts and `fetch-debs.py` stay as they are.
- **Built** 2026-12-30: `flake.nix`, `nix/dev/shell.nix`; builds go to `build/nix/`. Tried on Ubuntu, from an empty copy too. The NixOS settings in [setup](../setup.md) are untested.

## 3. Prove it
- Here, on 595.112.07: quick tests, then the smoke test on all four guests, built only from `nix develop`.
- **To do,** on NixOS: clone, `nix develop`, build, then a NixOS guest and a Fedora guest. Fixes for that driver go in new patches.

## 4. Packages
- **Nix packages:** the flake builds our patched QEMU, the backend, the viewer and the `desklab` command, from the revisions in `patches/sources` plus `patches/`. `nix run` then starts desklab without `scripts/build.sh`, which stays for working on the code.
- **`.deb` for users without Nix:** the same parts plus the guest module's source, built in a container of an older Ubuntu so it runs on newer ones too. NVIDIA's libraries aren't in it; they are downloaded for the user's driver, as in step 1.
- Installed copies can't write next to their own files, so they keep disks, keys and logs in the user's folders. A clone of the repository keeps using `build/`.
- Check: a NixOS guest starts from the Nix package, and a Fedora guest from the `.deb` on an Ubuntu without Nix or compilers. **Done** 2026-12-30, the NixOS guest from the Nix package on Ubuntu, without a window; a NixOS host is to do. The Fedora guest ran in a container with the GPU's devices ([findings](../findings/tools-and-manager.md)).

## Not included
The background service and graphical manager, which are in the end-user plan. The packages have them by now. Steps 1 and 4 here also cover parts of steps 1, 2, 4 and 8 there.

## Decisions
- *Settled for now:* the NixOS computer is assumed to run **620.73.04**, the default in our pinned nixpkgs, which has its own tables. GPU and desktop are still open. If it ends up on 580.196.07, which has no tables, I'd generate them first.
- **Decided:** Nix is the only supported way to develop, on Ubuntu too, for easier maintenance.
