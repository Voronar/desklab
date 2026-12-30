# The service and its API

`desklab-service` runs the VMs. The `desklab` command, the manager and the tests are its clients, and none of them can do something the others can't. Code: `service/` (the service and the VMs' supervisor), `service/api` (the types, where files are, and a client; used by all three), `service/cli` (the command), `cli/guest.py` (the tests' small client).

## Shape

```
desklab command ─┐
manager ─────────┼─ HTTP + JSON on a Unix socket ─ service ─┬─ supervisor (VM a) ─ backend, QEMU, viewer
tests ───────────┘                                          └─ supervisor (VM b) ─ ...
```

- **One service per user**, running as that user, never as root. The socket is `$XDG_RUNTIME_DIR/desklab/api.sock` with mode 0600, and the service refuses other user ids. No network port, so no passwords or tokens.
- **Starts on demand.** The `.deb` brings a systemd user socket for it; otherwise the first client starts it. It exits after 10 idle minutes when no VM runs and nobody listens.
- **Updates itself.** When its program file has been replaced and it isn't in the middle of something, it becomes the new version, with the same process and socket. A call that comes meanwhile only waits; those who listen to events connect again.
- **A VM doesn't depend on it.** As today, each VM has its own supervisor process and a state file. If the service crashes or is updated, the VM goes on, and the next service finds it by those files.
- **The service only remembers what is on disk.** Settings are files a person can read and edit.

## Calls

All paths start with `/v1`. New fields can appear at any time and clients ignore those they don't know; anything else that changes needs `/v2`.

| Call | Does |
|---|---|
| `GET /host` | Can this computer run VMs? Driver, GPU, KVM, processors, memory, disk space, guest tools disk |
| `GET /vms`, `GET /vms/{name}` | All VMs, or one |
| `POST /vms` | Create one: `{"name": "work"}`, and if the defaults don't fit `cpus`, `memory_mib`, `video_memory_mib`, `disk_gib`, `iso` |
| `PATCH /vms/{name}` | Change settings, all but the name and the disk's size; `"iso": null` takes the installer out and `"ssh_port": null` turns SSH off. Those of a running VM apply at its next start. `setup` is the assistant's step, `null` when done |
| `DELETE /vms/{name}` | Delete it with its disk; `?keep_disk=true` keeps the disk |
| `POST /vms/{name}/start` | `{"safe": false, "window": true, "temporary": false, "env": {}}`; a temporary run uses a copy of the disk that is thrown away at its end. `env` says on which desktop the window opens (`WAYLAND_DISPLAY` and the like, nothing else is taken); without it, the service's own |
| `POST /vms/{name}/stop` | Asks the guest to shut down; `{"force": true}` cuts the power |
| `POST /vms/{name}/window` | Open the window again; `{"env": {}, "frame_log": "name"}`, both optional. The frame log has the times of every frame, in the VM's logs |
| `DELETE /vms/{name}/window` | Close it; the VM runs on |
| `POST /vms/{name}/checkpoint` | Make the disk's present state the one to go back to (VM off) |
| `POST /vms/{name}/reset` | Go back to it (VM off) |
| `GET /vms/{name}/screenshot` | PNG |
| `GET /vms/{name}/logs/{part}` | `backend`, `qemu`, `viewer`, `serial` or `supervisor`, of the last start |
| `GET /events` | What changes, as it happens |

**Slow actions don't block.** `start`, `stop`, `checkpoint` and `reset` check what they can, answer 202 at once, and the rest arrives as events. There are no job objects: the VM's `state` is the progress, and `progress` says what a start is doing while it downloads. `stop` cancels a start that is still at that. A client that wants to wait, like `desklab up`, listens to the events.

## A VM

```json
{
  "name": "fedora",
  "state": "running",
  "safe": false,
  "temporary": false,
  "since": "2026-12-24T14:02:11Z",
  "settings": { "cpus": 8, "memory_mib": 8192, "video_memory_mib": 6144, "iso": null, "ssh_port": null },
  "disk": { "size_gib": 64, "used_gib": 9.1, "checkpoint": "2026-12-23T20:13:00Z" },
  "guest": { "module": true, "protocol": 1, "libraries": "595.112.07", "first_frame": true },
  "window": true,
  "progress": null,
  "removable": true,
  "setup": null,
  "problem": null
}
```

- **`state`**: `off`, `starting`, `running`, `stopping`, `saving` (its disk is being saved or put back). `running` means that QEMU runs. Whether the guest has drawn something is `guest.first_frame`.
- **`guest`** is what the backend saw since the VM was started; no SSH is involved, and a restart inside the guest clears nothing. It is `null` in safe mode. The backend tells the supervisor ([its reports](gpu.md)).
  - `module`: the guest tools' kernel module has connected. `protocol`: the version of its messages; if the backend has another one, the VM gets the problem `protocol_mismatch`.
  - `libraries`: the release of NVIDIA's libraries that programs there use. If only others than the host's were seen for 20 seconds, the problem is `libraries_mismatch`. One program with its own libraries, as in a container, is no problem.
  - `first_frame`: a desktop has sent a picture.
- **`setup`** is the next step of a new VM: `install`, `tools`, `accelerate`, or `null` when it is ready. A new one begins at `install`. The service only keeps it, in the VM's settings file, so that any client can go on where another stopped; it doesn't restrict what the VM can do.
- **`problem`** is why the last action failed or the window may be black, in the same form as an error below. It stays until the next start or stop.
- **`ssh_port`** is off unless set. `desklab ssh` and the tests need it; the manager doesn't.

## Errors

```json
{ "error": {
    "code": "driver_unsupported",
    "message": "NVIDIA driver 470.256.02 is too old; the oldest that can work is 535.129.03",
    "actions": ["start_safe"] } }
```

`code` is for programs and never changes meaning; `message` is for people; `actions` are things the client can offer as a button. Codes: `driver_missing`, `driver_unsupported`, `driver_closed_modules`, `tools_disk_failed`, `other_vm_running`, `vm_running`, `vm_off`, `invalid`, `not_found`, `start_failed`, `stop_timeout`, `crashed` (QEMU ended by itself with an error), `gpu_lost` (the backend ended while the VM runs), `name_taken`, `not_enough_disk` (less than 2 GiB free), `libraries_mismatch`, `protocol_mismatch`, `internal`.

Requests with a field the service doesn't know are refused, so a typo is an error.

Status codes: 400 for a bad request, 404 for no such VM, 409 for the wrong state, 500 for our own fault.

**Shutting down** goes through QEMU's agent in the guest, which the guest tools install. Without one that answers, for example during an install, the service presses the virtual power button. That alone isn't enough: KDE then shows its shutdown screen and waits for the user, and COSMIC counts down a minute.

**One VM at a time, for now.** A second `start` gets `other_vm_running`. `GET /host` has `max_running: 1`, so clients don't build the limit in.

## Events

`GET /events` is a stream of server-sent events. It begins with everything as it is now, so a client never has to combine two calls:

```
event: snapshot
data: {"host": {...}, "vms": [...]}

event: vm
data: {"name": "fedora", "state": "running", ...}

event: vm_deleted
data: {"name": "old"}

event: host
data: {...}
```

Each event carries the whole object, not a difference. After a lost connection the client connects again and gets a new snapshot; there is nothing to catch up on.

## Files

| What | Installed | In the repository |
|---|---|---|
| Settings, one file per VM | `~/.config/desklab/vms/<name>.toml` | `build/vms/` |
| Disks, with their saved states | `~/.local/share/desklab/disks/` | `build/disks/` |
| UEFI settings, known SSH hosts | `~/.local/share/desklab/vms/<name>/` | `build/run/<name>/` |
| NVIDIA's libraries, guest tools disk | `~/.cache/desklab/` | `build/nvidia/`, `build/tools/` |
| Logs | `~/.local/state/desklab/<name>/` | `build/run/<name>/logs/` |
| Sockets and state while it runs | `$XDG_RUNTIME_DIR/desklab/<name>/` (0700) | `build/run/<name>/` |

- `service/api/src/paths.rs` decides. Its environment variables: `DESKLAB_HOME=<folder>` puts all of the user's files in one folder; `DESKLAB_ROOT`, `DESKLAB_LIB`, `DESKLAB_SHARE` and `DESKLAB_OVMF` say where desklab itself is, `DESKLAB_SOCKET` where the service listens.
- An installed desklab and one from the repository don't see each other's VMs, and both can run one at the same time.
- An installed copy keeps the libraries of one driver release; the repository keeps every release and its installer.
- Names are 1-32 characters of `a-z`, `0-9` and `-`. They are part of socket paths, which can't pass 108 characters.

## The command, as a client

| `desklab` | Calls |
|---|---|
| `list`, `host` | `GET /vms`, `GET /host` |
| `up [--safe] [--temporary] [--no-window]` | `start`, then events until `guest.first_frame` or a `problem`; after 90 seconds it says what is missing |
| `down [--force]` | `stop`, then events until `off` |
| `view [--close]`, `shot` | `window`, `screenshot` |
| `create`, `set`, `delete`, `checkpoint`, `reset`, `logs` | the calls of those names; `reset` and `delete` ask first, unless `--yes` |
| `ssh` | none: runs `ssh` with the VM's port |
| `switch`, `test` | none: only in the repository |

## Assumed, not yet confirmed by the user

1. Closing the manager leaves VMs running, and so does closing a VM's window, as now.
2. One state to go back to per VM, as now; no named ones in 0.2.
3. A VM can't be renamed in 0.2: the name is its folder.
