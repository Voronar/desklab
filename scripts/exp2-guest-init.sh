#!/bin/bash
# Exp 2 guest init (Step 1): load the patched virtio_gpu_nv, then render with
# the presenter in guest mode, which presents every frame through
# NVGPU_PRESENT. On the host, dlp-check reads the exported dma-bufs back and
# its CRCs are compared with the CRCs printed here.
# Kernel cmdline: exp2.frames=N (per size, default 60), exp2.fps=N (default 30),
#   exp2.check=0|1 (default 1), exp2.sizes=WxH,WxH (default 500x400,512x400,1920x1080).
export PATH=/usr/local/bin:/usr/bin:/usr/sbin:/bin:/sbin
mount -t proc proc /proc 2>/dev/null
mount -t sysfs sys /sys 2>/dev/null
mount -t devtmpfs dev /dev 2>/dev/null
mkdir -p /dev/shm /tmp; mount -t tmpfs tmpfs /dev/shm 2>/dev/null; mount -t tmpfs tmpfs /tmp 2>/dev/null
exec >/dev/console 2>&1
arg() { tr ' ' '\n' < /proc/cmdline | sed -n "s/^$1=//p" | tail -1; }
frames=$(arg exp2.frames); frames=${frames:-60}
fps=$(arg exp2.fps); fps=${fps:-30}
check=$(arg exp2.check); check=${check:-1}
sizes=$(arg exp2.sizes); sizes=${sizes:-500x400,512x400,1920x1080}

echo "GUEST: kernel $(uname -r)"
if insmod /opt/nvgpu/virtio_gpu_nv.ko; then echo "GUEST: module loaded"; else echo "GUEST: insmod FAILED"; fi
sleep 1
export NVGPU_SHARE=/mnt/nvidia
export XDG_RUNTIME_DIR=/tmp/xdg; mkdir -p -m 700 $XDG_RUNTIME_DIR
. /opt/nvgpu/guest-nvidia-env.sh
nvgpu_env_check >/dev/null || echo "GUEST: env check failed; continuing so the failure is visible"
node=$(ls /dev/dri/renderD* 2>/dev/null | head -1)
echo "GUEST: render node $node"
seq0=0
for wh in $(echo "$sizes" | tr ',' ' '); do
  set -- $(echo "$wh" | tr 'x' ' ')
  echo "GUEST: ---- present ${1}x$2, $frames frames at $fps fps ----"
  W=$1 H=$2 FRAMES=$frames FPS=$fps CHECK=$check SEQ0=$seq0 presenter "$node" 2>&1
  echo "GUEST: presenter rc=$?"
  seq0=$((seq0 + 1000))
done
echo "GUEST: DONE"
sync
echo o > /proc/sysrq-trigger 2>/dev/null
sleep 30
