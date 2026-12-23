# The Noctalia shell, for the desktop configurations that use it. The compositor starts it.
{ pkgs, ... }:
{
  # Not recommendedServices: NetworkManager would compete with networkd for the NIC SSH uses.
  programs.noctalia.enable = true;
  environment.systemPackages = [ pkgs.libnotify ];
  # niri's module turns it on. With autologin nothing unlocks it, so Noctalia's request for a
  # storage key would open a "choose password for new keyring" dialog.
  services.gnome.gnome-keyring.enable = false;
  # System defaults; ~/.config/noctalia and changes made in its settings window win.
  environment.etc."xdg/noctalia/config.toml".source =
    (pkgs.formats.toml { }).generate "noctalia.toml" {
      shell.setup_wizard_enabled = false;
    };
}
