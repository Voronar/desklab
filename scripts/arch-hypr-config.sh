#!/usr/bin/env bash
# Minimal Hyprland setup for the Arch guest, as its user:
#   KNOWN=build/run/arch/known_hosts scripts/gssh bash -s < scripts/arch-hypr-config.sh
# Hyprland's own example config and keybinds (Super+Q terminal, Super+R launcher,
# Super+C close, Super+M exit), with wofi as the launcher, Waybar and kitty started.
# Run it after the guest tools; it also turns on the tty1 autostart.
set -euo pipefail
mkdir -p ~/.config/hypr ~/.config/waybar
sed -e 's|^local menu .*|local menu        = "wofi --show drun"|' \
  -e 's|^\( *scale *= \)"auto",|\11,   -- desklab: the virtual output has no physical size, "auto" picks 2|' \
  /usr/share/hypr/hyprland.lua > ~/.config/hypr/hyprland.lua
cat >> ~/.config/hypr/hyprland.lua <<'E'

-- desklab: autostart
hl.on("hyprland.start", function ()
  hl.exec_cmd("waybar")
  hl.exec_cmd(terminal)
end)
E
cat > ~/.config/waybar/config.jsonc <<'E'
{
  "layer": "top",
  "modules-left": ["hyprland/workspaces"],
  "modules-center": ["hyprland/window"],
  "modules-right": ["cpu", "memory", "clock"],
  "cpu": { "format": "CPU {usage}%" },
  "memory": { "format": "RAM {percentage}%" },
  "clock": { "format": "{:%H:%M:%S}", "interval": 1 }
}
E
rm -f ~/.no-hyprland
