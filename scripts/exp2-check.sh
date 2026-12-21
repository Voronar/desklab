#!/usr/bin/env bash
# Exp 2 Step 1 check, host-only form: presenter (CHECK=1) -> dlp-check, and
# compare the CRC-32 each side prints per frame.
#   W=.. H=.. FRAMES=.. scripts/exp2-check.sh TAG
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp2
tag=${1:?tag}
mkdir -p "$x/logs"
sock=$x/check-$tag.sock
CHECK=1 "$x/presenter" "$sock" > "$x/logs/$tag.presenter.txt" 2>&1 & p=$!
for _ in $(seq 100); do [ -S "$sock" ] && break; sleep 0.1; done
sleep 0.3
"$x/dlp-check" "$sock" > "$x/logs/$tag.check.txt" 2>&1 || echo "dlp-check exit $?"
wait $p || echo "presenter exit $?"
exec "$root/scripts/exp2-crc-compare.sh" "$x/logs/$tag.presenter.txt" "$x/logs/$tag.check.txt"
