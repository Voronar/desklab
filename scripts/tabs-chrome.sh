#!/usr/bin/env bash
# Exp 4 fence forwarding: after a tab switch, does Chrome/Chromium in the guest
# ever show the old tab again (a buffer handed over before its GPU work was
# done)? Two tabs, solid red and solid blue, switched every SWITCH_MS through
# Chrome's DevTools HTTP endpoint (/json/activate); dlp-check reads back every
# scanned-out frame and prints its centre colour and time (CENTRE=1). A colour
# that gives way to the other and is back within SWITCH_MS/2 is a
# back-and-forth (frames only come when something changes, so it is timed, not
# counted in frames).
# The VM must be running (scripts/cosmic-nvgpu-run.sh) with the user logged in;
# the viewer is stopped for the run and restarted afterwards.
#   scripts/tabs-chrome.sh [tag] [extra chrome args...]
# Env: VM (cosmic-nvgpu; or arch, nixos), GUEST_BROWSER (google-chrome on cosmic-nvgpu, else chromium),
#   FRAMES (600), SWITCH_MS (400), CHROME_ENV (e.g. LD_PRELOAD=/tmp/nofence.so:
#   Chrome without native fences, the control; tools/nofence)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tag=tabs-${1:-$(date +%H%M%S)}; shift $(( $# > 0 ? 1 : 0 ))
frames=${FRAMES:-600} switch_ms=${SWITCH_MS:-400}
vm=${VM:-cosmic-nvgpu}
[ "$vm" = cosmic-nvgpu ] && browser=${GUEST_BROWSER:-google-chrome} || browser=${GUEST_BROWSER:-chromium}
run=$root/build/run/$vm
[ -f "$run/known_hosts" ] && export KNOWN=$run/known_hosts
gssh=$root/scripts/gssh
viewer=$root/build/target-viewer/release/desklab-viewer
out=$run/logs/$tag.check.txt
# Hyprland: use an empty workspace, so the user's windows keep their layout.
hypr='export XDG_RUNTIME_DIR=/run/user/1000 HYPRLAND_INSTANCE_SIGNATURE=$(ls /run/user/1000/hypr 2>/dev/null | head -1); [ -z "$HYPRLAND_INSTANCE_SIGNATURE" ] || hyprctl dispatch'
cleanup() {
  $gssh 'pkill -f "[t]abprof"' || true
  $gssh "$hypr 'hl.dsp.focus({ workspace = 1 })'" >/dev/null || true
  pgrep -f "desklab-viewer .*/$vm/present.sock" >/dev/null && return
  nohup "$viewer" "$run/present.sock" --qmp "$run/qmp.sock" --log "$run/logs/$tag.viewer.csv" > "$run/logs/$tag.viewer.txt" 2>&1 &
}
trap cleanup EXIT

$gssh 'pkill -f "[t]abprof" || true'
$gssh "$hypr 'hl.dsp.focus({ workspace = 9 })'"
$gssh "export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
  rm -rf /tmp/tabprof; mkdir -p /tmp/tabprof
  setsid ${CHROME_ENV:+env $CHROME_ENV} $browser --user-data-dir=/tmp/tabprof --password-store=basic --no-first-run --no-default-browser-check --start-maximized \
    --remote-debugging-port=9222 $* 'data:text/html,<body style=\"background:red\">' > /tmp/$tag.chrome.log 2>&1 < /dev/null &
  for i in \$(seq 50); do curl -s http://127.0.0.1:9222/json/version >/dev/null && break; sleep 0.2; done
  curl -s -X PUT 'http://127.0.0.1:9222/json/new?data:text/html,<body%20style=%22background:blue%22>' >/dev/null
  curl -s http://127.0.0.1:9222/json/version >/dev/null || { echo browser did not start >&2; tail -5 /tmp/$tag.chrome.log >&2; exit 1; }
  sleep 3; echo chrome up"

pkill -INT -f "desklab-viewer .*/$vm/present.sock" || true
sleep 1
CENTRE=1 timeout $((frames / 20 + 60)) "$root/build/exp2/dlp-check" "$run/present.sock" "$frames" > "$out" 2>&1 &
cpid=$!
sleep 1
# Switch tabs until dlp-check has its frames.
$gssh "ids=\$(curl -s http://127.0.0.1:9222/json/list | python3 -c 'import json,sys; print(\" \".join(t[\"id\"] for t in json.load(sys.stdin) if t[\"type\"]==\"page\"))')
  set -- \$ids; [ \$# -ge 2 ] || { echo 'fewer than 2 tabs' >&2; exit 1; }
  n=0; end=\$((\$(date +%s) + $frames / 30 + 5))
  while [ \$(date +%s) -lt \$end ]; do
    curl -s http://127.0.0.1:9222/json/activate/\$1 >/dev/null; sleep $(awk "BEGIN{print $switch_ms/1000}")
    curl -s http://127.0.0.1:9222/json/activate/\$2 >/dev/null; sleep $(awk "BEGIN{print $switch_ms/1000}")
    n=\$((n + 2))
  done; echo \"switches sent: \$n\"" &
spid=$!
# Done when dlp-check has its frames or all switches are sent, whichever is first.
wait -n $cpid $spid || true
sleep 1
kill $spid $cpid 2>/dev/null || true
wait $cpid 2>/dev/null || true

python3 -I - "$out" "$switch_ms" <<'EOF'
import re, sys
path, switch_ms = sys.argv[1], float(sys.argv[2])
def label(rgb):
    r, g, b = (int(rgb[i:i + 2], 16) for i in (0, 2, 4))
    if r > 200 and g < 60 and b < 60: return 'R'
    if b > 200 and r < 60 and g < 60: return 'B'
    return '?'
fr = [(label(m.group(1)), float(m.group(2)))
      for m in re.finditer(r'centre seq \d+ rgb ([0-9a-f]{6}) t ([0-9.]+)', open(path).read())]
seq = [c for c, _ in fr]
runs = []  # [colour, frames, start ms]
for c, t in fr:
    if runs and runs[-1][0] == c: runs[-1][1] += 1
    else: runs.append([c, 1, t])
# A run that the previous colour replaces within half a switch interval.
back = [i for i in range(1, len(runs) - 1)
        if runs[i - 1][0] == runs[i + 1][0] != runs[i][0] and runs[i + 1][2] - runs[i][2] < switch_ms / 2]
print(f"frames {len(seq)}: red {seq.count('R')}, blue {seq.count('B')}, other {seq.count('?')}; "
      f"colour changes {len(runs) - 1}, back-and-forths {len(back)}")
print("runs (colour frames @ms):", " ".join(f"{c}{n}@{t - fr[0][1]:.0f}" for c, n, t in runs[:60]))
EOF
echo "log: $out"
