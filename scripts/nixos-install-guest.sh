#!/usr/bin/env bash
# Live-ISO side of scripts/nixos-install.sh; runs as root. $1 = configuration name,
# /root/nixos = the flake.
set -euo pipefail
conf=${1:?configuration}
disk=/dev/vda
log() { echo "[$(date +%T)] nixos-install: $*"; }
grep -q '^VARIANT_ID=installer' /etc/os-release || { echo "not the NixOS live ISO" >&2; exit 1; }
if [ "$(lsblk -nro NAME $disk | wc -l)" != 1 ]; then echo "$disk has partitions, refusing" >&2; exit 1; fi

sfdisk -q $disk <<P
label: gpt
size=1GiB, type=U
type=L
P
udevadm settle
mkfs.fat -F32 -n ESP ${disk}1 >/dev/null; mkfs.ext4 -q -L nixos ${disk}2
udevadm settle
mount ${disk}2 /mnt; mount -m -o umask=0077 ${disk}1 /mnt/boot
mkdir -p /mnt/etc; cp -r /root/nixos /mnt/etc/nixos

export NIX_CONFIG='experimental-features = nix-command flakes'
[ -f /mnt/etc/nixos/flake.lock ] || nix flake lock path:/mnt/etc/nixos
log "installing configuration $conf"
nixos-install --no-root-password --no-channel-copy --flake "path:/mnt/etc/nixos#$conf" \
  > /root/nixos-install.log 2>&1 < /dev/null || { tail -40 /root/nixos-install.log; exit 1; }
sync
log "done: $(readlink -f /mnt/nix/var/nix/profiles/system)"
