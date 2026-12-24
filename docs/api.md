# The service and its API

Step 4 of [the end-user plan](plans/2026-12-24-end-user-experience.md). The service will replace `cli/vm.py`; the `desklab` command, the manager and the tests become its clients, and none of them can do something the others can't.

**Built so far** (`service/`, 2026-12-24): all calls below except `screenshot`, and the supervisor. It uses the same settings, state files and lock as the `desklab` command, so each sees and stops the VMs of the other. VMs made through the API have their settings in `build/vms`; the command doesn't start those yet. Not yet: screenshot, `guest.libraries`, the systemd socket unit, the folders under Files below, and the command as a client.

## Shape

```
desklab command ─┐
manager ─────────┼─ HTTP + JSON on a Unix socket ─ service ─┬─ supervisor (VM a) ─ backend, QEMU, viewer
tests ───────────┘                                          └─ supervisor (VM b) ─ ...
```

- **One service per user**, running as that user, never as root. The socket is `$XDG_RUNTIME_DIR/desklab/api.sock` with mode 0600, and the service refuses other user ids. No network port, so no passwords or tokens.
- **Starts on demand** through a systemd user socket. Without systemd the client starts it. It exits after 10 idle minutes when no VM runs and nobody listens.
- **A VM doesn't depend on it.** As today, each VM has its own supervisor process and a state file. If the service crashes or is updated, the VM goes on, and the next service finds it by those files.
- **The service only remembers what is on disk.** Settings are files a person can read and edit.

## Calls

All paths start with `/v1`. New fields can appear at any time and clients ignore those they don't know; anything else that changes needs `/v2`.

| Call | Does |
|---|---|
| `GET /host` | Can this computer run VMs? Driver, GPU, KVM, processors, memory, disk space, guest tools disk |
| `GET /vms`, `GET /vms/{name}` | All VMs, or one |
| `POST /vms` | Create one: `{"name": "work"}`, and if the defaults don't fit `cpus`, `memory_mib`, `video_memory_mib`, `disk_gib`, `iso` |
| `PATCH /vms/{name}` | Change settings, all but the name and the disk's size; `"iso": null` takes the installer out. Those of a running VM apply at its next start. `setup` is the assistant's step, `null` when done |
| `DELETE /vms/{name}` | Delete it with its disk; `?keep_disk=true` keeps the disk |
| `POST /vms/{name}/start` | `{"safe": false, "window": true, "temporary": false}`; a temporary run uses a copy of the disk that is thrown away at its end. The tests use it |
| `POST /vms/{name}/stop` | Asks the guest to shut down; `{"force": true}` cuts the power |
| `POST /vms/{name}/window` | Open the window again |
| `POST /vms/{name}/checkpoint` | Make the disk's present state the one to go back to (VM off) |
| `POST /vms/{name}/reset` | Go back to it (VM off) |
| `GET /vms/{name}/screenshot` | PNG |
| `GET /vms/{name}/logs/{part}` | `backend`, `qemu`, `viewer`, `serial` or `supervisor`, of the last start |
| `GET /events` | What changes, as it happens |

**Slow actions don't block.** `start`, `stop`, `checkpoint` and `reset` check what they can, answer 202 at once, and the rest arrives as events. There are no job objects: the VM's `state` is the progress. A client that wants to wait, like `desklab up`, listens to the events.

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
  "guest": { "module": true, "libraries": null, "first_frame": true },
  "window": true,
  "removable": true,
  "setup": null,
  "problem": null
}
```

- **`state`**: `off`, `starting`, `running`, `stopping`, `saving` (its disk is being saved or put back). `running` means that QEMU runs. Whether the guest has drawn something is `guest.first_frame`.
- **`guest`** is what the backend saw since the VM was started; no SSH is involved. `module`: the guest tools' kernel module has connected. `first_frame`: a desktop has sent a picture. A restart inside the guest clears neither. A field is `null` while it isn't known, and `guest` is `null` in safe mode, and for a VM that the command started. For now the supervisor reads both in the backend's log; `libraries` and the protocol's version come with step 3 of the plan.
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

`code` is for programs and never changes meaning; `message` is for people; `actions` are things the client can offer as a button. Codes: `driver_missing`, `driver_unsupported`, `driver_closed_modules`, `tools_disk_failed`, `other_vm_running`, `vm_running`, `vm_off`, `invalid`, `not_found`, `start_failed`, `stop_timeout`, `crashed` (QEMU ended by itself with an error), `gpu_lost` (the backend ended while the VM runs), `internal`. `name_taken`. Planned: `not_enough_disk`, `libraries_mismatch`, `protocol_mismatch`.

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

| What | Where |
|---|---|
| Settings, one file per VM | `~/.config/desklab/vms/<name>.toml` |
| Disk, checkpoint, UEFI settings | `~/.local/share/desklab/vms/<name>/` |
| Guest tools disks | `~/.cache/desklab/tools/` |
| Logs | `~/.local/state/desklab/<name>/` |
| Sockets and state while it runs | `$XDG_RUNTIME_DIR/desklab/<name>/` (0700) |

- `DESKLAB_HOME=<folder>` puts all of it in one folder. The repository uses that with `build/`, so today's guests and the tests stay where they are, apart from an installed desklab.
- Names are 1-32 characters of `a-z`, `0-9` and `-`. They are part of socket paths, which can't pass 108 characters.

## The command, as a client

| `desklab` | Calls |
|---|---|
| `list` | `GET /vms` |
| `up [--safe] [--no-viewer]` | `start`, then events until `guest.first_frame` or a `problem` |
| `down [--force]` | `stop`, then events until `off` |
| `view`, `shot`, `reset` | `window`, `screenshot`, `reset` |
| `create`, `set`, `delete`, `checkpoint`, `logs`, `host` (new) | the calls of those names |
| `ssh`, `switch`, `test` | no calls of their own: development tools on top of the above |

## How it is built

- Rust: a library with the types above, used by the service, the command and the manager, so the three can't disagree. The service uses `hyper` and `tokio`.
- The supervisor is the same program with another first argument, as in Python now.
- Order: types, then `list`/`start`/`stop` with the supervisor, with the present tests going through it, then events, then creating VMs. `cli/vm.py` goes when all tests pass without it. `guest` comes with step 3 of the plan.

## Assumed, not yet confirmed

1. Closing the manager leaves VMs running, and so does closing a VM's window, as now.
2. One state to go back to per VM, as now; no named ones in 0.2.
3. A VM can't be renamed in 0.2: the name is its folder.
