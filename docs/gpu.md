# desklab-gpu: the GPU part, for any VM manager

A QEMU guest with Linux renders on this computer's NVIDIA GPU, which the host keeps using, and its frames reach a host window without copies. `desklab-gpu` is that part of desklab as separate programs. desklab's own service uses it as a library (`gpu/src`); others start the command. [`examples/gpu-vm.py`](../examples/gpu-vm.py) is a small VM manager built on it.

## What it needs
- **Host:** Linux on x86-64, KVM, an NVIDIA GPU with the open kernel modules ([releases](driver-versions.md)), a Wayland desktop for the window.
- **QEMU:** the one that comes with it, for now. Upstream QEMU lacks three things (`patches/qemu`): a device config of 4 KiB, shared memory mappings that don't count as guest memory, and passing device resets on.
- **Guest:** Linux with the guest tools: a kernel module, and NVIDIA's libraries of exactly the host's version. Both are on the guest tools disk. The first time, start the guest with an ordinary display adapter and run the disk's installer; after that it keeps itself current.
- **Trust:** the guest is one you trust. The backend filters what it asks of the driver, but this isn't isolation ([upstream's words](https://github.com/nestrilabs/virtio-nvgpu/blob/main/SECURITY.md)).

## The command
JSON on stdout, one object per line, each with an `event`. New events and fields can appear; ignore those you don't know. An `error` is the last line, and the command then exits with 1.

- **`desklab-gpu check`** says whether it works here: `{"event": "check", "ready": true, "driver": {"version", "level", "message"}, "libraries": true, "problem": null}`. `level` is `ok`, `note` (untested, may work) or `stop`. `libraries: false` means that the next `disk` or `run` downloads about 400 MB from NVIDIA.
- **`desklab-gpu disk --output FILE`** writes the guest tools disk for this driver to `FILE`, an ISO of about 550 MB that is then yours: nothing here changes or removes it, and it doesn't follow the driver's updates. An older `FILE` is replaced; a VM that has that one open keeps it. Prints its `path`. Use it for a guest without the GPU; `run` brings a disk itself.
- **`desklab-gpu run --dir DIR --memory-mib N`** serves the GPU to one VM. `DIR` is a folder for that VM alone, made if missing; it holds two sockets and the backend's log. A socket's path has room for 107 bytes, so take a short one, such as `$XDG_RUNTIME_DIR/<your program>/<VM's id>`. Further options: `--vram-mib` (default 6144), `--caps` (default `graphics,video,utility`), `--no-disk`.

All take `--cache DIR`, for NVIDIA's libraries and the disks (default `~/.cache/desklab-gpu`).

## A VM, step by step
1. Start `run` and read lines until `ready`. `progress` lines may come first, during a download.
2. Start QEMU with what `ready` says under `qemu`:
   - `program`, and `-L data` when `data` isn't null;
   - append `machine` to your `-machine`, and `accel` to your `-accel kvm`;
   - add all of `args`, after your own devices with fixed places, as they take free ones: the memory, the GPU and the guest tools disk. Your `-m` must be `--memory-mib`;
   - no other display adapter (`-vga none`), or the guest's desktop may choose that one;
   - keep the order of devices from start to start, as it decides their addresses in the guest.
3. Open the window: `viewer.program` with `viewer.args`, on the user's desktop. Useful options: `--title`, `--window-title`, `--app-id` (your .desktop file), `--qmp SOCKET` for keys and pointer (a QMP socket that nothing else uses; the guest needs a keyboard and a tablet), `--agent SOCKET` for a clean shutdown. It can be closed and opened again while the VM runs. Or [write your own](frame-protocol.md).
4. Go on reading:
   - `guest`: `module` (the guest tools' module has connected), `libraries` (the release in use there), `first_frame`;
   - `problem`: the guest can't use the GPU, with a `code` (`protocol_mismatch`, `libraries_mismatch`) and a `message` for people;
   - `ended`: `run` is over, and with it the guest's GPU. `reason` is `disconnected` (QEMU closed its connection to the GPU, as when it ends) or `stopped` (`run` got a signal; this can come before `ready`). It says nothing about the VM: whether that runs, ask QEMU, by its process or QMP. Reasons can be added too.

`run` ends by itself when QEMU does; a restart inside the guest doesn't end it, a new QEMU process needs a new `run`. If QEMU fails before it has connected to the GPU, end `run` yourself. SIGTERM ends it; a VM that is running then goes on without its GPU, and its picture stands still. Whatever ends it, the backend goes with it. If your program can go away while its VMs run, start `run` in a session of its own (`setsid`); it doesn't mind when nobody reads its output any more.

**Error codes:** `driver_missing`, `driver_unsupported`, `driver_closed_modules`, `no_kvm`, `not_installed`, `tools_disk_failed`, `in_use` (another VM has this `DIR`), `start_failed`, `gpu_lost` (the backend failed after `ready`; the VM may still run).

## Several VMs
Each has its own `run` and `DIR`; video memory is shared, so mind `--vram-mib`. The disk in `ready` stays as long as that `run`, and QEMU keeps the one it has open; don't use its path later. Two at once, NixOS and Fedora KDE, each had its picture, and ending one left the other alone; their speed together wasn't measured. desklab itself still runs one VM at a time.

## Packages
`desklab-gpu_<version>_amd64.deb`, `desklab-gpu-<version>-x86_64.tar.zst` and `nix run .#gpu` ([building](building.md#packages)). Installed, the programs are in `lib/desklab-gpu` and the data in `share/desklab-gpu`; `DESKLAB_GPU_LIB` and `DESKLAB_GPU_SHARE` name other folders.
