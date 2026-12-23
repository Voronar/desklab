# Minimal Hyprland, with wofi as the
# launcher, Waybar and kitty started.
{ pkgs, ... }:
{
  imports = [ ../hyprland.nix ];
  desklab.hyprland = {
    menu = "wofi --show drun";
    extraConfig = ''

      hl.on("hyprland.start", function ()
        hl.exec_cmd("waybar -c /etc/xdg/waybar/config.jsonc")
        hl.exec_cmd(terminal)
      end)
    '';
  };
  environment.systemPackages = [ pkgs.waybar ];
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
