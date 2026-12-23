# Minimal Hyprland, as in the Arch guest (scripts/arch-hypr-config.sh): Hyprland's own
# example config and keybinds (Super+Q terminal, Super+R launcher, Super+C close,
# Super+M exit), with wofi as the launcher, Waybar and kitty started.
{ config, pkgs, ... }:
let
  hyprland = config.programs.hyprland.package;
  hyprConfig = pkgs.runCommand "hyprland.lua" { } ''
    # The virtual output has no physical size, so "auto" would pick scale 2.
    sed -e 's|^local menu .*|local menu        = "wofi --show drun"|' \
      -e 's|^\( *scale *= \)"auto",|\11,|' ${hyprland}/share/hypr/hyprland.lua > $out
    grep -q '^local menu .*wofi' $out && grep -q '^ *scale *= 1,' $out ||
      { echo "Hyprland's example config changed" >&2; exit 1; }
    cat >> $out <<'E2'

    hl.on("hyprland.start", function ()
      hl.exec_cmd("waybar -c /etc/xdg/waybar/config.jsonc")
      hl.exec_cmd(terminal)
    end)
    E2
  '';
in
{
  programs.hyprland.enable = true;
  desklab.session = "start-hyprland -- --config /etc/xdg/hypr/hyprland.lua";
  environment.systemPackages = [ pkgs.waybar ];
  environment.etc."xdg/hypr/hyprland.lua".source = hyprConfig;
  environment.etc."xdg/waybar/config.jsonc".text = builtins.toJSON {
    layer = "top";
    modules-left = [ "hyprland/workspaces" ];
    modules-center = [ "hyprland/window" ];
    modules-right = [ "cpu" "memory" "clock" ];
    cpu.format = "CPU {usage}%";
    memory.format = "RAM {percentage}%";
    clock = { format = "{:%H:%M:%S}"; interval = 1; };
  };
}
