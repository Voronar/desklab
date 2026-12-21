#!/usr/bin/env bash
# Exp 0 control measurement against a running control VM (see run-control-vm.sh).
# Usage: scripts/measure-control.sh <label> [seconds]
# Prints: guest renderer, GL gears FPS (presented, vsync-bound), Vulkan cube
# frames/s when Vulkan runs on Venus, host QEMU CPU and GPU memory.
set -euo pipefail
label=${1:?label}
secs=${2:-30}
root=$(cd "$(dirname "$0")/.." && pwd)
g="$root/scripts/gssh"
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1;'
out="$root/build/results/$label-$(date +%Y%m%d-%H%M%S).txt"
mkdir -p "$(dirname "$out")"

qpid=$(pgrep -f 'qemu-system-x86_64 -name desklab-' | head -1)
[ -n "$qpid" ] || { echo "no desklab VM running" >&2; exit 1; }

cpu_ticks() { awk '{print $14+$15}' "/proc/$qpid/stat"; }

{
  echo "# $label  $(date -Is)  qemu pid $qpid"
  echo "## guest renderer"
  "$g" "$env eglinfo -B -p wayland 2>/dev/null | grep -E 'OpenGL (core|ES) profile renderer' | head -2"
  "$g" "vulkaninfo --summary 2>/dev/null | grep -E 'deviceName|driverName' | head -2"

  echo "## GL: es2gears_wayland ${secs}s"
  a=$(cpu_ticks)
  "$g" "$env timeout $secs stdbuf -oL es2gears_wayland 2>&1 | grep -i fps" || true
  b=$(cpu_ticks)
  echo "host qemu CPU: $(( (b - a) / secs ))% of one core"

  if "$g" "vulkaninfo --summary 2>/dev/null | grep -q 'driverName *= venus'"; then
    frames=$((secs * 60))
    echo "## Vulkan: vkcube, $frames frames (FIFO, 60 Hz bound)"
    a=$(cpu_ticks)
    "$g" "$env s=\$(date +%s.%N); timeout $((secs * 3)) vkcube --wsi wayland --c $frames >/dev/null 2>&1; rc=\$?; e=\$(date +%s.%N); awk -v s=\$s -v e=\$e -v rc=\$rc -v n=$frames 'BEGIN{printf \"rc=%d elapsed=%.2fs fps=%.1f\\n\", rc, e-s, n/(e-s)}'"
    b=$(cpu_ticks)
    echo "host qemu CPU: $(( (b - a) / secs ))% of one core (over ~${secs}s)"
  else
    echo "## Vulkan: guest Vulkan is not Venus, skipped"
  fi

  echo "## host GPU memory held by qemu"
  nvidia-smi --query-compute-apps=pid,used_memory --format=csv,noheader 2>/dev/null | grep "^$qpid," || echo "qemu not listed by nvidia-smi"
  echo "## host QEMU GL errors so far"
  log=$(ls -t "$root"/build/*.log | head -1)
  echo "$(grep -c -E 'eglMakeCurrent failed|fence sync' "$log" || true) in $(basename "$log")"
} 2>&1 | tee "$out"
echo "saved: $out"
