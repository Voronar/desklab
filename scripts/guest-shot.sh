#!/usr/bin/env bash
# Take a screenshot of the guest COSMIC session over SSH and copy it to build/shots/<name>.png
# Usage: scripts/guest-shot.sh <name> [command-to-run-in-session-first] [delay-seconds]
set -euo pipefail
name=${1:?name}; cmd=${2:-}; delay=${3:-4}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$root/build/shots"
env='export XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus;'
"$root/scripts/gssh" "$env rm -rf /tmp/shot && mkdir -p /tmp/shot; ${cmd:+( $cmd ) >/tmp/shot/cmd.log 2>&1 & sleep $delay;} cosmic-screenshot --interactive=false --modal=false --notify=false -s /tmp/shot >/dev/null 2>&1; pkill -x vkcube || true; ls /tmp/shot/*.png | head -1"
"$root/scripts/gssh" 'cat "$(ls /tmp/shot/*.png | head -1)"' > "$root/build/shots/$name.png"
echo "$root/build/shots/$name.png"
