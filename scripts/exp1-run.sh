#!/usr/bin/env bash
# Exp 1: boot the probe guest on nesbox with the virtio-nvgpu vhost-user backend.
# Non-root variant of upstream scripts/run-guest.sh (no setpriv, no virtiofs, no tap).
# Usage: scripts/exp1-run.sh [tag]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp1
tag=${1:-$(date +%H%M%S)}
logs=$x/logs; mkdir -p "$logs"
sock=$x/nvgpu.sock
backend=$root/build/target/release/vhost-user-nvgpu
nesbox=$root/build/target-nesbox/release/nesbox
kernel=$root/build/kernel/linux-7.2.15/vmlinux

for f in "$backend" "$nesbox" "$kernel" "$x/rootfs.ext4"; do
  [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
[ -S "$sock" ] && rm -f "$x/nvgpu.sock"

cat > "$logs/$tag.json" <<JSON
{
  "boot-source": {
    "kernel_image_path": "$kernel",
    "boot_args": "console=hvc0 root=/dev/vda rw init=/opt/nvgpu/probe.sh"
  },
  "drives": [
    { "drive_id": "rootfs", "path_on_host": "$x/rootfs.ext4", "is_root_device": true, "is_read_only": false }
  ],
  "machine-config": { "vcpu_count": 2, "mem_size_mib": 2048 },
  "gpu-forward": { "socket": "$sock" }
}
JSON

RUST_LOG=${RUST_LOG:-info} "$backend" --socket "$sock" > "$logs/$tag.backend.log" 2>&1 &
bpid=$!
trap 'kill $bpid 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do [ -S "$sock" ] && break; sleep 0.1; done
[ -S "$sock" ] || { echo "backend never created $sock" >&2; cat "$logs/$tag.backend.log" >&2; exit 1; }

start=$(date +%s.%N)
timeout 180 "$nesbox" "$logs/$tag.json" > "$logs/$tag.console.log" 2>&1 || echo "nesbox exit: $?"
end=$(date +%s.%N)
sleep 1
awk -v s="$start" -v e="$end" 'BEGIN{printf "guest wall time: %.2fs\n", e-s}'
echo "backend: $logs/$tag.backend.log"
echo "console: $logs/$tag.console.log"
grep -a "GUEST:" "$logs/$tag.console.log" || tail -30 "$logs/$tag.console.log"
