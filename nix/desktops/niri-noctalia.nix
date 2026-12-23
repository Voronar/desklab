# Noctalia 5 on niri (Exp 7, N6), in place of Waybar, fuzzel and swaylock. On top of niri's
# keybinds: Super+D or Super+Space launcher, Super+A control centre, Super+Shift+, settings,
# Super+Alt+L lock (the password is "user"), Alt+Tab window switcher.
{
  imports = [ ../niri.nix ../noctalia.nix ];

  # From docs/user/compositor-settings/niri.mdx in Noctalia's source.
  desklab.niri = {
    startup = "noctalia";
    extraConfig = ''
      binds {
          Mod+D hotkey-overlay-title="Run an Application" { spawn "noctalia" "msg" "panel-toggle" "launcher"; }
          Mod+Space { spawn "noctalia" "msg" "panel-toggle" "launcher"; }
          Mod+A hotkey-overlay-title="Control Centre" { spawn "noctalia" "msg" "panel-toggle" "control-center"; }
          Mod+Shift+Comma { spawn "noctalia" "msg" "settings-toggle"; }
          Super+Alt+L hotkey-overlay-title="Lock the Screen" { spawn "noctalia" "msg" "session" "lock"; }
          Alt+Tab { spawn "noctalia" "msg" "window-switcher" "hold"; }
          Alt+Shift+Tab { spawn "noctalia" "msg" "window-switcher" "hold" "reverse"; }
      }

      window-rule {
          match app-id="dev.noctalia.Noctalia"
          open-floating true
          default-column-width { fixed 1080; }
          default-window-height { fixed 920; }
      }

      // Noctalia asks for blur itself; without xray it shows the windows behind, not the wallpaper.
      layer-rule {
          match namespace="^noctalia-(bar-.+|notification|dock|panel|attached-panel|osd|window-switcher)$"
          background-effect {
              xray false
          }
      }

      debug {
          // Lets notification actions and Noctalia's window list activate windows.
          honor-xdg-activation-with-invalid-serial
      }
    '';
  };
}
