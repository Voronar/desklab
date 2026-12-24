#!/usr/bin/env bash
# Guest tools v0 (Exp 3): install virtio-nvgpu's guest side into a stock
# guest (Pop!_OS 26.04, Fedora 45) over SSH, the way VirtualBox Guest
# Additions would:
#   - virtio_gpu_nv.ko (our patched tree) built by DKMS for the guest's kernel
#   - the HOST's NVIDIA userspace (it must match the host driver, not the guest's
#     distro packages) in /opt/desklab/nvidia, registered system-wide
#   - the distro's NVIDIA kernel modules kept from loading (they would claim
#     char major 195 / /dev/nvidiactl), its NVIDIA userspace removed
# The guest must be running with passwordless sudo for its user: `VM=<name>` for one
# started by `desklab up`, or without it one on port 2222 (scripts/run-control-vm.sh safe <disk>).
#   STAGE=<dir>  host userspace from `nvgpu-userspace --stage` (default build/exp4/nvidia-stage)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
stage=${STAGE:-$root/build/exp4/nvidia-stage}
gssh=$root/scripts/gssh
ver=$(ls "$stage/lib" | sed -n 's/^libnvidia-glcore\.so\.//p')
[ -n "$ver" ] || { echo "no NVIDIA userspace in $stage" >&2; exit 1; }
host=$(cat /sys/module/nvidia/version 2>/dev/null || echo none)
[ "$ver" = "$host" ] || {
  echo "$stage has the libraries of NVIDIA $ver, but the host runs $host: run scripts/build.sh userspace" >&2; exit 1; }
$gssh 'sudo -n true' 2>/dev/null || {
  echo "the guest user needs passwordless sudo (in the guest:" >&2
  echo "  echo 'user ALL=(ALL) NOPASSWD: ALL' | sudo tee /etc/sudoers.d/90-desklab)" >&2
  exit 1; }

echo "guest tools: host userspace $ver from $stage" >&2
$gssh 'rm -rf /tmp/desklab-gt && mkdir -p /tmp/desklab-gt/src /tmp/desklab-gt/nvidia /tmp/desklab-gt/egl'
tar -C "$root/upstream/virtio-nvgpu/driver" --exclude='*.o' --exclude='*.ko' --exclude='*.mod*' \
  --exclude='.*.cmd' --exclude='Module.symvers' --exclude='modules.order' -cf - . |
  $gssh 'tar -C /tmp/desklab-gt/src -xf -'
tar -C "$stage" -chf - . | $gssh 'tar -C /tmp/desklab-gt/nvidia -xf -'
# EGL external platforms (GBM, Wayland, X) from the host; nvidia-stage doesn't carry them.
tar -C /usr/share/egl/egl_external_platform.d -chf - . | $gssh 'tar -C /tmp/desklab-gt/egl -xf -'
$gssh "sudo -n env NV_VER=$ver bash -s" < "$root/scripts/guest-tools-guest.sh"
