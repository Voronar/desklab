# Plan: make desklab's GPU path reusable by other VM managers

Started 2026-12-30 on the branch `gpu-kit`, with the defaults at the end of this page. Finish of 0.1: [its own plan](2026-12-23-desklab-0.1.md).

## Where it stands (2026-12-30)
- **Done:** steps 1-8 ([results](../findings/tools-and-manager.md#the-gpu-part-on-its-own-2026-12-30), [how to use it](../gpu.md)). Nothing is committed or published.
- **Step 9 waits for you:** QEMU's rules leave its texts to you, see there.
- **Then yours to decide:** merging after 0.1 is tagged, and whether to open an issue at BoxCraft.
- **Not tested:** the speed of two VMs at once; BoxCraft's own window with the new choice (it compiles; the guest was started with its command); a NixOS host.

## Comparison with BoxCraft and recommendation
- **BoxCraft** is a general VM manager for Linux, Windows and macOS hosts. For 3D on Linux it uses QEMU's VirGL/Venus, copies each frame back from the GPU and shows it over VNC. Its docs say 3D doesn't start on the NVIDIA GPU they tried.
- **Ours** runs NVIDIA's own driver in the guest and shows frames without copies: about 118-120 fps here (KDE 105-119), against 30-45 fps with VirGL/Venus on the same computer. The price: only NVIDIA hosts and Linux guests, a guest module, and a patched development version of QEMU.
- **Keep desklab independent**, as the tool for trying Linux desktops and the place where the GPU path is tested. Don't merge it into BoxCraft: they ship unmodified QEMU, forbid `unsafe` code, bar contributors from reading GPL source (our guest module is GPL), and their open GPU request is for Windows guests, which we can't serve.
- **Do split out the GPU path** as separate programs that any QEMU-based manager can start. BoxCraft could then offer it as an optional "NVIDIA" display.

## Steps
1. **New crate `gpu/` (`desklab-gpu`, library and command).** Move in the driver check (`service/src/driver.rs`), the libraries and guest tools disk (`tools.rs`), and the backend's start and status (from `supervisor.rs`). It knows no VM names, desklab folders or API types; `service/` becomes its first user, with no change in behaviour.
2. **A command other managers can call,** with JSON output:
   - `check`: can this host do it, and if not, why;
   - `disk`: write the guest tools disk to a file of the caller's (at first it named the one in the cache, which a newer one could replace);
   - `run`: start the backend for one VM, print the QEMU arguments and sockets to use, then report events until QEMU is gone.
3. **Status without reading logs.** The backend reports module, protocol, library version and first frame on a descriptor that it inherits (`--status-fd`, patch 0020; simpler in its sandbox than a socket, and the reader sees at once when the backend is gone), replacing the log parsing in `supervisor.rs`.
4. **Viewer for any manager.** Window title and app ID become options (now fixed to "desklab" in `viewer/src/main.rs`). Document the frame protocol (`dlp.h`) and its version rules, so that others can write their own viewer.
5. **Several VMs at once in the GPU part.** Today making a new tools disk deletes the old ones, which is only safe with one VM. desklab itself keeps its one-VM limit.
6. **Its own package** (tarball, `.deb`, Nix): patched QEMU, backend, viewer and guest tools. The desklab package depends on it.
7. **Proof 1:** a short example script boots a prepared guest with acceleration, without `desklab-service`.
8. **Proof 2:** a local BoxCraft branch with an "NVIDIA" display that calls `desklab-gpu` and opens our viewer beside its console. Nothing is published. If it needs more than a small adapter, fix the interface first.
9. **Upstream, after your review:** the QEMU patches first (config size and shared memory, device reset), as they decide whether others can ever use a stock QEMU; then the virtio-nvgpu ones.
   - **QEMU's rules on AI** (`docs/devel/llm-usage.rst` there) decide how: small AI-assisted fixes are allowed when disclosed with an `AI-used-for:` line, large ones aren't. You must write the commit messages, the cover letter and all replies yourself, and be able to explain each change. So there are no drafts of those here.
   - What is worth sending, from `patches/qemu`: 0001 is two changes (the 4 KiB device config; back-end mappings kept out of the memory table), 0003 is two (passing on a reset; a crash when the back-end asks for a mapping after the stop). The crash fix stands alone and is the easiest first one. Each needs the "desklab:" comments removed and a test. 0002 is only for our builds, and 0004 hasn't been tried on a sleeping GPU.

## Checks
- After steps 1-5 together: quick tests, service tests, and `desklab test full` on all four guests, on the private desktop.
- After step 6: the packages in clean containers. Proofs 1 and 2 also run on the private desktop.

## Not included
AMD or Intel GPUs, Windows guests, embedding our frames inside BoxCraft's own console, libvirt support.

## Decisions (you started the plan with these defaults, 2026-12-30)
- **Timing:** work on a branch and merge after 0.1 is tagged, so the open 0.1 tests run on today's code.
- **Name:** `desklab-gpu`.
- **Contact with BoxCraft:** none until proof 2 works; then you open an issue there, asking first whether their GPL rule allows our contribution.
