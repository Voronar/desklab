#!/usr/bin/env bash
# Copy nix/ (with the SSH key and driver source) to the NixOS guest and rebuild it there.
#   scripts/nixos-deploy.sh <configuration> [nixos-rebuild action]   (default switch)
# Prints the system path before and after; the same path means nothing changed.
# After a `switch` that changed something, the desktop session on tty1 is restarted
# (its open apps are closed); KEEP_SESSION=1 leaves it running.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
conf=${1:?configuration name (see nix/flake.nix)} action=${2:-switch}
export KNOWN=${KNOWN:-$root/build/run/nixos/known_hosts}
gssh=$root/scripts/gssh
before=$($gssh 'readlink -f /run/current-system')
"$root/scripts/nixos-stage.sh" | $gssh 'sudo rm -rf /etc/nixos.new && sudo mkdir /etc/nixos.new &&
  sudo tar -C /etc/nixos.new -xf - && sudo rm -rf /etc/nixos && sudo mv /etc/nixos.new /etc/nixos'
$gssh "sudo nixos-rebuild $action --flake 'path:/etc/nixos#$conf'"
after=$($gssh 'readlink -f /run/current-system')
echo "before: $before"
echo "after:  $after"
if [ "$action" = switch ] && [ "$before" != "$after" ] && [ "${KEEP_SESSION:-0}" != 1 ]; then
  # Stop getty first: it would log in again as soon as the session ends, before the
  # cleanup. The portals and Hyprland's instance directories outlive the session and
  # would point at the old compositor.
  $gssh 'bash -s' <<'G'
s=$(loginctl show-seat seat0 -p ActiveSession --value)
sudo systemctl stop getty@tty1
[ -z "$s" ] || sudo loginctl terminate-session "$s"
for _ in $(seq 50); do [ -z "$s" ] || ! loginctl show-session "$s" >/dev/null 2>&1 && break; sleep 0.1; done
export XDG_RUNTIME_DIR=/run/user/$(id -u)
systemctl --user stop graphical-session.target 'xdg-desktop-portal*' 2>/dev/null
systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP HYPRLAND_INSTANCE_SIGNATURE NIRI_SOCKET
rm -rf "$XDG_RUNTIME_DIR/hypr"
sudo systemctl start getty@tty1
G
  echo "session restarted"
fi
