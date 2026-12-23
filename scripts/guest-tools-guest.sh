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
  *" arch "*) family=arch gbmdir=/usr/lib/gbm ;;
  *" debian "*|*" ubuntu "*) family=debian gbmdir=/usr/lib/x86_64-linux-gnu/gbm ;;
  *) log "unsupported distro: $ID"; exit 1 ;;
esac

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
  # Arch: nothing to remove on a minimal install. A distro driver there may be a
  # dependency of the desktop (opengl-driver), so leave removing it to the user.
  pkgs=$(pacman -Qq | grep -E '^(lib32-)?(nvidia|opencl-nvidia)(-|$)' | grep -vE '^nvidia-settings$' || true)
  [ -z "$pkgs" ] || { log "remove the distro's NVIDIA driver first: $(echo $pkgs)"; exit 1; }
  pacman -S --noconfirm --needed dkms gcc make egl-wayland >/tmp/desklab-gt/pacman.log 2>&1 ||
    { tail -20 /tmp/desklab-gt/pacman.log; exit 1; }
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
# GBM, X and wayland2 platforms from the host. 10_nvidia_wayland.json stays with the
# distro's libnvidia-egl-wayland1 package.
for j in "$gt"/egl/*.json; do
  case ${j##*/} in 10_nvidia_wayland.json) continue ;; esac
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
log "module: $(modinfo -n virtio_gpu_nv) ($(modinfo -F vermagic virtio_gpu_nv | cut -d' ' -f1))"

if [ $family = arch ]; then mkinitcpio -P; else update-initramfs -u; fi >/tmp/desklab-gt/initramfs.log 2>&1 ||
  log "initramfs update failed (see /tmp/desklab-gt/initramfs.log)"
log "libs: $(ldconfig -p | grep -c "$opt") entries from $opt; libEGL_nvidia -> $(ldconfig -p | awk '/libEGL_nvidia.so.0 /{print $NF; exit}')"
log "done; boot with scripts/cosmic-nvgpu-run.sh"
