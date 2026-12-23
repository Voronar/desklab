#!/usr/bin/env bash
# Noctalia's surfaces in the guest, driven by real key presses (about 30 s): launcher
# starts an app, control centre, notification, settings window, lock screen refuses a wrong
# password and takes the right one. Screenshots:
# build/shots/<guest>-<compositor>-noctalia-*.png.
#   scripts/noctalia-check.sh [guest]   (default nixos; keybinds of nix/desktops/*-noctalia.nix)
# The guest must be running (desklab up); hands off its window meanwhile.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
vm=${1:-nixos} run=$root/build/run/${1:-nixos}
export VM=$vm
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus;'
fail=0
g() { timeout 15 "$root/scripts/gssh" "$env $1"; }
key() {
  local k; k=$(printf '{"type":"qcode","data":"%s"},' "$@")
  timeout 5 python3 -I "$root/scripts/qmp.py" "$run/control.sock" send-key "{\"keys\":[${k%,}]}" | grep -q '"return"' ||
    { echo "key $* not sent" >&2; exit 1; }
  sleep 0.15
}
typ() { local i; for ((i = 0; i < ${#1}; i++)); do key "${1:i:1}"; done; }
shot() { g 'grim /tmp/shot.png && cat /tmp/shot.png' > "$root/build/shots/$vm-$comp-noctalia-$1.png"; }
status() { g 'noctalia msg status' | python3 -I -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }
check() { # name, wanted, command...: polls for up to 5 s
  local name=$1 want=$2 got= i; shift 2
  for i in $(seq 10); do got=$("$@" || true); [ "$got" = "$want" ] && { echo "ok    $name"; return; }; sleep 0.4; done
  echo "FAIL  $name: got '$got', wanted '$want'"; fail=1
}
# NixOS wraps kitty, which changes the process name.
kitty='kitty|\.kitty-wrapped'
kitties() { g "pgrep -xc '$kitty' || true"; }

# niri uses Super+, and Super+L itself.
if g 'pgrep -x niri >/dev/null'; then comp=niri settings=(meta_l shift comma) lock=(meta_l alt l)
else comp=hyprland settings=(meta_l comma) lock=(meta_l l); fi
[ "$(status locked)" = False ] || { echo "the session is locked" >&2; exit 1; }

n=$(kitties)
key meta_l spc; check "launcher opens" launcher status activePanelId
typ kitty; sleep 0.5; shot launcher
key ret; check "launcher starts an app" $((n + 1)) kitties
check "launcher closes" False status panelOpen
key meta_l a; check "control centre opens" control-center status activePanelId
sleep 0.6; shot control-center
key esc; check "control centre closes" False status panelOpen
g "notify-send -a desklab 'Test notification' 'Sent by notify-send'"; sleep 0.8; shot notification
key "${settings[@]}"; sleep 1.5; shot settings; key "${settings[@]}"
key "${lock[@]}"; check "lock" True status locked
sleep 2; shot lock || echo "      (no screenshot while locked)"
typ wrong; key ret; sleep 3; check "wrong password stays locked" True status locked
typ user; key ret; check "right password unlocks" False status locked
sleep 2; shot unlocked
[ "$(kitties)" -le "$n" ] || g "pkill -nx '$kitty'"   # the one the launcher started
[ $fail = 0 ] && echo PASS || { echo FAILED; exit 1; }
