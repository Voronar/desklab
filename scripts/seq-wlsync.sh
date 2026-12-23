#!/usr/bin/env bash
# Does a compositor in the guest ever scan out a half-drawn or stale client frame?
# Runs tools/wlsync fullscreen in the guest's session and reads every scanned-out
# frame back with dlp-check SEQ=1. The VM must be running (scripts/cosmic-nvgpu-run.sh)
# with the user logged in; the viewer is stopped for the run and restarted afterwards.
#   scripts/seq-wlsync.sh <vm: arch|nixos|cosmic-nvgpu> [ITER:FRAMES ...]   (default 2000:600 20000:250)
# ITER is the shader load (20000: about 65 ms of GPU time per frame).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
vm=${1:?vm name}; shift
[ $# -gt 0 ] || set -- 2000:600 20000:250
run=$root/build/run/$vm
[ -f "$run/known_hosts" ] && export KNOWN=$run/known_hosts
gssh=$root/scripts/gssh
viewer=$root/build/target-viewer/release/desklab-viewer
tag=seq-wlsync-$(date +%H%M%S)
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1; export HYPRLAND_INSTANCE_SIGNATURE=$(ls $XDG_RUNTIME_DIR/hypr 2>/dev/null | head -1);'

$gssh 'cat > /tmp/wlsync && chmod +x /tmp/wlsync' < "$root/build/exp4/wlsync"
pkill -INT -f "desklab-viewer .*/$vm/present.sock" || true
for _ in $(seq 20); do pgrep -f "desklab-viewer .*/$vm/present.sock" >/dev/null || break; sleep 0.2; done
pgrep -f "desklab-viewer .*/$vm/present.sock" >/dev/null && { echo "viewer still running" >&2; exit 1; }
restore() {
  $gssh "$env pkill -x wlsync; [ -z \"\$HYPRLAND_INSTANCE_SIGNATURE\" ] || hyprctl dispatch 'hl.dsp.focus({ workspace = 1 })'" >/dev/null 2>&1 || true
  nohup "$viewer" "$run/present.sock" --qmp "$run/qmp.sock" --log "$run/logs/$tag.viewer.csv" > "$run/logs/$tag.viewer.txt" 2>&1 &
  echo "viewer restarted"
}
trap restore EXIT
# Hyprland: an empty workspace, so the user's windows keep their layout.
$gssh "$env [ -z \"\$HYPRLAND_INSTANCE_SIGNATURE\" ] || hyprctl dispatch 'hl.dsp.focus({ workspace = 9 })'"
for spec in "$@"; do
  iter=${spec%:*} frames=${spec#*:}
  out=$run/logs/$tag.$iter.check.txt dump=$root/build/exp4/shots/$tag-$iter; mkdir -p "$dump"
  # The client first, so the compositor's open animation is over when reading starts.
  $gssh "$env FULL=1 ITER=$iter SECS=90 setsid /tmp/wlsync > /tmp/wlsync.log 2>&1 < /dev/null & sleep 2.5"
  SEQ=1 DUMP=$dump DUMP_EVERY=$((frames / 2)) timeout 60 "$root/build/exp2/dlp-check" "$run/present.sock" "$frames" > "$out" 2>&1 || echo "dlp-check exit $?"
  $gssh 'pkill -x wlsync; sleep 0.5; tail -3 /tmp/wlsync.log' || true
  echo "== ITER $iter:"; grep -E 'SEQ' "$out" | tail -4 || true; tail -2 "$out"; echo "dumps: $dump"
done
