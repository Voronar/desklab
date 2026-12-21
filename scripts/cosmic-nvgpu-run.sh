#!/usr/bin/env bash
# The stock Pop!_OS COSMIC install on virtio-nvgpu (rest of Exp 3, Exp 4 COSMIC):
# UEFI boot of the disk, QEMU 11 with honor-guest-pat, the vhost-user-nvgpu
# backend with its present socket, and desklab-viewer as the screen.
# Install the guest tools first (scripts/guest-tools-install.sh, in `safe` mode).
#   scripts/cosmic-nvgpu-run.sh [disk.qcow2]   (default build/disks/cosmic-nvgpu.qcow2)
# Env: VIEWER=1|none (default 1)
#      VGA=1  also attach plain virtio-vga in a GTK window (firmware/boot screen;
#             makes a second DRM card in the guest)
#      SMP=8 MEM=8 (GiB)
# Input: keyboard/pointer in the viewer window go to the guest (QMP input-send-event);
#   a Right Ctrl tap toggles whether host shortcuts (Super, Alt+Tab) go to the guest.
# SSH: scripts/gssh. QMP: build/run/<disk>/qmp.sock. Logs: build/run/<disk>/logs/.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
disk=${1:-$root/build/disks/cosmic-nvgpu.qcow2}
run=$root/build/run/$(basename "$disk" .qcow2)
logs=$run/logs; mkdir -p "$logs"
[ -f "$run/OVMF_VARS.fd" ] || cp /usr/share/OVMF/OVMF_VARS_4M.fd "$run/OVMF_VARS.fd"
tag=${TAG:-$(date +%H%M%S)}
sock=$run/nvgpu.sock psock=$run/present.sock
backend=$root/build/target/release/vhost-user-nvgpu
qemu=$root/build/qemu/qemu-system-x86_64
viewer=$root/build/target-viewer/release/desklab-viewer
for f in "$backend" "$qemu" "$disk"; do [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }; done
mem=${MEM:-8}

rm -f "$sock" "$psock"
RUST_LOG=${RUST_LOG:-info} "$backend" --socket "$sock" --present-socket "$psock" > "$logs/$tag.backend.log" 2>&1 &
bpid=$! vpid=
trap 'kill $bpid $vpid 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -S "$sock" ] && [ -S "$psock" ] && break; sleep 0.1; done
[ -S "$psock" ] || { echo "backend never created its sockets" >&2; cat "$logs/$tag.backend.log" >&2; exit 1; }
args=(
  -name desklab-cosmic-nvgpu
  -machine q35,memory-backend=mem
  -accel kvm,honor-guest-pat=on
  -cpu host -smp "${SMP:-8}" -m "${mem}G"
  -object "memory-backend-memfd,id=mem,size=${mem}G,share=on"
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd
  -drive if=pflash,format=raw,file="$run/OVMF_VARS.fd"
  -chardev socket,id=nv,path="$sock"
  -device vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024,chardev=nv
  -device virtio-keyboard-pci -device virtio-tablet-pci
  -netdev user,id=n0,hostfwd=tcp:127.0.0.1:2222-:22 -device virtio-net-pci,netdev=n0
  -drive file="$disk",if=virtio,format=qcow2,discard=unmap
  -qmp unix:"$run/qmp.sock",server=on,wait=off
  -serial file:"$logs/$tag.serial.log"
  -vga none
)
if [ "${VGA:-0}" = 1 ]; then args+=(-device virtio-vga -display gtk,gl=off)
else args+=(-display none); fi

echo "desklab: $($qemu --version | head -1); logs $logs/$tag.*" >&2
rm -f "$run/qmp.sock"
"$qemu" "${args[@]}" > "$logs/$tag.qemu.log" 2>&1 &
qpid=$!
trap 'kill $bpid $vpid $qpid 2>/dev/null || true' EXIT
if [ "${VIEWER:-1}" != none ]; then
  for _ in $(seq 50); do [ -S "$run/qmp.sock" ] && break; sleep 0.1; done
  # Input from the viewer window goes to QEMU's virtio keyboard/tablet over QMP.
  "$viewer" "$psock" --qmp "$run/qmp.sock" --log "$logs/$tag.viewer.csv" > "$logs/$tag.viewer.txt" 2>&1 &
  vpid=$!
fi
wait $qpid || echo "qemu exit: $?" >&2
