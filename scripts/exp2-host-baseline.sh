#!/usr/bin/env bash
# Exp 2 Step 0: one host-only presenter -> viewer run (no VM).
#   W=.. H=.. FRAMES=.. MODIFIER=auto|linear FPS=.. INSTANCES=.. \
#     scripts/exp2-host-baseline.sh TAG [viewer args, e.g. --fullscreen --target-fps 60]
# Logs: build/exp2/logs/TAG.{presenter,viewer}.txt and TAG.csv (per frame).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp2
tag=${1:?tag}; shift
mkdir -p "$x/logs"
sock=$x/present-$tag.sock
"$x/presenter" "$sock" > "$x/logs/$tag.presenter.txt" 2>&1 & p=$!
for _ in $(seq 100); do [ -S "$sock" ] && break; sleep 0.1; done
[ -S "$sock" ] || { cat "$x/logs/$tag.presenter.txt"; exit 1; }
sleep 0.3 # let the presenter reach accept()
"$root/build/target-viewer/release/desklab-viewer" "$sock" --log "$x/logs/$tag.csv" "$@" \
  > "$x/logs/$tag.viewer.txt" 2>&1 || echo "viewer exit $?"
wait $p || echo "presenter exit $?"
echo "== $tag: W=${W:-1920} H=${H:-1080} MODIFIER=${MODIFIER:-auto} FPS=${FPS:-0} INSTANCES=${INSTANCES:-1} $*"
grep -h -v 'device modifier\|waiting for\|import buffer [12]\|buffer [12] ' "$x/logs/$tag.presenter.txt" "$x/logs/$tag.viewer.txt"
