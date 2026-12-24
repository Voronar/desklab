#!/usr/bin/env bash
# Unattended install of stock Fedora from the unmodified network installer (downloads about
# 2 GB, 10-15 minutes), then the guest tools. No window; nothing to click.
#   scripts/fedora-install.sh gnome|kde            both steps
#   scripts/fedora-install.sh gnome|kde install    only Fedora
#   scripts/fedora-install.sh gnome|kde tools      only the guest tools, on the installed disk
# Makes build/disks/fedora-<desktop>-base.qcow2 and refuses to touch an existing one. Stock means
# the distro's own package set; added are Chromium (for the tests), our SSH key, passwordless sudo, automatic login
# (user "user", password "user") and no idle lock or suspend.
# The answers go on a second disk labelled OEMDRV, where Fedora's installer looks by itself.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
desktop=${1:-} step=${2:-all}
case $desktop in
  gnome) env=workstation-product-environment ;;
  kde) env=kde-desktop-environment ;;
  *) sed -n '2,11p' "$0"; exit 2 ;;
esac
rel=45
iso=$("$root/scripts/images.sh" path fedora)
name=fedora-$desktop-base disk=$root/build/disks/fedora-$desktop-base.qcow2 run=$root/build/run/fedora-$desktop-base
export KNOWN=/dev/null
pid=
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true' EXIT

boot() { # run-control-vm.sh arguments; leaves $pid
  mkdir -p "$run"
  HEADLESS=1 "$root/scripts/run-control-vm.sh" safe "$disk" "$@" > "$run/qemu.log" 2>&1 & pid=$!
}
wait_off() { # seconds
  for _ in $(seq "$1"); do kill -0 "$pid" 2>/dev/null || { wait "$pid" || true; pid=; return 0; }; sleep 1; done
  echo "$name: still running after $1 s" >&2; return 1
}

install() {
  [ ! -e "$disk" ] || { echo "$disk exists; move it away to install again" >&2; exit 1; }
  # An overlay only fits the base disk it was made on.
  [ ! -e "$root/build/disks/fedora-$desktop.qcow2" ] || {
    echo "build/disks/fedora-$desktop.qcow2 belongs to an earlier install; move it away too" >&2; exit 1; }
  [ -e "$root/build/exp4/nvidia-stage/lib" ] || { echo "run scripts/build.sh first" >&2; exit 1; }
  "$root/scripts/build.sh" key >/dev/null
  "$root/scripts/images.sh" fetch fedora >&2
  mkdir -p "$run/seed" "$root/build/disks"
  sed -e "s|@ENV@|$env|; s|@REL@|$rel|g; s|@HOST@|desklab-fedora-$desktop|" \
      -e "s|@KEY@|$(cat "$root/build/ssh/desklab_ed25519.pub")|" "$root/scripts/fedora.ks" > "$run/seed/ks.cfg"
  xorriso -as mkisofs -quiet -V OEMDRV -J -r -o "$run/seed.iso" "$run/seed"
  # What was remembered about an earlier install: its boot entries and SSH host key.
  rm -f "$run/OVMF_VARS.fd" "$root/build/run/fedora-$desktop/"{OVMF_VARS.fd,known_hosts}
  qemu-img create -q -f qcow2 "$disk" 64G
  echo "$name: installing (screen: scripts/qmp.py $run/qmp.sock screendump ...)" >&2
  SEED=$run/seed.iso boot "$iso"
  wait_off 2700
  # The kickstart's last step writes this through the serial port.
  grep -q "desklab: installed" "$run/serial.log" || { echo "$name: the installer stopped early" >&2; exit 1; }
}

tools() {
  TOOLS=1 boot
  for i in $(seq 90); do timeout 5 "$root/scripts/gssh" true 2>/dev/null && break; sleep 1; done
  [ "$i" -lt 90 ] || { echo "$name: no SSH" >&2; exit 1; }
  "$root/scripts/guest-tools-install.sh"
  "$root/scripts/gssh" 'sudo dnf install -y -q chromium'   # for the tab-switch test
  "$root/scripts/gssh" 'sudo systemctl poweroff' || true
  wait_off 60
}

main() {
  case $step in
    all) install; tools ;;
    install|tools) $step ;;
    *) echo "unknown step $step" >&2; exit 2 ;;
  esac
  echo "$name: done" >&2
}
main; exit   # on one line: bash reads a script as it goes, so an edit meanwhile can't reach this run
