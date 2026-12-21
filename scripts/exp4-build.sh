#!/usr/bin/env bash
# Build Exp 4: the guest module from upstream/virtio-nvgpu/driver (patched
# tree), gbmprobe, and the Exp 4 rootfs (build/exp4/rootfs.ext4).
#   scripts/exp4-build.sh          module + gbmprobe + full rootfs
#   scripts/exp4-build.sh update   module + gbmprobe swapped into the image
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp4
mkdir -p "$x"
kdir=$root/build/kernel/linux-7.2.15

# Module: a copy of the driver tree, built against the guest kernel.
rm -rf "$x/driver-src"
cp -r "$root/upstream/virtio-nvgpu/driver" "$x/driver-src"
make -s -C "$x/driver-src" KDIR="$kdir" > "$x/module-build.log" 2>&1 || { cat "$x/module-build.log" >&2; exit 1; }
grep -i 'warning' "$x/module-build.log" || true
echo "built: $x/driver-src/virtio_gpu_nv.ko"

gcc -O2 -g -Wall -Wextra -Wno-missing-field-initializers -I"$root/tools/present" \
  $(pkg-config --cflags libdrm gbm egl glesv2) -o "$x/gbmprobe" "$root/tools/gbmprobe/gbmprobe.c" \
  $(pkg-config --libs libdrm gbm egl glesv2)
echo "built: $x/gbmprobe"

# tools/smithayprobe goes in too when built (not built here, it pulls smithay):
#   cd tools/smithayprobe && cargo build --release --target-dir ../../build/target-smithayprobe
xdg=/usr/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml
mkdir -p "$x/wlsync-gen"
wayland-scanner client-header "$xdg" "$x/wlsync-gen/xdg-shell-client-protocol.h"
wayland-scanner private-code "$xdg" "$x/wlsync-gen/xdg-shell-protocol.c"
pt=/usr/share/wayland-protocols/stable/presentation-time/presentation-time.xml
wayland-scanner client-header "$pt" "$x/wlsync-gen/presentation-time-client-protocol.h"
wayland-scanner private-code "$pt" "$x/wlsync-gen/presentation-time-protocol.c"
gcc -O2 -g -Wall -Wextra -Wno-missing-field-initializers -I"$x/wlsync-gen" \
  $(pkg-config --cflags wayland-client wayland-egl egl glesv2) -o "$x/wlsync" \
  "$root/tools/wlsync/wlsync.c" "$x/wlsync-gen/xdg-shell-protocol.c" "$x/wlsync-gen/presentation-time-protocol.c" \
  $(pkg-config --libs wayland-client wayland-egl egl glesv2)
echo "built: $x/wlsync"

gcc -O2 -g -Wall -Wextra -Wno-missing-field-initializers $(pkg-config --cflags gbm egl glesv2) \
  -o "$x/fenceprobe" "$root/tools/fenceprobe/fenceprobe.c" $(pkg-config --libs gbm egl glesv2)
echo "built: $x/fenceprobe"

if [ "${1:-}" = update ]; then
  img=$x/rootfs.ext4
  # A guest killed mid-run leaves the journal dirty; replay it first, or the
  # guest's own replay later overwrites what debugfs writes now.
  /usr/sbin/e2fsck -fy "$img" >/dev/null 2>&1 || true
  put() { printf 'rm %s\nwrite %s %s\nsif %s uid 0\nsif %s gid 0\nsif %s mode %s\n' "$2" "$1" "$2" "$2" "$2" "$2" "$3"; }
  { put "$x/driver-src/virtio_gpu_nv.ko" /opt/nvgpu/virtio_gpu_nv.ko 0100644
    put "$x/gbmprobe" /usr/local/bin/gbmprobe 0100755
    put "$x/wlsync" /usr/local/bin/wlsync 0100755
    put "$x/fenceprobe" /usr/local/bin/fenceprobe 0100755
    [ -x "$root/build/target-smithayprobe/release/smithayprobe" ] && put "$root/build/target-smithayprobe/release/smithayprobe" /usr/local/bin/smithayprobe 0100755
    put "$root/scripts/exp4-guest-init.sh" /opt/nvgpu/probe.sh 0100755
  } | /usr/sbin/debugfs -w -f - "$img" 2>&1 | grep -v '^debugfs\|^$' || true
  echo "updated: $img"
  exit 0
fi

# Guest tools from Ubuntu packages, with their dependencies, unpacked into a
# side tree that the rootfs build merges in.
debs=${DEBS:-drm-info libdrm-tests kmscube weston seatd vulkan-tools cosmic-comp cosmic-term cosmic-bg strace libegl-mesa0}
export EXTRA_REPOS=${EXTRA_REPOS-"http://apt.pop-os.org/release resolute main"}
python3 -I "$root/scripts/fetch-debs.py" "$x/debs-out" "$root/build/exp1/rootfs/var/lib/dpkg/status" $debs | tail -2
OUT=$x EXTRA_TREE=$x/debs-out/tree EXTRA_BINS="$x/gbmprobe $x/wlsync $x/fenceprobe $([ -x "$root/build/target-smithayprobe/release/smithayprobe" ] && echo "$root/build/target-smithayprobe/release/smithayprobe") ${EXTRA_BINS:-}" PROBE=$root/scripts/exp4-guest-init.sh \
  "$root/scripts/exp1-build-rootfs.sh" "$x/driver-src/virtio_gpu_nv.ko"
