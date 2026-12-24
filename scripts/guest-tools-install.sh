#!/usr/bin/env bash
# Runs the guest tools' installer from their disk in a running stock guest, over SSH: what a
# user does by hand in the guest, for unattended installs. The guest needs the disk (TOOLS=1
# with scripts/run-control-vm.sh, always with `desklab up`) and passwordless sudo.
# `VM=<name>` for a guest started by `desklab up`, without it the one on port 2222.
set -euo pipefail
"$(dirname "$0")/gssh" 'set -e; m=$(mktemp -d); sudo -n mount -o ro /dev/disk/by-id/ata-QEMU_DVD-ROM_desklab-tools $m
  r=0; sudo -n bash $m/install || r=$?; sudo -n umount $m; rmdir $m; exit $r'
