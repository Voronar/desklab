#!/usr/bin/env bash
# Guest side of scripts/guest-tools-install.sh; runs as root in the guest, with
# the payload in /tmp/desklab-gt (src = driver tree, nvidia = host userspace,
# egl = host EGL external platform manifests) and NV_VER = the host driver version.
set -euo pipefail
gt=/tmp/desklab-gt
opt=/opt/desklab/nvidia
export DEBIAN_FRONTEND=noninteractive
log() { echo "guest-tools: $*" >&2; }
. /etc/os-release
case " $ID ${ID_LIKE:-} " in
  *" fedora "*) family=fedora gbmdir=/usr/lib64/gbm ;;
  *" debian "*|*" ubuntu "*) family=debian gbmdir=/usr/lib/x86_64-linux-gnu/gbm ;;
  *) log "unsupported distro: $ID"; exit 1 ;;
esac

# 0. What the module needs to build, then a trial build: if this fails, nothing in the guest
#    has changed yet.
quiet() { # log name, command...
  local l=/tmp/desklab-gt/$1.log; shift
  "$@" >"$l" 2>&1 || { tail -20 "$l"; log "failed: $*"; exit 1; }
}
if [ $family = fedora ]; then
  # dkms wants kernel-devel-matched; without a version that brings in a second, newer kernel.
  quiet packages dnf install -y dkms gcc make egl-wayland "kernel-devel-matched-$(uname -r)"
  # The line above may upgrade libzstd alone; zstd refuses another version, and dracut needs it.
  quiet zstd dnf upgrade -y zstd
fi
cp -a "$gt/src" "$gt/trial"
quiet trial make -j"$(nproc)" -C "/lib/modules/$(uname -r)/build" M="$gt/trial" CONFIG_VIRTIO_GPU_NV=m modules
rm -rf "$gt/trial"

# 1. The distro's NVIDIA kernel modules must never load: there is no NVIDIA PCI
#    device, and nvidia.ko would take char major 195 from virtio_gpu_nv.
cat > /etc/modprobe.d/desklab-nvgpu.conf <<'EOF'
# desklab guest tools: the GPU is virtio-nvgpu (virtio_gpu_nv). NVIDIA's own
# kernel modules and nouveau must not load.
blacklist nouveau
install nouveau /bin/false
install nvidia /bin/false
install nvidia_drm /bin/false
install nvidia_modeset /bin/false
install nvidia_uvm /bin/false
install nvidia_peermem /bin/false
# virtio-nvgpu uses virtio device id 45, which the virtio spec (and Linux,
# VIRTIO_ID_SPI) assigns to SPI; a distro kernel's spi_virtio would bind it first.
blacklist spi_virtio
install spi_virtio /bin/false
EOF
for u in nvidia-powerd nvidia-persistenced; do systemctl disable --now "$u" 2>/dev/null || true; done

# 2. Remove the distro's NVIDIA driver (kernel module + userspace): its userspace
#    is a different release from the host's and the host driver refuses it.
#    Version-independent pieces (libnvidia-egl-wayland1, nvidia-settings) stay.
if [ $family = debian ]; then
pkgs=$(dpkg-query -W -f '${Package}:${Architecture} ${db:Status-Abbrev}\n' |
  awk '$2 ~ /^ii/ {print $1}' |
  grep -E '^(lib)?nvidia-.*-[0-9]{3}(-[0-9.]+)?:|^xserver-xorg-video-nvidia-[0-9]{3}:' || true)
if [ -n "$pkgs" ]; then
  log "removing distro NVIDIA packages: $(echo $pkgs)"
  apt-get remove -y --purge $pkgs >/tmp/desklab-gt/apt.log 2>&1 || { tail -20 /tmp/desklab-gt/apt.log; exit 1; }
fi
else
  # Nothing to remove on a stock install. A driver there was the user's choice, and may be a
  # dependency of the desktop, so leave removing it to them.
  pkgs=$(rpm -qa --qf '%{NAME}\n' | grep -E '^(akmod-|kmod-|xorg-x11-drv-)nvidia' || true)
  [ -z "$pkgs" ] || { log "remove the distro's NVIDIA driver first: $(echo $pkgs)"; exit 1; }
fi

# 3. Host NVIDIA userspace, system-wide.
rm -rf "$opt"; mkdir -p /opt/desklab
cp -a "$gt/nvidia" "$opt"
echo "$opt/lib" > /etc/ld.so.conf.d/00-desklab-nvidia.conf
ldconfig
mkdir -p /etc/glvnd/egl_vendor.d /etc/vulkan/icd.d /etc/vulkan/implicit_layer.d \
  /etc/egl/egl_external_platform.d /usr/share/nvidia
