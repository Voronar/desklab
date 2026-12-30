#!/usr/bin/env bash
# Tar of the guest's /etc/nixos on stdout: nix/, our SSH key and the patched driver.
# Used by nixos-install.sh and nixos-deploy.sh.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
st=$(mktemp -d); trap 'rm -rf "$st"' EXIT
cp -r "$root/nix/." "$st/"
cp "$root/build/ssh/desklab_ed25519.pub" "$st/authorized_keys"
mkdir "$st/driver"
tar -C "$root/upstream/virtio-nvgpu/driver" --exclude='*.o' --exclude='*.ko' --exclude='*.mod*' \
  --exclude='.*.cmd' --exclude='Module.symvers' --exclude='modules.order' -cf - . | tar -C "$st/driver" -xf -
# So that `desklab test` can tell which source the guest's module is from.
"$root/build/${DESKLAB_BUILD_TAG:+$DESKLAB_BUILD_TAG/}target-service/release/desklab-service" tools module > "$st/driver/DESKLAB_ID"
tar -C "$st" --owner=0 --group=0 --sort=name -cf - .
