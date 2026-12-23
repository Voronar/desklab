#!/usr/bin/env bash
# Unattended minimal Arch Linux install with Hyprland, over SSH into the live ISO.
#   1. cloud-init seed with our SSH key:  scripts/arch-install.sh seed
#   2. boot the ISO:  SEED=build/run/arch/seed.iso scripts/run-control-vm.sh safe \
#                       build/disks/arch.qcow2 bin/archlinux-*.iso
#   3. install:       scripts/arch-install.sh install     (erases the guest's /dev/vda;
#                     refuses a disk that already has partitions)
# Then power off, boot the disk in `safe` mode and run scripts/guest-tools-install.sh.
# The guest: systemd-boot, networkd, sshd (key only), user "user" (password "user",
# passwordless sudo), autologin on tty1 into Hyprland (touch ~/.no-hyprland to stop that).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
run=$root/build/run/arch
pub=$(cat "$root/build/ssh/desklab_ed25519.pub")
case "${1:-}" in
seed)
  mkdir -p "$run/seed"
  cat > "$run/seed/user-data" <<E
#cloud-config
disable_root: false
runcmd:
  - mkdir -p -m 700 /root/.ssh
  - echo '$pub' > /root/.ssh/authorized_keys
  - chmod 600 /root/.ssh/authorized_keys
E
  echo 'instance-id: desklab-arch-install' > "$run/seed/meta-data"
  xorriso -as mkisofs -quiet -V cidata -J -r -o "$run/seed.iso" "$run/seed"
  ;;
install)
  live() { KNOWN=/dev/null GUSER=root "$root/scripts/gssh" "$@"; }
  # The driver source goes along, to check early that it builds for Arch's kernel.
  tar -C "$root/upstream/virtio-nvgpu/driver" --exclude='*.o' --exclude='*.ko' --exclude='*.mod*' \
    --exclude='.*.cmd' --exclude='Module.symvers' --exclude='modules.order' -cf - . |
    live 'rm -rf /root/nvsrc; mkdir -p /root/nvsrc; tar -C /root/nvsrc -xf -'
  live 'cat > /root/install.sh' < "$root/scripts/arch-install-guest.sh"
  live "PUBKEY='$pub' bash /root/install.sh"
  ;;
*) sed -n '2,12p' "$0"; exit 2 ;;
esac