cp "$opt/share/glvnd/egl_vendor.d/10_nvidia.json" /etc/glvnd/egl_vendor.d/
cp "$opt/share/vulkan/icd.d/nvidia_icd.json" /etc/vulkan/icd.d/
cp "$opt/share/vulkan/implicit_layer.d/nvidia_layers.json" /etc/vulkan/implicit_layer.d/
# GBM and X platforms from the host. 10_nvidia_wayland.json stays with the distro's
# egl-wayland package. NVIDIA prefers the newer egl-wayland2 (09_nvidia_wayland2.json), which
# starts a frame only when the last one is reported as shown; here that report comes a few ms
# into the refresh, and programs drop to half rate for seconds at a time (docs/findings/frame-rates-and-pointer.md).
# So it is used only when the older one is missing.
v1=$(ls /usr/share/egl/egl_external_platform.d/10_nvidia_wayland.json 2>/dev/null || true)
[ -z "$v1" ] || rm -f /etc/egl/egl_external_platform.d/09_nvidia_wayland2.json
for j in "$gt"/egl/*.json; do
  case ${j##*/} in
    10_nvidia_wayland.json) continue ;;
    09_nvidia_wayland2.json) [ -z "$v1" ] || continue ;;
  esac
  cp "$j" /etc/egl/egl_external_platform.d/
done
cp "$opt/lib/nvidia-application-profiles-$NV_VER-rc" /usr/share/nvidia/
# NVIDIA's GBM backend: Mesa's libgbm looks in its default dir.
mkdir -p $gbmdir
ln -sfn "$opt/lib/libnvidia-allocator.so.1" $gbmdir/nvidia-drm_gbm.so
for b in nvidia-smi nvidia-debugdump; do ln -sfn "$opt/bin/$b" /usr/local/bin/$b; done
echo "$NV_VER" > /opt/desklab/host-driver-version

# 4. virtio_gpu_nv through DKMS, so kernel updates rebuild it.
name=virtio-gpu-nv dver=0.1
dkms remove "$name/$dver" --all >/dev/null 2>&1 || true
rm -rf "/usr/src/$name-$dver"; cp -a "$gt/src" "/usr/src/$name-$dver"
cat > "/usr/src/$name-$dver/dkms.conf" <<EOF
PACKAGE_NAME="$name"
PACKAGE_VERSION="$dver"
MAKE[0]="make -C \${kernel_source_dir} M=\${dkms_tree}/\${PACKAGE_NAME}/\${PACKAGE_VERSION}/build CONFIG_VIRTIO_GPU_NV=m modules"
CLEAN="make -C \${kernel_source_dir} M=\${dkms_tree}/\${PACKAGE_NAME}/\${PACKAGE_VERSION}/build clean"
BUILT_MODULE_NAME[0]="virtio_gpu_nv"
DEST_MODULE_LOCATION[0]="/updates/dkms"
AUTOINSTALL="yes"
EOF
dkms install "$name/$dver" -k "$(uname -r)" >/tmp/desklab-gt/dkms.log 2>&1 || { tail -30 /tmp/desklab-gt/dkms.log; exit 1; }
if [ $family = fedora ]; then
  # A new kernel becomes the default even when the module did not build for it, and would
  # start without a picture. Runs after DKMS and after the boot entry is chosen.
  mkdir -p /etc/kernel/install.d
  cat > /etc/kernel/install.d/99-zz-desklab.install <<'EOF'
#!/usr/bin/bash
[ "$1" = add ] || exit 0
modinfo -k "$2" virtio_gpu_nv >/dev/null 2>&1 && exit 0
old=/boot/vmlinuz-$(uname -r)
[ "$2" != "$(uname -r)" ] && [ -e "$old" ] && grubby --set-default "$old" >/dev/null
echo "desklab: no virtio_gpu_nv for kernel $2, the default stays $(uname -r). See: dkms status" >&2
exit 0
EOF
  chmod 755 /etc/kernel/install.d/99-zz-desklab.install
fi
log "module: $(modinfo -n virtio_gpu_nv) ($(modinfo -F vermagic virtio_gpu_nv | cut -d' ' -f1))"

# Copied from /tmp, so SELinux labels have to be set for the new place.
if command -v restorecon >/dev/null; then
  restorecon -RF /opt/desklab /etc/kernel /etc/ld.so.conf.d /etc/modprobe.d /etc/glvnd /etc/vulkan /etc/egl \
    /usr/share/nvidia /usr/src/$name-$dver $gbmdir /usr/local/bin
fi
case $family in
  fedora) dracut -f --kver "$(uname -r)" ;;
  debian) update-initramfs -u ;;
esac >/tmp/desklab-gt/initramfs.log 2>&1 ||
  { tail -5 /tmp/desklab-gt/initramfs.log; log "initramfs update failed"; exit 1; }
log "libs: $(ldconfig -p | grep -c "$opt") entries from $opt; libEGL_nvidia -> $(ldconfig -p | awk '/libEGL_nvidia.so.0 /{print $NF; exit}')"
log "done; power off, then start it with desklab up"
