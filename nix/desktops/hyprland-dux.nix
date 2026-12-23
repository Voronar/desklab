# Dux Modular Shell (DMS) on Hyprland: bar, launcher, notifications, control centre and lock
# screen from one shell. On top of Hyprland's keybinds: Super+R or Super+Space launcher,
# Super+A control centre, Super+N notifications, Super+L lock (the password is "user").
{ pkgs, ... }:
{
  imports = [ ../hyprland.nix ];

  programs.dux-shell = {
    enable = true;
    # Started by the compositor, like the other shells here: our sessions are plain tty logins.
    systemd.enable = false;
  };
  environment.systemPackages = [ pkgs.libnotify ];

  desklab.hyprland = {
    menu = "dms ipc call launcher toggle";
    extraConfig = ''

      hl.on("hyprland.start", function ()
        hl.exec_cmd("dms run")
        hl.exec_cmd(terminal)
      end)

      local ipc = "dms ipc call "
      hl.bind(mainMod .. " + Space", hl.dsp.exec_cmd(menu))
      hl.bind(mainMod .. " + A",     hl.dsp.exec_cmd(ipc .. "control-center toggle"))
      hl.bind(mainMod .. " + N",     hl.dsp.exec_cmd(ipc .. "notifications toggle"))
      hl.bind(mainMod .. " + L",     hl.dsp.exec_cmd(ipc .. "lock lock"))
    '';
  };
}
