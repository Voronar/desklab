#!/bin/bash
# Exp 4 guest init. Loads virtio_gpu_nv, sets up the NVIDIA GBM/EGL
# environment, and runs the cases named on the kernel cmdline.
#   exp4.cases=c1,c2,...  (default card,card-mods,render)
#     card        gbmprobe on the card node, plain gbm_surface_create
#     card-mods   gbmprobe on the card node, with the six NVIDIA modifiers
#     render      gbmprobe on the render node
#     drminfo     drm_info / modetest on the card node (Step 1)
#     kmscube     kmscube on the card node, atomic (legacy page-flips if that fails)
#     kmscube-legacy  kmscube with legacy page-flips
#     weston      weston --backend=drm on the card node, a Wayland EGL client
#                 inside it, for exp4.secs seconds (default 20)
#     fences      fence forwarding: fenceprobe (EGL native fences), vulkaninfo
#                 + offscreen-draw (Vulkan device creation makes a fence
#                 context), atomic kmscube; fence counters after each
#     shell       print the env, then idle (debugging)
#   exp4.frames=N (per case, default 120), exp4.check=0|1 (CRC per frame, AR24)
#   exp4.size=WxH (default 1920x1080)
export PATH=/usr/local/bin:/usr/bin:/usr/sbin:/bin:/sbin
set -o pipefail
mount -t proc proc /proc 2>/dev/null
mount -t sysfs sys /sys 2>/dev/null
mount -t devtmpfs dev /dev 2>/dev/null
mkdir -p /dev/shm /tmp; mount -t tmpfs tmpfs /dev/shm 2>/dev/null; mount -t tmpfs tmpfs /tmp 2>/dev/null
exec >/dev/console 2>&1
arg() { tr ' ' '\n' < /proc/cmdline | sed -n "s/^$1=//p" | tail -1; }
cases=$(arg exp4.cases); cases=${cases:-card,card-mods,render}
frames=$(arg exp4.frames); frames=${frames:-120}
check=$(arg exp4.check); check=${check:-0}
size=$(arg exp4.size); size=${size:-1920x1080}
secs=$(arg exp4.secs); secs=${secs:-20}

