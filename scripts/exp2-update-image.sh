#!/usr/bin/env bash
# Swap freshly built guest pieces into build/exp2/rootfs.ext4 in place, without
# rebuilding the whole image (scripts/exp1-build-rootfs.sh): the virtio_gpu_nv
# module and the presenter. Owner root:root, as the full build makes them.
#   scripts/exp2-update-image.sh
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp2
img=$x/rootfs.ext4
ko=$x/driver-src/virtio_gpu_nv.ko
pr=$x/presenter
for f in "$img" "$ko" "$pr"; do [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }; done
put() { # src dst mode
  printf 'rm %s\nwrite %s %s\nsif %s uid 0\nsif %s gid 0\nsif %s mode %s\n' "$2" "$1" "$2" "$2" "$2" "$2" "$3"
}
{ put "$ko" /opt/nvgpu/virtio_gpu_nv.ko 0100644; put "$pr" /usr/local/bin/presenter 0100755; } |
  /usr/sbin/debugfs -w -f - "$img" 2>&1 | grep -v '^debugfs\|^$' || true
# Keep the stage tree in step, for the next full build's reference.
cp "$ko" "$x/rootfs/opt/nvgpu/virtio_gpu_nv.ko"; cp "$pr" "$x/rootfs/usr/local/bin/presenter"
/usr/sbin/debugfs -R 'stat /opt/nvgpu/virtio_gpu_nv.ko' "$img" 2>/dev/null | grep -E 'User|Size' | head -2
echo "updated: $img"
