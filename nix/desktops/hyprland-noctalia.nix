# Noctalia 5 on Hyprland (Exp 7, N6): bar, launcher, notifications, control centre and
# lock screen from one shell, in place of Waybar and wofi. On top of Hyprland's keybinds:
# Super+R or Super+Space launcher, Super+A control centre, Super+, settings, Super+L lock
# (the password is "user"), Alt+Tab window switcher.
{
  imports = [ ../hyprland.nix ../noctalia.nix ];

  # From docs/user/compositor-settings/hyprland.mdx in Noctalia's source.
  desklab.hyprland = {
    menu = "noctalia msg panel-toggle launcher";
    extraConfig = ''

      hl.on("hyprland.start", function ()
        hl.exec_cmd("noctalia")
        hl.exec_cmd(terminal)
      end)

      local ipc = "noctalia msg "
      hl.bind(mainMod .. " + Space", hl.dsp.exec_cmd(menu))
      hl.bind(mainMod .. " + A",     hl.dsp.exec_cmd(ipc .. "panel-toggle control-center"))
      hl.bind(mainMod .. " + comma", hl.dsp.exec_cmd(ipc .. "settings-toggle"))
      hl.bind(mainMod .. " + L",     hl.dsp.exec_cmd(ipc .. "session lock"))
      hl.bind("ALT + Tab",           hl.dsp.exec_cmd(ipc .. "window-switcher hold"))
      hl.bind("ALT + SHIFT + Tab",   hl.dsp.exec_cmd(ipc .. "window-switcher hold reverse"))

      hl.window_rule({
          name  = "noctalia-settings",
          match = { class = "dev.noctalia.Noctalia" },
          float = true,
          size  = "monitor_w*0.5625 monitor_h*0.85",
      })

      -- Noctalia animates its own surfaces; its blur comes from the compositor.
      hl.layer_rule({
          name  = "noctalia",
          match = {
              namespace = "^noctalia-(bar-.+|notification|dock|panel|attached-panel|osd|window-switcher)$",
          },
          no_anim      = true,
          ignore_alpha = 0.5,
          blur         = true,
          blur_popups  = true,
      })
    '';
  };
}
