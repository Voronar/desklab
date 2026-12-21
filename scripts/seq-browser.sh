#!/usr/bin/env bash
# Exp 4: does a browser in the COSMIC guest ever get a frame shown before its
# GPU work finished? Runs tools/seqpage/seq.html fullscreen (kiosk) in the
# guest session and reads every scanned-out frame back with dlp-check SEQ=1.
# The VM must be running (scripts/cosmic-nvgpu-run.sh); the viewer is stopped
# for the run and restarted afterwards.
#   scripts/seq-browser.sh chrome|firefox [ITER] [FRAMES] [extra browser args...]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
browser=${1:?chrome|firefox}; iter=${2:-2000}; frames=${3:-600}; shift $(( $# < 3 ? $# : 3 ))
run=$root/build/run/cosmic-nvgpu
tag=seq-$browser-$(date +%H%M%S)
dump=$root/build/exp4/shots/$tag; mkdir -p "$dump"
gssh=$root/scripts/gssh
viewer=$root/build/target-viewer/release/desklab-viewer

pkill -INT -f "desklab-viewer .*cosmic-nvgpu/present.sock" || true
sleep 1
pgrep -f "desklab-viewer .*cosmic-nvgpu/present.sock" >/dev/null && { echo "viewer still running" >&2; exit 1; }
SEQ=1 DUMP=$dump DUMP_EVERY=0 timeout $((frames / 20 + 60)) "$root/build/exp2/dlp-check" "$run/present.sock" "$frames" \
  > "$run/logs/$tag.check.txt" 2>&1 &
cpid=$!
sleep 1
$gssh 'cat > /tmp/seq.html' < "$root/tools/seqpage/seq.html"
case $browser in
  # The command lines carry "seqprof"; pkill matches "[s]eqprof" so it never hits its own shell.
  chrome) cmd="google-chrome --user-data-dir=/tmp/seqprof-c --no-first-run --kiosk $* file:///tmp/seq.html#$iter" ;;
  firefox) cmd="firefox --kiosk --no-remote --profile /tmp/seqprof-f $* file:///tmp/seq.html#$iter" ;;
esac
$gssh "export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
  rm -rf /tmp/seqprof-c; mkdir -p /tmp/seqprof-f
  setsid $cmd > /tmp/$tag.log 2>&1 < /dev/null &
  echo started"
wait $cpid || true
$gssh 'pkill -f "[s]eqprof" || true'
grep -E "SEQ|frames" "$run/logs/$tag.check.txt" | tail -8 || echo "dlp-check printed no SEQ result:"; tail -3 "$run/logs/$tag.check.txt"
nohup "$viewer" "$run/present.sock" --qmp "$run/qmp.sock" --log "$run/logs/$tag.viewer.csv" > "$run/logs/$tag.viewer.txt" 2>&1 &
echo "viewer restarted; dumps of bad frames: $dump"
