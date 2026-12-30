#!/usr/bin/env bash
# Frame rate with a desktop shell on screen, as shown by the viewer (about 45 s).
# `desklab test perf` runs its client fullscreen, which hides the shell; here wlsync is a tiled
# window next to the shell's bar and dock. Three phases in one viewer run:
#   idle     wlsync draws continuously, the shell only shows its bar
#   busy     the same, while the shell's panels open and close
#   panels   only the shell's panels (no wlsync): the rate of the shell's own animations
#   scripts/shell-fps.sh <guest> [ITER] [SECS]   (default 400, 10 s per phase)
# Env: PHASES="idle busy panels" (idle works with any shell; the others need DMS)
#      DRAW_ENV  extra environment for wlsync, e.g. another EGL platform library
# The VM must be running with DMS (Dux Modular Shell) on Hyprland, and the viewer window
# must stay visible. Unlocked GPU clocks: development numbers.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
vm=${1:?vm name} iter=${2:-400} secs=${3:-10} phases=${PHASES:-idle busy panels}
export VM=$vm
gssh=$root/scripts/gssh
now() { python3 -I -c 'import time; print(time.monotonic_ns())'; }   # the viewer CSV's clock
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 HYPRLAND_INSTANCE_SIGNATURE=$(ls /run/user/1000/hypr | head -1);'
# Panels one after another, each open 0.6 s; every call checked, so a silent IPC failure shows.
panels='n=0; bad=0; end=$((SECONDS + '$secs')); while [ $SECONDS -lt $end ]; do
  for p in launcher control-center dash notifications; do
    for a in open close; do
      if [ $p-$a = control-center-close ]; then a=hide; fi
      if [ $p-$a = dash-open ]; then x=overview; else x=; fi
      if out=$(dms ipc call $p $a $x 2>&1); then n=$((n + 1)); else bad=$((bad + 1)); echo "ipc $p $a: $out"; fi
      sleep 0.6
    done
  done
done; echo "panels: $n calls, $bad failed"'
$gssh 'cat > /tmp/wlsync && chmod +x /tmp/wlsync' < "$root/build/${DESKLAB_BUILD_TAG:+$DESKLAB_BUILD_TAG/}exp4/wlsync"
[ "$phases" = idle ] || $gssh 'pgrep -x "dms|[.]dms-wrapped" >/dev/null' || { echo "dms is not running" >&2; exit 1; }
$gssh "$env hyprctl dispatch 'hl.dsp.focus({ workspace = 9 })'" >/dev/null
trap '"$root/desklab" view "$vm" >/dev/null; $gssh "$env hyprctl dispatch '\''hl.dsp.focus({ workspace = 1 })'\''" >/dev/null 2>&1 || true' EXIT
csv=$("$root/desklab" view "$vm" --frame-log "shell-$(date +%H%M%S)"); sleep 1
marks=()
phase() { # name, guest command
  local t0; t0=$(now)
  (sleep $((secs / 2)); echo "$1 gpu: $(nvidia-smi --query-gpu=pstate,clocks.gr,utilization.gpu --format=csv,noheader)") &
  $gssh "$env $2" 2>&1 | sed "s/^/$1 guest: /"
  marks+=("$1:$t0:$(now)")
}
draw="${DRAW_ENV:-} ITER=$iter SECS=$secs timeout $((secs + 10)) /tmp/wlsync 2>&1 | tail -2"
for p in $phases; do
  case $p in
    idle) phase idle "$draw" ;;
    busy) phase busy "($panels) & $draw; wait" ;;
    panels) phase panels "$panels" ;;
    *) echo "unknown phase $p" >&2; exit 1 ;;
  esac
done
wait
"$root/desklab" view "$vm" --close
python3 -I - "$csv" "${marks[@]}" <<'E'
import csv, sys
rows = [(int(r["t_presented"]), int(r["refresh_ns"]), int(r["t_recv"])) for r in csv.DictReader(open(sys.argv[1]))
        if r["t_presented"].isdigit() and int(r["t_presented"])]
q = lambda v, p: sorted(v)[min(len(v) - 1, int(len(v) * p))]
for m in sys.argv[2:]:
    name, a, b = m.split(":")
    # skip 1 s at the start (window opening) and 0.5 s at the end
    v = [r for r in rows if int(a) + 1e9 < r[0] < int(b) - 5e8]
    if len(v) < 20:
        print(f"{name} host: only {len(v)} presented frames (viewer hidden?)"); continue
    ref = q([r[1] for r in v], .5) / 1e6
    gap = [(y[0] - x[0]) / 1e6 for x, y in zip(v, v[1:])]
    # Nothing to draw for over 100 ms is idle time, not a slow frame.
    act = [g for g in gap if g < 100]
    late = [g for g in act if g > 1.5 * ref]
    print(f"{name} host: {len(v)} frames, {1e3 * len(act) / sum(act):.1f} fps while active on a {1e3 / ref:.0f} Hz panel; "
          f"interval p50 {q(act, .5):.2f} p95 {q(act, .95):.2f} p99 {q(act, .99):.2f} max {max(act):.1f} ms; "
          f"late {len(late)} ({1e3 * len(late) / len(act):.0f} per 1000); idle gaps {len(gap) - len(act)}; "
          f"recv->presented p50 {q([(r[0] - r[2]) / 1e6 for r in v], .5):.1f} ms")
E
echo "log: $csv"
