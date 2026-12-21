#!/bin/bash
# Exp 1 guest init: load virtio_gpu_nv, check the NVIDIA stack, render offscreen, power off.
# Based on upstream scripts/rig/guest/guest-probe-vulkan.sh, minus virtiofs
# (the host's driver userspace is baked into the image at /mnt/nvidia).
export PATH=/usr/local/bin:/usr/bin:/usr/sbin:/bin:/sbin
mount -t proc proc /proc 2>/dev/null
mount -t sysfs sys /sys 2>/dev/null
mount -t devtmpfs dev /dev 2>/dev/null
mkdir -p /dev/shm /tmp; mount -t tmpfs tmpfs /dev/shm 2>/dev/null; mount -t tmpfs tmpfs /tmp 2>/dev/null
exec >/dev/console 2>&1

echo "GUEST: kernel $(uname -r)"
if insmod /opt/nvgpu/virtio_gpu_nv.ko; then echo "GUEST: module loaded"; else echo "GUEST: insmod FAILED"; fi
sleep 1
ls -l /dev/nvidia* /dev/dri 2>&1 | sed 's/^/GUEST: /'

export NVGPU_SHARE=/mnt/nvidia
export XDG_RUNTIME_DIR=/tmp/xdg; mkdir -p -m 700 $XDG_RUNTIME_DIR
. /opt/nvgpu/guest-nvidia-env.sh
nvgpu_env_check || echo "GUEST: continuing anyway so the failure is visible"

echo "GUEST: ---- nvidia-smi ----"
/mnt/nvidia/bin/nvidia-smi 2>&1 | head -14
echo "GUEST: ---- vulkaninfo ----"
VK_LOADER_DEBUG=error,warn vulkaninfo --summary > /tmp/vk.txt 2>/tmp/vk.err
echo "GUEST: vulkaninfo rc=$?"
sed -n '/Devices:/,$p' /tmp/vk.txt | grep -E 'deviceName|driverName|driverInfo|deviceType' | sed 's/^/GUEST: /'
grep -iE 'error|warn' /tmp/vk.err | head -10 | sed 's/^/GUEST: /'
echo "GUEST: ---- loader trace (failed opens) ----"
LD_DEBUG=libs vulkaninfo --summary >/dev/null 2>/tmp/ld.txt
grep -E "cannot open|not found|error" /tmp/ld.txt | sort -u | head -15 | sed 's/^/GUEST: ld: /'
grep -o "trying file=[^ ]*" /tmp/ld.txt | sort -u | grep -v -E "/lib/x86_64|/usr/lib/x86_64|/mnt/nvidia/lib/" | head -10 | sed 's/^/GUEST: ld-other: /'
echo "GUEST: ---- offscreen-draw ----"
cd /tmp && offscreen-draw /tmp/out.ppm 2>&1
echo "GUEST: offscreen-draw rc=$?"
echo "GUEST: ---- frameloop ----"
for spec in "draw 1 600" "readback 1 600" "draw 1000 300" "draw 4000 120"; do
  set -- $spec; MODE=$1 INSTANCES=$2 FRAMES=$3 frameloop 2>&1 | grep -E "frameloop|FAIL"
done
echo "GUEST: DONE"
sync
# Ask the kernel to power off (ACPI S5 -> nesbox exits). The request runs
# asynchronously on a workqueue, so init must stay alive until it lands.
echo o > /proc/sysrq-trigger 2>/dev/null
sleep 30
echo "GUEST: still alive 30s after power-off request"
