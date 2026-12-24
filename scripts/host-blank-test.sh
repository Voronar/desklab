#!/usr/bin/env bash
# This turns the host's screens OFF ("no signal") for SECS seconds, and might hang the host:
# the only run (2026-12-23) ended with the user restarting the computer. It refuses to start
# unless HOST_MAY_CRASH=yes; see docs/findings/robustness.md.
#
# Does a running guest survive the host GPU going to sleep (plan task 13)?
# Blanks the host's screens through GNOME (no lock), samples the GPU's runtime power
# state and the VM, and wakes the guest's desktop now and then. The screens come back
# at the end, on Ctrl-C, and by a separate timer if this script dies.
#   scripts/host-blank-test.sh <guest> [SECS]     (default 90)
# Env: POKE=25  seconds between guest pokes (0 = never)
#      POKE_CMD  what a poke runs in the guest (default: a desktop notification)
# Exit 0: the VM ran throughout and the GPU slept at least once. 2: the GPU never slept.
set -uo pipefail
[ "${HOST_MAY_CRASH:-}" = yes ] || { echo "refusing: this turns the host's screens off and might hang the host (docs/findings/robustness.md)" >&2; exit 3; }
root=$(cd "$(dirname "$0")/.." && pwd)
export VM=${1:-}
vm=${1:?guest name} secs=${2:-90}
logs=$root/build/run/$vm/logs
qlog=$(ls -t "$logs"/*.qemu.log | head -1)
gpu=$(dirname "$(grep -l 0x030000 /sys/bus/pci/drivers/nvidia/*/class | head -1)")/power
poke=${POKE:-25}
poke_cmd=${POKE_CMD:-'XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus gdbus call --session -d org.freedesktop.Notifications -o /org/freedesktop/Notifications -m org.freedesktop.Notifications.Notify desklab 0 "" "blank test" "poke" "[]" "{}" 2000 >/dev/null'}
bus=(org.gnome.Mutter.DisplayConfig /org/gnome/Mutter/DisplayConfig org.gnome.Mutter.DisplayConfig PowerSaveMode)
screen() { busctl --user set-property "${bus[@]}" i "$1"; }
mode() { busctl --user get-property "${bus[@]}" | cut -d' ' -f2; }

setsid bash -c "sleep $((secs + 20)); busctl --user set-property ${bus[*]} i 0" >/dev/null 2>&1 &
timer=$!
trap 'screen 0; kill -- -$timer 2>/dev/null' EXIT
trap 'exit 130' INT TERM

s0=$(cat "$gpu/runtime_suspended_time") t0=$SECONDS slept=0 last= rc=0 next=$poke
echo "t=0 blanking; gpu $(cat "$gpu/runtime_status"), log $qlog"
screen 3
while [ $((SECONDS - t0)) -lt "$secs" ]; do
  t=$((SECONDS - t0))
  now="gpu $(cat "$gpu/runtime_status"), screen mode $(mode)"
  [ "$now" = "$last" ] || { echo "t=$t $now"; last=$now; }
  case $now in *suspended*) slept=1 ;; esac
  if grep -q "kvm run failed" "$qlog"; then echo "t=$t VM STOPPED: $(grep -m1 'kvm run failed' "$qlog")"; rc=1; break; fi
  if [ "$poke" -gt 0 ] && [ $t -ge "$next" ]; then
    next=$((t + poke))
    timeout 8 "$root/scripts/gssh" "$poke_cmd" 2>/dev/null && echo "t=$t poke ok" || echo "t=$t poke FAILED"
  fi
  sleep 0.5
done
screen 0; sleep 2
echo "gpu slept $(($(cat "$gpu/runtime_suspended_time") - s0)) ms"
if [ $rc = 0 ] && ! timeout 10 "$root/scripts/gssh" true 2>/dev/null; then echo "guest no longer answers"; rc=1; fi
[ $rc != 0 ] || [ $slept = 1 ] || { echo "the GPU never slept: nothing tested"; rc=2; }
[ $rc != 0 ] || echo PASS
exit $rc
