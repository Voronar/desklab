# NVIDIA driver versions

How desklab learns a new release of NVIDIA's driver, and how that reaches the guests.

Struct sizes, field offsets and command numbers change between releases. The backend and the guest module therefore have a table per release. They use the one for the host's release, or else the nearest older one: a guest then usually works, but calls that only the newer release has are refused. The backend doesn't start on a release older than all tables.

**Not tested yet:** a real change of the host's driver. Only 595.112.07 has run. Other versions were imitated by editing the version in a throwaway guest and by changing the disk's contents. The releases with tables of their own are in `service/drivers.txt`; that is the only list.

## If you only update the host's driver

1. Restart the computer. Until then the old kernel module runs with the new libraries. VMs work, since they have libraries of their own, but new GPU programs on the host don't, the manager included.
2. Run `./desklab up <guest>`. It downloads NVIDIA's libraries for the new release. For a release that is unknown, or known but not tested, it prints a note and starts anyway.

The guests need nothing. More in [setup](setup.md#when-the-hosts-nvidia-driver-changes).

## Adding a release

The example is 620.85.02.

### 1. Make and check the tables

```
scripts/nvidia-userspace.py releases        # which releases have no tables
scripts/driver-tables.py --apply 620.85.02 > patches/virtio-nvgpu/<next number>-abi-tables-620.85.02.patch
scripts/sources.sh check virtio-nvgpu
```

It fetches NVIDIA's source, runs five of upstream's seven generators ([the other two](#the-two-other-generators)), registers their files, runs the tests, and says what changed since the nearest release. It also compares what no generator covers:
- **the number of the NVKMS command "register surface",** its position in `enum NvKmsIoctlCommand`, which the backend and the guest module each work out from the host's release;
- **the fence, buffer and display interfaces** whose numbers and structs our patches have written into them.

If something doesn't fit, it says what to do and leaves `upstream/` alone. Without `--apply` it only prints the patch.

| Releases | Number of "register surface" |
|---|---|
| up to 570.195.03 | 16 |
| 570.207 to 610.57.04 | 17 |
| 615.71.09 to 621.73.07 | 16 |

(From NVIDIA's source: every tag from 535.43.02 to 575.64.05, a selection of the later ones.)

### 2. Tell desklab about it

Add the release to `service/drivers.txt`, in ascending order. Some tests name the nearest older release for a made-up version, and a new table can change that answer: `tests/test_cli.py` and the tests in `service/src/driver.rs`. Then:

```
scripts/build.sh backend service
./desklab test quick
cargo test --workspace --manifest-path service/Cargo.toml --target-dir build/target-service
```

### 3. Try it on a host with that driver

```
./desklab test full
```

Shut down running guests first. Without names, `test full` takes every guest in `guests/`, so all must be installed. It updates the module in the real guests first, then tests throwaway copies. Only when the full tests pass on all guests, add `tested` behind the release in `service/drivers.txt`.

**In the first guest on 620.73.04 or newer,** look for "unhandled nvidia-drm ioctl" in the guest's kernel log. That release has two new commands (`SEMSURF_EXPORT_TO_SYNCOBJ_POINT`, `SYNCOBJ_GET_SYNCFD`), which our module refuses; whether NVIDIA's libraries need them isn't known.

### The two other generators

- `nvabi_gen.py` makes `gen/src/versions/`, the sizes of the basic calls, from gVisor's source instead of NVIDIA's. Upstream has these for 535.129.03, 580.178.04 and 595.71.05 only; newer releases, 595.112.07 included, use the last.
- `nvgpu_gen.py` makes `driver/gen/`: allocation sizes and command rewrites for the module. It is one set for all releases, made from 595.58.03. Running it again changes the module for every release.

If a call fails only on the new release although its tables are right, look here.

## How it reaches the guests

The service makes the guest tools disk for the driver that runs now and attaches it as a CD at every start. It has the guest module's source and NVIDIA's libraries, taken from the installer that NVIDIA publishes (`scripts/nvidia-userspace.py`): checked against NVIDIA's checksum, unpacked, never run. So every host gives a guest the same files, NixOS and Ubuntu alike.

| | Fedora, Pop!_OS | NixOS |
|---|---|---|
| **Libraries**: exactly the host's version, new with every driver change | used straight from the disk | copied from the disk at the start, when it changed |
| **Module**: new only when its source changed, as with a new table | built in the background, used from the next start | `./desklab switch nixos <desktop>` |

Until the guest runs the new module, it uses the nearest older table it has. The backend is on the host and has the new one at once.

The backend reports which release's libraries programs in the guest use, and the module's protocol number. If they don't fit, the VM's `problem` says so, in the manager and in `desklab up`.
