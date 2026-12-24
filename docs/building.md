# Building desklab

For a new computer, start with [setup](setup.md).

```
scripts/build.sh            # everything; see its header for the parts
scripts/build.sh viewer     # one part
```

It downloads QEMU and virtio-nvgpu at the revisions in `patches/sources`, applies `patches/`, and builds into `build/`. An existing `upstream/<name>` is never overwritten; the build stops if it isn't exactly the pinned revision plus the patches.

## Changing upstream code
1. Edit `upstream/<name>` directly and build with `scripts/build.sh backend` (or `qemu`).
2. Put the change in a patch: a new one, or an updated last one.
3. `scripts/sources.sh check` must pass. It names every file that isn't covered by the patches.

A new NVIDIA driver version: [driver versions](driver-versions.md).

Host packages and drivers: [setup](setup.md), or `scripts/check-host.sh`.
