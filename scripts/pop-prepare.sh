#!/usr/bin/env bash
# Settings of the Pop!_OS guest that aren't Pop's defaults: automatic login, no idle blanking
# or suspend. Safe to run again. Used while preparing the base disk: docs/setup.md.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
"$root/scripts/gssh" 'bash -s' <<'G'
set -euo pipefail
f=/etc/greetd/cosmic-greeter.toml
if ! grep -q '^\[initial_session\]' $f; then
  sudo cp -n $f $f.before-autologin
  printf '\n# desklab: log in without a password at boot; logging out still shows the login screen.\n[initial_session]\ncommand = "start-cosmic"\nuser = "%s"\n' "$USER" |
    sudo tee -a $f >/dev/null
fi
d=~/.config/cosmic/com.system76.CosmicIdle/v1
mkdir -p $d
for k in screen_off_time suspend_on_ac_time suspend_on_battery_time; do printf None > $d/$k; done
G
echo "pop-prepare: done; restart the guest" >&2
