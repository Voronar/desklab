# NVIDIA driver versions

How desklab learns a new release of NVIDIA's driver, and how that reaches the guests.

Struct sizes, field offsets and command numbers change between releases. The backend and the guest module therefore have a table per release. They use the one for the host's release, or else the nearest older one: a guest then usually works, but calls that only the newer release has are refused. The backend doesn't start on a release older than all tables.

**Not tested yet:** a real change of the host's driver. Only 595.112.07 has run. Other versions were imitated by editing the version in a throwaway guest and by changing the disk's contents.

## If you only update the host's driver

1. Restart the computer. Until then the old kernel module runs with the new libraries, and `desklab up` can fail to collect them.
2. Run `./desklab up <guest>`. For a release that is unknown, or known but not tested, it prints a note and starts anyway.

The guests need nothing. More in [setup](setup.md#when-the-hosts-nvidia-driver-changes).

## Adding a release

Where upstream's [`gen/README.md`](https://github.com/nestrilabs/virtio-nvgpu/blob/90b3ce40a976732b081e0fd273104ff4f506d3b2/gen/README.md) says "each generator", we run five of the seven; [the other two](#the-two-other-generators) are below. The example is 620.85.02; steps 1 and 3 were tried with it in a scratch copy, up to `cargo test -p abi`.

### 1. Generate the tables

Needs Python 3, a C compiler and `rustfmt` (without it the tables come out unformatted).

```
v=620.85.02; id=v${v//./_}
git clone --depth 1 --branch $v https://github.com/NVIDIA/open-gpu-kernel-modules.git upstream/ogkm-$v
cd upstream/virtio-nvgpu/gen
for t in rmctrl rmallow uvm osdesc vidmem; do
  python3 ${t}_extract.py --ogkm ../../ogkm-$v --version $v > src/$t/$id.rs || echo "$t FAILED"
done
python3 rmctrl_extract.py --lang c --ogkm ../../ogkm-$v --version $v > ../driver/rmctrl/$id.h
```

The scripts print to stdout, so one that stops leaves an empty or partial file. It stops on purpose when the release has something it can't classify: read its message, update the script, run it again. "refused" and "left out" lines are normal.

Register the files, always in ascending order of version:

| File | What to add |
|---|---|
| `gen/src/{rmctrl,rmallow,uvm,osdesc,vidmem}/mod.rs` | `pub mod v620_85_02;` and an entry in the list of profiles |
| `driver/nvgpu_rmctrl.h` | the `#include`, and `NVGPU_RMCTRL_TABLE(620, 85, 2, v620_85_02)` |

### 2. Check what isn't generated

**The NVKMS command "register surface".** Its number is its position in `enum NvKmsIoctlCommand`, in `src/nvidia-modeset/interface/nvkms-api.h`. Count from 0:

| Releases | Number |
|---|---|
| up to 570.195.03 | 16 |
| 570.207 to 610.57.04 | 17 |
| 615.71.09 to 621.73.07 | 16 |

(From NVIDIA's source: every tag from 535.43.02 to 575.64.05, a selection of the later ones.)

The code has it twice, and both must agree:
- Backend: `nvkms_register_surface_cmd` in `device/src/nvidia/mod.rs`, by the host's version. Add the release to the test below it.
- Module: `nvgpu_nvkms_register_surface_cmd` in `driver/nvgpu_rmctrl.h`, by the version of the table in use.

Both say 17 from 580 up to 615. **That is wrong for 570.211.01 and 575.x**, which get 16; fix both functions before adding one of those. In the same header, `planes[0].u` of `struct NvKmsRegisterSurfaceRequest` must still be at byte 16 (`NVKMS_SURFACE_FD_OFFSET`, `NVGPU_NVKMS_SURFACE_FD_OFFSET`).

**Our fence and display patches** have NVIDIA's numbers and structs written into them. Compare these with the last release that works:

| In NVIDIA's source | Used by |
|---|---|
| `kernel-open/nvidia-drm/nv_drm_common_ioctl.h` (580: `nvidia-drm-ioctl.h`): the four `SEMSURF_FENCE_*` commands and their structs | fences: `driver/virtio_gpu_nv.c`, `device/src/fence.rs`, `device/src/nvidia/ioctl.rs` |
| the same file: `struct drm_nvidia_get_dev_info_params` | fences (`supports_*`) and display (page kind and generation, for the modifiers) |
| `src/nvidia-modeset/kapi/interface/nvkms-kapi-private.h`: `NvKmsKapiPrivImportSemaphoreSurfaceParams` | fences |

The DRM commands and structs are the same in 580.178.04, 595.112.07, 615.71.09 and 620.73.04.

### 3. Test the tables

In `upstream/virtio-nvgpu`:

```
cargo test -p abi                  # the tables, against each other and their neighbours
cargo test -p device nvkms_cmd     # the NVKMS number; not part of abi
```

Some tests name the nearest older release for a made-up version, such as 600.0.0. A new table just below such a version changes the expected answer. The same goes for `tests/test_cli.py` and the tests in `service/src/driver.rs`.

### 4. Save it as a patch

Put the changes to `upstream/virtio-nvgpu`, new files included, in a new last patch in `patches/virtio-nvgpu/`, as in [building](building.md#changing-upstream-code). `scripts/sources.sh check` must pass.

### 5. Tell desklab about it

Add the release to `TABLES` in `cli/driver.py` and `service/src/driver.rs`, in ascending order; in Rust, also raise the array's length. Then:

```
./desklab test quick
cargo test --locked --manifest-path service/Cargo.toml --target-dir build/target-service
```

The first compares the Python list with `nvgpu_rmctrl.h`, the second the Rust lists with the Python ones. `test quick` doesn't run the service's tests.

### 6. Try it on a host with that driver

```
scripts/build.sh backend
./desklab test full
```

Shut down running guests first: the backend is started with the guest, and tests need all guests off. Without names, `test full` takes every guest in `guests/`, so all must be installed. It updates the module in the real guests first, then tests throwaway copies.

Only when the full tests pass on all guests, add the release to `TESTED`, in both files.

### The two other generators

- `nvabi_gen.py` makes `gen/src/versions/`, the sizes of the basic calls, from gVisor's source instead of NVIDIA's. Upstream has these for 535.129.03, 580.178.04 and 595.71.05 only; newer releases, 595.112.07 included, use the last.
- `nvgpu_gen.py` makes `driver/gen/`: allocation sizes and command rewrites for the module. It is one set for all releases, made from 595.58.03. Running it again changes the module for every release.

If a call fails only on the new release although its tables are right, look here.

## How it reaches the guests

`desklab up` makes the guest tools disk for the driver that runs now and attaches it as a CD. It has NVIDIA's libraries, copied from the host, and the guest module's source.

| | Fedora, Pop!_OS | NixOS |
|---|---|---|
| **Libraries**: exactly the host's version, new with every driver change | used straight from the disk | copied from the disk at the start, when it changed |
| **Module**: new only when its source changed, as with a new table | built in the background, used from the next start | `./desklab switch nixos <desktop>` |

Until the guest runs the new module, it uses the nearest older table it has. The backend is on the host and has the new one at once.
