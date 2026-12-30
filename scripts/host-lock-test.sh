#!/usr/bin/env bash
# Locks YOUR session for a while: does a guest whose window is open survive that, and does its
# picture move again afterwards? You unlock it yourself with your password. The screen may go
# dark meanwhile, which can also put the GPU to sleep (scripts/host-blank-test.sh is about that),
# so save your work first. It refuses to start unless HOST_MAY_CRASH=yes.
#   HOST_MAY_CRASH=yes scripts/host-lock-test.sh <guest> [SECS]     (default 60 locked)
# Start the guest before, with its window: desklab up <guest>. Exit 0: it survived.
set -euo pipefail
[ "${HOST_MAY_CRASH:-}" = yes ] || { echo "refusing: this locks your session (see the start of this script)" >&2; exit 3; }
root=$(cd "$(dirname "$0")/.." && pwd)
vm=${1:?guest name} secs=${2:-60}
session=$(loginctl show-user "$USER" -p Display --value)
locked() { [ "$(loginctl show-session "$session" -p LockedHint --value)" = yes ]; }
"$root/desklab" ssh "$vm" true
# A frame log of its own, and something that moves.
log=$("$root/desklab" view "$vm" --frame-log lock)
rows() { wc -l < "$log"; }
"$root/desklab" ssh "$vm" 'cat > /tmp/wlsync && chmod +x /tmp/wlsync' < "$root/build/${DESKLAB_BUILD_TAG:+$DESKLAB_BUILD_TAG/}exp4/wlsync"
"$root/desklab" ssh "$vm" "export XDG_RUNTIME_DIR=/run/user/\$(id -u); export WAYLAND_DISPLAY=\$(cd \$XDG_RUNTIME_DIR; ls -d wayland-? | head -1)
  SECS=$((secs + 600)) ITER=50 setsid /tmp/wlsync >/dev/null 2>&1 &"
trap '"$root/desklab" ssh "$vm" "pkill -x wlsync; true"; "$root/desklab" view "$vm" --close; "$root/desklab" view "$vm"' EXIT
sleep 3; a=$(rows); sleep 2; b=$(rows)
[ "$b" -gt "$a" ] || { echo "no frames before the lock: is its window covered?" >&2; exit 1; }
echo "$(((b - a) / 2)) fps; locking for $secs s, then unlock it"
loginctl lock-session "$session"; sleep "$secs"
"$root/desklab" ssh "$vm" true && echo "the guest answers while locked"
while locked; do sleep 1; done
sleep 3; a=$(rows); sleep 2; b=$(rows)
echo "$(((b - a) / 2)) fps after the unlock"
[ "$b" -gt "$a" ] || { echo "FAILED: the picture stands still" >&2; exit 1; }
"$root/desklab" ssh "$vm" 'sudo dmesg | grep -iE "nvgpu.*(error|timeout)|Xid" || echo "no errors in its kernel log"'
