# Bare niri (Exp 7, N6 step 1) with its own default config and keybinds: Super+T
# terminal (alacritty), Super+D launcher (fuzzel), Super+Q close, Super+Shift+E exit,
# Super+Shift+/ the list of keys. The default config starts Waybar.
{ config, pkgs, ... }:
let
  niri = config.programs.niri.package;
  niriConfig = pkgs.runCommand "niri-config.kdl" { } ''
    # The hotkey panel shown at startup would cover the tests' windows.
    sed 's|^\( *\)// skip-at-startup|\1skip-at-startup|' ${niri.src}/resources/default-config.kdl > $out
    grep -q '^ *skip-at-startup' $out || { echo "niri's default config changed" >&2; exit 1; }
    ${niri}/bin/niri validate -c $out
  '';
in
{
  programs.niri.enable = true;
  # Not niri-session: it re-runs the login shell, which would start the session again.
  desklab.session = "niri --session -c /etc/niri/config.kdl";
  environment.etc."niri/config.kdl".source = niriConfig;
  environment.systemPackages = with pkgs; [ alacritty fuzzel waybar xwayland-satellite ];
}
