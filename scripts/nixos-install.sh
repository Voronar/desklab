#!/usr/bin/env bash
# Unattended install of the NixOS guest into build/disks/nixos.qcow2: boots the live ISO
# without a window, installs one of nix/flake.nix's configurations over SSH, switches off.
#   scripts/nixos-install.sh [configuration]    (default niri-noctalia; a few minutes)
# Refuses an existing disk. Later changes: `desklab switch nixos <configuration>`.
# The guest: systemd-boot, networkd, sshd (key only), user "user" (console password "user",
# passwordless sudo).
# Env: SSH_PORT  port on 127.0.0.1 during the install (default 2222)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
conf=${1:-niri-noctalia}
disk=$root/build/disks/nixos.qcow2 run=$root/build/run/nixos
export KNOWN=/dev/null GUSER=root SSH_PORT=${SSH_PORT:-2222}
pid=
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true' EXIT
live() { "$root/scripts/gssh" -o LogLevel=ERROR "$@"; }

main() {
  [ ! -e "$disk" ] || { echo "$disk exists; move it away to install again" >&2; exit 1; }
  grep -qE "^ *$conf = " "$root/nix/flake.nix" || { echo "no configuration $conf in nix/flake.nix" >&2; exit 1; }
  [ -d "$root/upstream/virtio-nvgpu" ] || { echo "run scripts/build.sh first" >&2; exit 1; }
  "$root/scripts/build.sh" key >/dev/null
  "$root/scripts/images.sh" fetch nixos >&2
  mkdir -p "$root/build/disks" "$run"
  rm -f "$run/OVMF_VARS.fd" "$run/known_hosts"   # of an earlier install
  qemu-img create -q -f qcow2 "$disk" 64G
  # A half-made disk would look like an installed one.
  trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true; rm -f "$disk"' EXIT
  HEADLESS=1 SSHKEY=$root/build/ssh/desklab_ed25519.pub "$root/scripts/run-control-vm.sh" safe "$disk" \
    "$("$root/scripts/images.sh" path nixos)" > "$run/install-qemu.log" 2>&1 & pid=$!
  local i
  for i in $(seq 120); do
    kill -0 "$pid" 2>/dev/null || { cat "$run/install-qemu.log" >&2; exit 1; }
    timeout 5 "$root/scripts/gssh" true 2>/dev/null && break; sleep 1
  done
  [ "$i" -lt 120 ] || { echo "the live ISO does not answer on SSH" >&2; exit 1; }
  "$root/scripts/nixos-stage.sh" | live 'rm -rf /root/nixos; mkdir -p /root/nixos; tar -C /root/nixos -xf -'
  live 'cat > /root/install.sh' < "$root/scripts/nixos-install-guest.sh"
  live "bash /root/install.sh '$conf'"
  live 'systemctl poweroff' || true
  for i in $(seq 90); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
  ! kill -0 "$pid" 2>/dev/null || { echo "the installer does not switch off" >&2; exit 1; }
  pid=; trap - EXIT
  echo "nixos: installed $conf; start it with ./desklab up nixos" >&2
}
main; exit   # on one line: bash reads a script as it goes, so an edit meanwhile can't reach this run
