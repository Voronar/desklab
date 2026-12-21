#!/usr/bin/env bash
# Exp 3 smoke test: the Exp 2 Step 1 guest (same kernel, same rootfs) on
# upstream QEMU instead of nesbox. QEMU attaches the virtio-nvgpu backend with
# the generic vhost-user-test-device-pci; the window BAR comes from the
# backend's GET_SHMEM_CONFIG. Pass = the Step 1 CRC check passes.
#   FRAMES=60 FPS=30 scripts/exp3-qemu-run.sh [tag]
# VIEWER=1: show the frames in desklab-viewer instead of checking them.
# EXP1=1: boot the Exp 1 rootfs instead (offscreen-draw + frameloop).
# VIEWER=none: no consumer at all (the guest must pace itself).
# KILL_AFTER=N: with VIEWER=1, kill the viewer after N s (guest must not hang).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp2              # the Exp 2 rootfs, unchanged
exp1=${EXP1:-0}
[ "$exp1" = 1 ] && x=$root/build/exp1
tag=${1:-q-$(date +%H%M%S)}
frames=${FRAMES:-60} fps=${FPS:-30}
viewer=${VIEWER:-0}
if [ "$exp1" = 1 ]; then extra=""; elif [ "$viewer" != 0 ]; then extra="exp2.check=0 exp2.sizes=${SIZES:-1920x1080}"; else extra=""; fi
logs=$root/build/exp3/logs; mkdir -p "$logs"
sock=$root/build/exp3/nvgpu.sock
psock=$root/build/exp3/present.sock
backend=$root/build/target/release/vhost-user-nvgpu
qemu=$root/build/qemu/qemu-system-x86_64
kernel=$root/build/kernel/linux-7.2.15/vmlinux   # PVH entry, so QEMU boots the ELF directly
need=("$backend" "$qemu" "$kernel" "$x/rootfs.ext4"); [ "$exp1" = 1 ] || need+=("$x/dlp-check")
for f in "${need[@]}"; do
  [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
rm -f "$sock" "$psock"
RUST_LOG=${RUST_LOG:-info} "$backend" --socket "$sock" --present-socket "$psock" > "$logs/$tag.backend.log" 2>&1 &
bpid=$!
cpid=
trap 'kill $bpid $cpid 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -S "$sock" ] && [ -S "$psock" ] && break; sleep 0.1; done
[ -S "$psock" ] || { echo "backend never created its sockets" >&2; cat "$logs/$tag.backend.log" >&2; exit 1; }
if [ "$exp1" = 1 ] || [ "$viewer" = none ]; then
  sleep infinity &
elif [ "$viewer" = 1 ]; then
  "$root/build/target-viewer/release/desklab-viewer" "$psock" --log "$logs/$tag.csv" > "$logs/$tag.viewer.txt" 2>&1 &
else
  "$x/dlp-check" "$psock" $((3 * frames)) > "$logs/$tag.check.txt" 2>&1 &
fi
cpid=$!
[ -n "${KILL_AFTER:-}" ] && { sleep "$KILL_AFTER"; kill -INT $cpid 2>/dev/null; echo "killed the viewer after ${KILL_AFTER}s"; } &
start=$(date +%s.%N)
# config_size 4024: the backend's VirtioGpuNvConfig (nesbox's CONFIG_LEN).
timeout 300 "$qemu" \
  -machine q35,memory-backend=mem -accel kvm,honor-guest-pat=on \
  -cpu host -smp 2 -m 2G \
  -object memory-backend-memfd,id=mem,size=2G,share=on \
  -kernel "$kernel" \
  -append "console=ttyS0 root=/dev/vda rw init=/opt/nvgpu/probe.sh$([ "$exp1" = 1 ] || echo " exp2.frames=$frames exp2.fps=$fps") $extra" \
  -drive file="$x/rootfs.ext4",format=raw,if=virtio \
  -chardev socket,id=nv,path="$sock" \
  -device vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024,chardev=nv \
  -display none -serial file:"$logs/$tag.console.log" -monitor none -no-reboot \
  > "$logs/$tag.qemu.log" 2>&1 || echo "qemu exit: $?"
end=$(date +%s.%N)
awk -v s="$start" -v e="$end" 'BEGIN{printf "guest wall time: %.2fs\n", e-s}'
sleep 1
kill -INT $cpid 2>/dev/null || true; sleep 0.5
[ -s "$logs/$tag.qemu.log" ] && { echo "--- qemu:"; head -20 "$logs/$tag.qemu.log"; }
grep -a "GUEST:\|presenter: guest\|exported by\|FAIL\|presenter: .*failed\|NVGPU_PRESENT\|virtio-gpu-nv" "$logs/$tag.console.log" | grep -v 'seq [0-9]* buffer' || tail -30 "$logs/$tag.console.log"
grep -a 'present:\|shmem config\|window' "$logs/$tag.backend.log" | sed 's/^\[[^]]*\] //' | grep -v 'exported owner' | head -8
if [ "$exp1" = 1 ]; then grep -a "GUEST:" "$logs/$tag.console.log" | grep -i "PASS\|FAIL\|frameloop\|rc=" ; exit 0; fi
grep -a -c 'exported owner' "$logs/$tag.backend.log" | sed 's/^/backend exports: /'
grep -a "presenter: events\|presenter: guest" "$logs/$tag.console.log" || true
if [ "$viewer" = 1 ]; then cat "$logs/$tag.viewer.txt"; exit 0; fi
[ "$viewer" = none ] && exit 0
"$root/scripts/exp2-crc-compare.sh" "$logs/$tag.console.log" "$logs/$tag.check.txt"
