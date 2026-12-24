#!/usr/bin/env bash
# Exp 1: build a nesbox guest rootfs.ext4 without root privileges.
#
# Base: Ubuntu 26.04.1 base tarball (same glibc as the host, so host binaries run).
# Adds: the host's NVIDIA userspace at /mnt/nvidia (copied, not virtiofs: upstream
#       shares it read-only over virtiofs, we have no virtiofsd; the files are the
#       same so the ABI contract holds), Vulkan loader + vulkaninfo + their libs,
#       offscreen-draw, the virtio_gpu_nv module and our init probe.
# Ownership is root:root inside the image thanks to fakeroot + mkfs.ext4 -d.
#
# Usage: scripts/exp1-build-rootfs.sh [module.ko]
# Env (for later experiments): OUT=dir for stage+image (default build/exp1),
#   EXTRA_BINS="host binaries to add", PROBE=init script (default exp1-guest-probe.sh),
#   EXTRA_TREE=dir of unpacked packages to merge into the image (fetch-debs.py)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp1
tarball=$x/dl/ubuntu-base-26.04.1-base-amd64.tar.gz
module=${1:-$root/upstream/virtio-nvgpu/driver/virtio_gpu_nv.ko}
out=${OUT:-$x}
mkdir -p "$out"
stage=$out/rootfs
state=$out/fakeroot.state
img=$out/rootfs.ext4
nvstage=$out/nvidia-stage
probe=${PROBE:-$root/scripts/exp1-guest-probe.sh}

[ -f "$tarball" ] || { echo "missing $tarball" >&2; exit 1; }
[ -f "$module" ] || echo "warning: no module at $module yet; image will lack it" >&2

# Fresh stage dir (rm by explicit absolute path only).
if [ -d "$stage" ]; then rm -rf "$out/rootfs"; fi
rm -f "$state"
mkdir -p "$stage"
fakeroot -s "$state" tar -xzf "$tarball" -C "$stage"

fr() { fakeroot -i "$state" -s "$state" "$@"; }

# Unpacked distro packages (scripts/fetch-debs.py), before the host's files so
# the host's own copies of shared libraries win where both exist.
if [ -n "${EXTRA_TREE:-}" ]; then
  fr cp -a "$EXTRA_TREE/." "$stage/"
  echo "extra tree: $EXTRA_TREE"
fi

# Host NVIDIA userspace, staged by upstream's own tool, then dereferenced into
# the image (staging uses hard/sym links into the host tree).
if [ -d "$nvstage" ]; then rm -rf "$out/nvidia-stage"; fi
"$root/build/target/release/nvgpu-userspace" --stage "$nvstage" >/dev/null
fr mkdir -p "$stage/mnt/nvidia"
fr cp -rL "$nvstage/." "$stage/mnt/nvidia/"
# GBM / EGL-Wayland live outside NVIDIA's manifest on Ubuntu (see docs/findings/gpu-in-a-guest.md);
# not needed for the offscreen probe, staged anyway for later compositor tests.
fr mkdir -p "$stage/mnt/nvidia/lib/gbm" "$stage/mnt/nvidia/share/egl/egl_external_platform.d"
fr cp -L /usr/lib/x86_64-linux-gnu/gbm/nvidia-drm_gbm.so "$stage/mnt/nvidia/lib/gbm/"
fr cp -L /usr/lib/x86_64-linux-gnu/libnvidia-egl-gbm.so.1 /usr/lib/x86_64-linux-gnu/libnvidia-egl-wayland.so.1 "$stage/mnt/nvidia/lib/"
fr cp -L /usr/share/egl/egl_external_platform.d/15_nvidia_gbm.json /usr/share/egl/egl_external_platform.d/10_nvidia_wayland.json "$stage/mnt/nvidia/share/egl/egl_external_platform.d/"

# Host binaries + every shared library they need that the base lacks.
bins=(/usr/bin/vulkaninfo "$x/offscreen-draw" "$x/frameloop" /usr/bin/kmod ${EXTRA_BINS:-})
# GLVND dispatchers: NVIDIA's Vulkan ICD (libGLX_nvidia) only exports entry points once
# its EGL side finds a vendor through libEGL; nothing links them, so ldd misses them.
libs=(libvulkan.so.1 libdrm.so.2 libEGL.so.1 libGLX.so.0 libGL.so.1 libGLdispatch.so.0 libOpenGL.so.0)
libdir=/usr/lib/x86_64-linux-gnu   # direct lookup: ldconfig -p can be unreadable in the sandbox
copy_lib() {  # $1 = absolute host path
  local real dest
  real=$(readlink -f "$1")
  dest="$stage/usr/lib/x86_64-linux-gnu"
  [ -e "$dest/$(basename "$1")" ] && return 0
  fr cp -L "$real" "$dest/$(basename "$1")"
}
for b in "${bins[@]}"; do
  fr install -m 755 "$b" "$stage/usr/local/bin/$(basename "$b")"
  ldd "$b" | awk '/=> \//{print $3}' | while read -r l; do copy_lib "$l"; done
done
for l in "${libs[@]}"; do
  p=$libdir/$l
  [ -e "$p" ] || { echo "host lacks $p" >&2; exit 1; }
  copy_lib "$p"
  ldd "$p" | awk '/=> \//{print $3}' | while read -r d; do copy_lib "$d"; done
done
# NVIDIA's libs need these too (dlopen'd or NEEDED); pull their deps from the host.
for so in "$stage"/mnt/nvidia/lib/*.so*; do
  ldd "$so" 2>/dev/null | awk '/=> \//{print $3}' | while read -r d; do
    case "$d" in */nvidia*|*libnvidia*|*libGLX_nvidia*|*libEGL_nvidia*) ;; *) copy_lib "$d" ;; esac
  done
done

# kmod multi-call binary: insmod/lsmod/modprobe.
for t in insmod lsmod rmmod modprobe; do fr ln -sf /usr/local/bin/kmod "$stage/usr/local/bin/$t"; done

# Module, upstream env helper, our init probe.
fr mkdir -p "$stage/opt/nvgpu"
[ -f "$module" ] && fr install -m 644 "$module" "$stage/opt/nvgpu/virtio_gpu_nv.ko"
fr install -m 644 "$root/upstream/virtio-nvgpu/scripts/rig/guest/guest-nvidia-env.sh" "$stage/opt/nvgpu/"
fr install -m 755 "$probe" "$stage/opt/nvgpu/probe.sh"

# Pack. Size: content + 30% headroom.
used=$(du -sm "$stage" | cut -f1)
size=$(( used * 13 / 10 + 64 ))
rm -f "$img"
fr mkfs.ext4 -q -F -L desklab-exp1 -d "$stage" "$img" "${size}M"
echo "rootfs: $img (${size} MiB, content ${used} MiB)"
