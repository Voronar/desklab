# What every desktop configuration shares: autologin on tty1 into `desklab.session`,
# and the apps and tools the tests use.
{ config, lib, pkgs, ... }:
{
  options.desklab.session = lib.mkOption {
    type = lib.types.str;
    description = "Command that runs the desktop session, as the user on tty1.";
  };

  config = {
    services.getty.autologinUser = "user";
    # Not exec'd: a crash leaves a shell instead of a login loop.
    # `touch ~/.no-session` stops the session from starting.
    environment.loginShellInit = ''
      if [ "$(tty)" = /dev/tty1 ] && [ ! -e ~/.no-session ]; then
        ${config.desklab.session} > ~/session.log 2>&1
      fi
    '';
    fonts.packages = with pkgs; [ dejavu_fonts font-awesome ];
    # python3 and curl: the tab-switch check (cli/checks.py).
    environment.systemPackages = with pkgs; [ kitty wofi grim chromium curl python3 ];
  };
}
