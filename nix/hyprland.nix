# Hyprland for the desktop configurations that build on it: its own example config and
# keybinds (Super+Q terminal, Super+C close, Super+M exit, Super+R launcher), with the
# launcher and anything added at the end chosen by the desktop.
{ config, lib, pkgs, ... }:
let
  cfg = config.desklab.hyprland;
  hyprland = config.programs.hyprland.package;
  hyprConfig = pkgs.runCommand "hyprland.lua" { } ''
    # The virtual output has no physical size, so "auto" would pick scale 2.
    sed -e 's|^local menu .*|local menu        = "${cfg.menu}"|' \
      -e 's|^\( *scale *= \)"auto",|\11,|' ${hyprland}/share/hypr/hyprland.lua > $out
    grep -qF 'local menu        = "${cfg.menu}"' $out && grep -q '^ *scale *= 1,' $out ||
      { echo "Hyprland's example config changed" >&2; exit 1; }
    cat ${pkgs.writeText "hyprland-extra.lua" cfg.extraConfig} >> $out
  '';
in
{
  options.desklab.hyprland = {
    menu = lib.mkOption { type = lib.types.str; description = "Command run by Super+R."; };
    extraConfig = lib.mkOption {
      type = lib.types.lines;
      description = "Lua added to the example config; its locals (terminal, menu, mainMod) are in scope.";
    };
  };

  config = {
    programs.hyprland.enable = true;
    desklab.session = "start-hyprland -- --config /etc/xdg/hypr/hyprland.lua";
    environment.etc."xdg/hypr/hyprland.lua".source = hyprConfig;
  };
}
