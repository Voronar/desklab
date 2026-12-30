# Building desklab

For a new computer, start with [setup](setup.md).

```
nix develop                 # the shell with everything it needs
scripts/build.sh            # everything; see its header for the parts
scripts/build.sh viewer     # one part
```

It downloads QEMU and virtio-nvgpu at the revisions in `patches/sources`, applies `patches/`, and builds. An existing `upstream/<name>` is never overwritten; the build stops if it isn't exactly the pinned revision plus the patches.

The Nix shell builds into `build/nix/`; a shell without it builds into `build/` itself, so the two never mix. `./desklab`, the tests and the scripts use the builds of the shell they are started from (`DESKLAB_BUILD_TAG`). Disks, keys, logs and results are in `build/` for both. A running service replaces itself with a newer build; running VMs keep the programs they were started with.

## Changing upstream code
1. Edit `upstream/<name>` directly and build with `scripts/build.sh backend` (or `qemu`).
2. Put the change in a patch: a new one, or an updated last one.
3. `scripts/sources.sh check` must pass. It names every file that isn't covered by the patches.

When the messages between the guest's module and the backend change so that old and new don't understand each other, raise the protocol's number in `protocol/src/messages.rs` and `driver/virtio_gpu_nv.c`. A guest with another number then gets a clear message instead of a black screen.

A new NVIDIA driver version: [driver versions](driver-versions.md).

## Tests
`./desklab test quick` on every change; `cargo test` in `gpu/`, `service/` and `manager/` after changes there (`--manifest-path service/Cargo.toml --workspace --target-dir build/target-service`). The guests' tests are in the [README](../README.md#testing).

**The performance gate** (`./desklab test perf <guest>`) shows its window on your real screen and compares the guest with the same program on the host. It fails when the guest misses over 1 frame per 1000 more, or shows frames a whole frame later. An idle GPU lowers its clocks, which changes the result, so lock them first:
```
sudo nvidia-smi -lgc 1500,1500
./desklab test perf nixos
sudo nvidia-smi -rgc
```

**Tests that affect your computer** are never part of another run. Save your work first; they refuse to start without `HOST_MAY_CRASH=yes`:
- `scripts/host-lock-test.sh <guest>`: locks your session for a minute; you unlock it.
- `scripts/host-blank-test.sh <guest>`: turns the screens off until the GPU sleeps. The only earlier run ended with a restart of the computer ([findings](findings/robustness.md)).

## Packages
```
scripts/release.sh          # the quick tests, then the files below in build/release/
nix run                     # the manager, built from the same revisions and patches
nix run .#desklab -- list   # the command
nix run .#gpu -- check      # the GPU part alone
```

- `release.sh` builds in a container of Ubuntu 24.04 (needs Docker), so the files run there and on everything newer. It publishes nothing.
- There are two packages: `desklab-gpu`, the GPU part, which [other VM managers](gpu.md) can use alone, and `desklab`, which needs it. The tarball `desklab-<version>` contains both, `desklab-gpu-<version>` only the first.
- `scripts/install.sh <folder> [gpu|app]` puts a build into the installed layout, which `gpu/src/files.rs` and `service/api/src/paths.rs` describe. The `.deb`s and the tarballs are made with it.
- When a revision in `patches/sources` changes, `nix/packages.nix` needs its new hash.
- NVIDIA's libraries are in none of them; each computer downloads its own driver's.
- The version is the one in `service/cli/Cargo.toml`.
- **Before publishing:** the packages contain QEMU (GPL), so its source has to be offered with them, and desklab itself has no licence yet.
