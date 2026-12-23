#!/usr/bin/env bash
# Unattended NixOS install (Exp 7, N1), over SSH into the live ISO.
#   1. qemu-img create -f qcow2 build/disks/nixos.qcow2 64G
#   2. boot the ISO with our SSH key for root:
#        SSHKEY=build/ssh/desklab_ed25519.pub scripts/run-control-vm.sh safe \
#          build/disks/nixos.qcow2 bin/nixos-minimal-*.iso
#   3. scripts/nixos-install.sh [configuration]   (default base; erases the guest's
#      /dev/vda, refuses a disk that already has partitions)
# Then power off, boot the disk without the ISO, and use scripts/nixos-deploy.sh
# for every later change. The guest: systemd-boot, networkd, sshd (key only), user
# "user" (console password "user", passwordless sudo).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
conf=${1:-base}
live() { KNOWN=/dev/null GUSER=root "$root/scripts/gssh" "$@"; }
"$root/scripts/nixos-stage.sh" | live 'rm -rf /root/nixos; mkdir -p /root/nixos; tar -C /root/nixos -xf -'
live 'cat > /root/install.sh' < "$root/scripts/nixos-install-guest.sh"
live "bash /root/install.sh '$conf'"
if [ ! -f "$root/nix/flake.lock" ]; then
  live 'cat /mnt/etc/nixos/flake.lock' > "$root/nix/flake.lock.new"
  mv "$root/nix/flake.lock.new" "$root/nix/flake.lock"
  echo "nixpkgs pinned in nix/flake.lock"
fi
