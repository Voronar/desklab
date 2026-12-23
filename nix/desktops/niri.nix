# Bare niri (Exp 7, N6), with Waybar as its default config has it.
{ pkgs, ... }:
{
  imports = [ ../niri.nix ];
  desklab.niri.startup = "waybar";
  environment.systemPackages = [ pkgs.waybar ];
}
