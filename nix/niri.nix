# niri for the desktop configurations that build on it: its own default config and
# keybinds (Super+T terminal, Super+D launcher, Super+Q close, Super+Shift+E exit,
# Super+Shift+/ the list of keys), with the bar or shell it starts chosen by the desktop.
{ config, lib, pkgs, ... }:
let
  cfg = config.desklab.niri;
  niri = config.programs.niri.package;
  niriConfig = pkgs.runCommand "niri-config.kdl" { } ''
    # The hotkey panel shown at startup would cover the tests' windows.
    sed -e 's|^\( *\)// skip-at-startup|\1skip-at-startup|' \
      -e 's|^spawn-at-startup "waybar"|spawn-at-startup "${cfg.startup}"|' \
      ${niri.src}/resources/default-config.kdl > $out
    grep -q '^ *skip-at-startup' $out && grep -q '^spawn-at-startup "${cfg.startup}"' $out ||
      { echo "niri's default config changed" >&2; exit 1; }
    ${lib.optionalString (cfg.extraConfig != "") ''
      echo 'include "${pkgs.writeText "niri-extra.kdl" cfg.extraConfig}"' >> $out
    ''}
    ${niri}/bin/niri validate -c $out
  '';
in
{
  options.desklab.niri = {
    startup = lib.mkOption { type = lib.types.str; description = "Bar or shell started with niri."; };
    extraConfig = lib.mkOption {
      type = lib.types.lines;
      default = "";
      description = "KDL included after the default config; it overrides settings and binds there.";
    };
  };

  config = {
    programs.niri.enable = true;
    # Not niri-session: it re-runs the login shell, which would start the session again.
    desklab.session = "niri --session -c /etc/niri/config.kdl";
    environment.etc."niri/config.kdl".source = niriConfig;
    environment.systemPackages = with pkgs; [ alacritty fuzzel xwayland-satellite ];
  };
}
