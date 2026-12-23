#!/usr/bin/env bash
# Frame rate and latency of a guest desktop, as shown by the viewer (about 45 s).
# Runs tools/wlsync fullscreen: continuously with a trivial and a light shader, then with
# sporadic updates (one frame per 200 ms, like typing). The VM must be running with the
# user logged in, and the viewer window must stay visible; the viewer is restarted for
# each case, because it writes its CSV when it exits.
#   scripts/desk-latency.sh <vm> [ITER:GAP_MS:SECS ...]   (default 1:0:8 400:0:8 1:200:16)
# guest: commit->presented in the guest compositor. host: the viewer's CSV, frames
# presented on the panel and recv->presented. Unlocked GPU clocks: development numbers.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
vm=${1:?vm name}; shift
[ $# -gt 0 ] || set -- 1:0:8 400:0:8 1:200:16
run=$root/build/run/$vm
[ -f "$run/known_hosts" ] && export KNOWN=$run/known_hosts
gssh=$root/scripts/gssh
viewer=$root/build/target-viewer/release/desklab-viewer
tag=latency-$(date +%H%M%S)
stop_viewer() {
  pkill -INT -f "desklab-viewer .*/$vm/present.sock" || return 0
  for _ in $(seq 50); do pgrep -f "desklab-viewer .*/$vm/present.sock" >/dev/null || return 0; sleep 0.1; done
  echo "viewer still running" >&2; exit 1
}
start_viewer() {
  nohup "$viewer" "$run/present.sock" --qmp "$run/qmp.sock" --log "$run/logs/$tag$1.viewer.csv" > "$run/logs/$tag$1.viewer.txt" 2>&1 &
}
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 HYPRLAND_INSTANCE_SIGNATURE=$(ls /run/user/1000/hypr 2>/dev/null | head -1);'
hypr='[ -z "$HYPRLAND_INSTANCE_SIGNATURE" ] || hyprctl dispatch'
$gssh 'cat > /tmp/wlsync && chmod +x /tmp/wlsync' < "$root/build/exp4/wlsync"
trap 'stop_viewer; start_viewer ""; $gssh "$env $hypr '\''hl.dsp.focus({ workspace = 1 })'\''" >/dev/null 2>&1 || true' EXIT
$gssh "$env $hypr 'hl.dsp.focus({ workspace = 9 })'" >/dev/null
for spec in "$@"; do
  IFS=: read -r iter gap secs <<< "$spec"
  csv=$run/logs/$tag-$iter-$gap.viewer.csv
  stop_viewer; start_viewer "-$iter-$gap"; sleep 1
  echo "== ITER $iter, gap $gap ms"
  (sleep $((secs / 2 + 1)); echo "gpu: $(nvidia-smi --query-gpu=pstate,clocks.gr,clocks.mem,utilization.gpu --format=csv,noheader)") &
  $gssh "$env FULL=1 ITER=$iter GAP_MS=$gap SECS=$secs timeout $((secs + 10)) /tmp/wlsync 2>&1 | tail -2" | sed 's/^/guest: /'
  stop_viewer
  tail -n +2 "$csv" | python3 -I -c '
import sys
rows = [l.strip().split(",") for l in sys.stdin if l.strip()]
rows = [(int(r[4]), int(r[6]), int(r[7])) for r in rows if len(r) >= 9 and r[6].isdigit() and int(r[6])]
rows = rows[20:-10]                      # open/close animations
if len(rows) < 10: sys.exit("host: too few presented frames (viewer hidden?)")
q = lambda v, p: sorted(v)[min(len(v) - 1, int(len(v) * p))]
gap = [(b[1] - a[1]) / 1e6 for a, b in zip(rows, rows[1:])]
lat = [(p - r) / 1e6 for r, p, _ in rows]
hz = 1e9 / rows[-1][2] if rows[-1][2] else 0
fps = (len(rows) - 1) / ((rows[-1][1] - rows[0][1]) / 1e9)
print(f"host: {len(rows)} frames, {fps:.1f} fps on a {hz:.0f} Hz panel; interval p50 {q(gap,.5):.2f} p95 {q(gap,.95):.2f} p99 {q(gap,.99):.2f} max {max(gap):.1f} ms; "
      f"gaps over 1.5 refreshes {sum(g > 1.5e3 / hz for g in gap) if hz else 0}")
print(f"host: recv->presented p50 {q(lat,.5):.1f} p95 {q(lat,.95):.1f} p99 {q(lat,.99):.1f} ms")
'
done