echo "GUEST: kernel $(uname -r)"
if insmod /opt/nvgpu/virtio_gpu_nv.ko; then echo "GUEST: module loaded"; else echo "GUEST: insmod FAILED"; fi
sleep 1
export NVGPU_SHARE=/mnt/nvidia
export XDG_RUNTIME_DIR=/tmp/xdg; mkdir -p -m 700 $XDG_RUNTIME_DIR
. /opt/nvgpu/guest-nvidia-env.sh
nvgpu_env_check >/dev/null || echo "GUEST: env check failed; continuing so the failure is visible"
# GBM and EGL's GBM platform live outside NVIDIA's manifest (exp1-build-rootfs.sh stages them).
export GBM_BACKENDS_PATH=$NVGPU_SHARE/lib/gbm
# NVIDIA's EGL vendor first, then the system's (Mesa), as on a real install.
export __EGL_VENDOR_LIBRARY_DIRS=$__EGL_VENDOR_LIBRARY_DIRS:/usr/share/glvnd/egl_vendor.d
export __EGL_EXTERNAL_PLATFORM_CONFIG_DIRS=$NVGPU_SHARE/share/egl/egl_external_platform.d
card=$(ls /dev/dri/card* 2>/dev/null | head -1)
render=$(ls /dev/dri/renderD* 2>/dev/null | head -1)
echo "GUEST: nodes: $(ls /dev/dri 2>/dev/null | tr '\n' ' ')"
W=${size%x*} H=${size#*x}
kms_stats() { dmesg 2>/dev/null | grep -a 'desklab kms' | tail -${1:-3}; }
run_weston() {
  mkdir -p /tmp/w; export LIBSEAT_BACKEND=seatd
  seatd -g root -l error & spid=$!
  sleep 0.5
  weston --backend=drm --drm-device="${card##*/}" --continue-without-input \
    --shell=desktop --idle-time=0 --log=/tmp/w/weston.log & wpid=$!
  for _ in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] || [ -S "$XDG_RUNTIME_DIR/wayland-0" ] && break; sleep 0.2; done
  sock=$(ls "$XDG_RUNTIME_DIR" | grep '^wayland-[0-9]*$' | head -1)
  echo "GUEST: weston pid $wpid, socket ${sock:-none}"
  if [ -n "$sock" ]; then
    sleep 2
    WAYLAND_DISPLAY=$sock timeout $((secs - 2)) weston-simple-egl 2>&1 | tail -5 &
    cpid=$!
  fi
  sleep "$secs"
  kill $wpid 2>/dev/null; wait $wpid 2>/dev/null
  kill $spid 2>/dev/null
  echo "GUEST: --- weston log"; grep -v '^\s*$' /tmp/w/weston.log | head -120
  kms_stats 4
}
# cosmic-comp on the card node, then three kinds of client inside it:
# weston-simple-egl (EGL via egl-wayland), vkcube (NVIDIA's Vulkan WSI) and
# cosmic-term (libcosmic: iced + wgpu). exp4.clients=egl,vk,term picks them.
# exp4.clients=sync runs tools/wlsync (exp4.iter, exp4.full) for dlp-check SEQ=1.
run_cosmic() {
  mkdir -p /tmp/c; export LIBSEAT_BACKEND=seatd
  clients=$(arg exp4.clients); clients=${clients:-egl,vk,term}
  seatd -g root -l error & spid=$!
  sleep 0.5
  before=$(ls "$XDG_RUNTIME_DIR" | grep '^wayland-[0-9]*$')
  rl=$(arg exp4.rustlog); st=
  [ "$(arg exp4.strace)" = 1 ] && st="strace -f -Z -o /tmp/c/strace.txt"
  RUST_LOG=${rl:-info} $st cosmic-comp > /tmp/c/comp.log 2>&1 & ppid_c=$!
  sock=
  for _ in $(seq 100); do
    sock=$(ls "$XDG_RUNTIME_DIR" | grep '^wayland-[0-9]*$' | grep -vxF "$before" | head -1)
    [ -n "$sock" ] && break; sleep 0.2
  done
  echo "GUEST: cosmic-comp pid $ppid_c, socket ${sock:-none}"
  if [ -n "$sock" ]; then
    sleep 2
    export WAYLAND_DISPLAY=$sock
    for cl in $(echo "$clients" | tr ',' ' '); do
      case $cl in
        egl)  timeout $((secs - 2)) weston-simple-egl > /tmp/c/egl.log 2>&1 & ;;
        vk)   timeout $((secs - 2)) vkcube --wsi wayland > /tmp/c/vk.log 2>&1 & ;;
        term) timeout $((secs - 2)) cosmic-term > /tmp/c/term.log 2>&1 & ;;
        sync) it=$(arg exp4.iter); fu=$(arg exp4.full)
              ITER=${it:-400} FULL=${fu:-0} SECS=$((secs - 4)) wlsync > /tmp/c/sync.log 2>&1 & ;;
      esac
      sleep 1
    done
    unset WAYLAND_DISPLAY
  fi
  sleep "$secs"
  kill $ppid_c 2>/dev/null; sleep 1; kill -9 $ppid_c 2>/dev/null
  kill $spid 2>/dev/null
  if [ -s /tmp/c/strace.txt ]; then
    echo "GUEST: --- failing syscalls (strace -Z), most common first"
    sed 's/^[0-9]* //; s/0x[0-9a-f]*/X/g' /tmp/c/strace.txt | sort | uniq -c | sort -rn | head -60 | cut -c1-220
    echo "GUEST: --- failing ioctls and device opens, in order"
    grep -a 'ioctl(\|/dev/dri\|/dev/nvidia\|renderD\|card0' /tmp/c/strace.txt | head -80 | cut -c1-240
  fi
  if [ -n "$(arg exp4.rustlog)" ]; then
    echo "GUEST: --- comp log (full, debug)"; grep -av 'x11_sockets' /tmp/c/comp.log | head -400 | cut -c1-260
  fi
  [ -s /tmp/c/term.log ] && { echo "GUEST: --- term log (full)"; head -30 /tmp/c/term.log | cut -c1-240; }
  [ -s /tmp/c/sync.log ] && { echo "GUEST: --- wlsync log"; head -30 /tmp/c/sync.log | cut -c1-240; }
  for f in comp egl vk term; do
    [ -s /tmp/c/$f.log ] || continue
    echo "GUEST: --- $f log (errors, warnings, sync, render)"
    grep -ai 'error\|warn\|panic\|sync\|fence\|render\|nvidia\|egl\|gbm\|kms\|drm\|output\|mode' /tmp/c/$f.log | grep -v '^\s*$' | head -${COSMIC_LINES:-60} | cut -c1-240
  done
  if grep -q 'drm.debug' /proc/cmdline; then
    echo "GUEST: --- drm debug (atomic rejections)"
    dmesg | grep -a '\[drm:' | grep -av 'drm_mode_object_get\|drm_mode_object_put\|drm_gem\|drm_ioctl\|drm_open\|drm_release\|drm_file\|drm_lastclose\|drm_master' | head -${DRM_LINES:-40} | cut -c1-220
  fi
  kms_stats 4
}
fmt=XR24; [ "$check" = 1 ] && fmt=AR24
seq0=0
for c in $(echo "$cases" | tr ',' ' '); do
  echo "GUEST: ---- case $c ----"
  case $c in
    card)      W=$W H=$H FRAMES=$frames FOURCC=$fmt CHECK=$check SEQ0=$seq0 MODS=0 gbmprobe "$card" 2>&1 ;;
    race-none|race-wait)  # positive/negative control for dlp-check SEQ=1: heavy frames, presented without / with a GPU wait
               ld=$(arg exp4.load); W=$W H=$H FRAMES=$frames FOURCC=XR24 SEQ0=$seq0 MODS=0 LOAD=${ld:-20000} SYNC=${c#race-} gbmprobe "$card" 2>&1 ;;
    card-mods) W=$W H=$H FRAMES=$frames FOURCC=$fmt CHECK=$check SEQ0=$seq0 MODS=1 gbmprobe "$card" 2>&1 ;;
    render)    W=$W H=$H FRAMES=$frames FOURCC=$fmt CHECK=$check SEQ0=$seq0 MODS=0 gbmprobe "$render" 2>&1 ;;
    drminfo)   drm_info "$card" 2>&1 | head -200; modetest -M nvidia-drm -c -p 2>&1 | head -60 ;;
    kmscube)   timeout 60 kmscube -D "$card" -A -m 0x0300000000606014 -c "$frames" 2>&1 | tail -15 ||
                 { echo "GUEST: atomic kmscube failed, legacy flips:"; timeout 60 kmscube -D "$card" -m 0x0300000000606014 -c "$frames" 2>&1 | tail -15; } ;;
    kmscube-legacy) timeout 60 kmscube -D "$card" -m 0x0300000000606014 -c "$frames" 2>&1 | tail -15 ;;
    weston)    run_weston ;;
    cosmic)    run_cosmic ;;
    smithay)   RUST_LOG=${rl:-info} smithayprobe "$card" 2>&1 | cut -c1-300 | tail -40 ;;
    fences)    fs() { echo "GUEST: fence_stats: $(cat /sys/module/virtio_gpu_nv/parameters/fence_stats 2>&1)"; }
               fs; LOAD=$(arg exp4.load) ITER=$(arg exp4.iter) timeout 120 fenceprobe "$render" 2>&1; fs
               timeout 30 vulkaninfo --summary 2>&1 | grep -a 'deviceName\|driverVersion' ; timeout 60 offscreen-draw 2>&1 | tail -3; fs
               timeout 60 kmscube -D "$card" -A -m 0x0300000000606014 -c "$frames" 2>&1 | tail -6; fs
               dmesg | grep -a 'virtio-gpu-nv' | grep -aiv 'present\|kms' | tail -10 ;;
    shell)     env | sort; ls -la /dev/dri; sleep 3600 ;;
    *)         echo "GUEST: unknown case $c" ;;
  esac
  echo "GUEST: case $c rc=$?"
  case $c in weston|cosmic) ;; *) kms_stats 2 ;; esac
  seq0=$((seq0 + 1000))
done
echo "GUEST: DONE"
sync
echo o > /proc/sysrq-trigger 2>/dev/null
sleep 30
