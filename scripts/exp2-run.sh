#!/usr/bin/env bash
# Exp 2 Step 1: guest renders and presents through NVGPU_PRESENT; the backend
# exports each host buffer as a dma-buf to dlp-check, which reads it back on
# the host GPU. Pass = every frame's host CRC equals the guest's.
#   FRAMES=60 FPS=30 scripts/exp2-run.sh [tag]
# VIEWER=1: show the frames in desklab-viewer instead of checking them
#   (guest CHECK off; SIZES=WxH,... default 1920x1080).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp2
tag=${1:-s1-$(date +%H%M%S)}
frames=${FRAMES:-60} fps=${FPS:-30}
viewer=${VIEWER:-0}
if [ "$viewer" = 1 ]; then extra="exp2.check=0 exp2.sizes=${SIZES:-1920x1080}"; else extra=""; fi
logs=$x/logs; mkdir -p "$logs"
sock=$x/nvgpu.sock
psock=$x/present.sock
backend=$root/build/target/release/vhost-user-nvgpu
nesbox=$root/build/target-nesbox/release/nesbox
kernel=$root/build/kernel/linux-7.2.15/vmlinux
for f in "$backend" "$nesbox" "$kernel" "$x/rootfs.ext4" "$x/dlp-check"; do
  [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
rm -f "$sock" "$psock"
cat > "$logs/$tag.json" <<JSON
{
  "boot-source": {
    "kernel_image_path": "$kernel",
    "boot_args": "console=hvc0 root=/dev/vda rw init=/opt/nvgpu/probe.sh exp2.frames=$frames exp2.fps=$fps $extra"
  },
  "drives": [
    { "drive_id": "rootfs", "path_on_host": "$x/rootfs.ext4", "is_root_device": true, "is_read_only": false }
  ],
  "machine-config": { "vcpu_count": 2, "mem_size_mib": 2048 },
  "gpu-forward": { "socket": "$sock" }
}
JSON
RUST_LOG=${RUST_LOG:-info} "$backend" --socket "$sock" --present-socket "$psock" > "$logs/$tag.backend.log" 2>&1 &
bpid=$!
cpid=
trap 'kill $bpid $cpid 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -S "$sock" ] && [ -S "$psock" ] && break; sleep 0.1; done
[ -S "$psock" ] || { echo "backend never created its sockets" >&2; cat "$logs/$tag.backend.log" >&2; exit 1; }
if [ "$viewer" = 1 ]; then
  "$root/build/target-viewer/release/desklab-viewer" "$psock" --log "$logs/$tag.csv" > "$logs/$tag.viewer.txt" 2>&1 &
else
  "$x/dlp-check" "$psock" $((3 * frames)) > "$logs/$tag.check.txt" 2>&1 &
fi
cpid=$!
timeout 300 "$nesbox" "$logs/$tag.json" > "$logs/$tag.console.log" 2>&1 || echo "nesbox exit: $?"
sleep 1
kill -INT $cpid 2>/dev/null || true; sleep 0.5
grep -a "GUEST:\|presenter: guest\|exported by\|FAIL\|presenter: .*failed\|NVGPU_PRESENT" "$logs/$tag.console.log" | grep -v 'seq [0-9]* buffer' || true
grep -a 'present:' "$logs/$tag.backend.log" | sed 's/^\[[^]]*\] //' | grep -v 'exported owner' | head -8
grep -a -c 'exported owner' "$logs/$tag.backend.log" | sed 's/^/backend exports: /'
if [ "$viewer" = 1 ]; then cat "$logs/$tag.viewer.txt"; exit 0; fi
"$root/scripts/exp2-crc-compare.sh" "$logs/$tag.console.log" "$logs/$tag.check.txt"
