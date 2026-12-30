# The frame protocol (dlp)

How a guest's frames get from the backend to the program that shows them, without copies. For those who write a viewer of their own; `desklab-viewer` is one. The layouts are in [`tools/present/dlp.h`](../tools/present/dlp.h), and `desklab test quick` checks both Rust sides against it.

## Transport
- A Unix socket of type `SOCK_SEQPACKET`, `present.sock` in the VM's folder. The backend listens, the viewer connects.
- One message per packet: `type`, `size` (the whole message), then fixed fields, little-endian.
- File descriptors come as `SCM_RIGHTS` with `IMPORT`, one per plane.
- One viewer at a time. The next one waits until the first hangs up.

## A viewer's life
1. **Connect and send `HELLO`** with the protocol's version and the format/modifier pairs that your compositor takes. The backend only logs the pairs today; a guest's buffers are usually NVIDIA block-linear, so expect a modifier.
2. **Send `OUTPUT`** with the display's refresh, and again when it changes. The guest's virtual display follows it.
3. **`IMPORT`** brings a new buffer: id, size, format, modifier, planes, and the dma-buf. Keep it until `DESTROY`.
4. **`PRESENT`** says which buffer to show. A new viewer gets the current frame at once, as an idle desktop draws nothing.
5. **Answer each frame:**
   - `RELEASE` when nothing reads the buffer any more. The guest draws into it again right after, so a release that comes too early shows as half-drawn frames, and one that never comes stops the guest.
   - `PRESENTED` with the time it was on the screen, or with the flag `DISCARDED` or `REPLACED`.
   - `FRAME_DONE` when you want the next frame. The guest paces itself by these. Send them also when the window is hidden, slower, or programs in the guest stand still.
6. **`CURSOR`** is the guest's pointer: its place, and its image when that is new. The frames don't contain it.
7. **Hang up** to end. The backend gives everything you held back to the guest, and the VM goes on without a viewer.

**A single frame,** for a screenshot: connect and send only a `GLANCE` header. You get `IMPORT` and `PRESENT` of the current frame, if there is one, and the connection ends. The viewer isn't disturbed. Read the buffer at once, as the guest may draw into it again two frames later.

## Versions
- The version is `DLP_VERSION`, now 1, and stands in `HELLO`. The backend hangs up on a viewer with another one.
- It rises only when old and new wouldn't understand each other.
- Anything else is added as a new message type or at the end of a message. Both sides ignore types they don't know, and require only the size they know.

## Input
Not part of this. `desklab-viewer --qmp SOCKET` sends keys and the pointer to QEMU over QMP (`input-send-event`), so the guest needs a keyboard and an absolute pointer, such as a virtio tablet.
