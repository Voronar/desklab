#!/usr/bin/env bash
# Copies what scripts/build.sh made into an installed layout, which service/api/src/paths.rs
# reads: programs in lib/desklab, data in share/desklab. Packages are made with it.
#   scripts/install.sh <folder>     e.g. pkg/usr or ~/.local; the folder can be moved later
# Env: DESKLAB_BUILD_TAG  as in scripts/build.sh
#      DESKLAB_OVMF       the folder with OVMF_CODE_4M.fd and OVMF_VARS_4M.fd (default: Ubuntu's)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
to=${1:?folder}
b=$root/build${DESKLAB_BUILD_TAG:+/$DESKLAB_BUILD_TAG}
lib=$to/lib/desklab share=$to/share/desklab
put() { install -Dm"$1" "$2" "$3"; } # <mode> <from> <to>

for f in qemu/qemu-system-x86_64 qemu/qemu-img target/release/vhost-user-nvgpu target-viewer/release/desklab-viewer \
  target-service/release/desklab-service target-service/release/desklab target-manager/release/desklab-manager exp2/dlp-check; do
  install -Dsm755 "$b/$f" "$lib/${f##*/}"
done
mkdir -p "$to/bin"
for f in desklab desklab-manager; do ln -sfn "../lib/desklab/$f" "$to/bin/$f"; done

# What our QEMU command line loads (service/src/supervisor.rs); no other machines' firmware.
for f in bios-256k.bin kvmvapic.bin linuxboot_dma.bin vgabios-virtio.bin vgabios-stdvga.bin efi-virtio.rom; do
  put 644 "$root/upstream/qemu/pc-bios/$f" "$share/qemu/$f"
done
for f in OVMF_CODE_4M.fd OVMF_VARS_4M.fd; do put 644 "${DESKLAB_OVMF:-/usr/share/OVMF}/$f" "$share/ovmf/$f"; done

# The guest tools. NVIDIA's libraries aren't here: they are fetched for the user's own driver.
rm -rf "$share/module" "$share/guest-tools"
mkdir -p "$share/module" "$share/guest-tools"
tar -C "$root/upstream/virtio-nvgpu/driver" --exclude='*.o' --exclude='*.ko' --exclude='*.mod*' --exclude='.*' \
  --exclude='Module.symvers' --exclude='modules.order' -cf - $(cd "$root/upstream/virtio-nvgpu/driver" && ls) | tar -C "$share/module" -xf -
cp -r "$root/guest-tools/." "$share/guest-tools/"
put 644 "$root/nix/guest-tools.nix" "$share/guest-tools.nix"
put 755 "$root/scripts/nvidia-userspace.py" "$share/nvidia-userspace.py"

p=$root/packaging
for a in desklab-manager desklab-viewer; do put 644 "$p/$a.desktop" "$to/share/applications/$a.desktop"; done
put 644 "$p/desklab.svg" "$to/share/icons/hicolor/scalable/apps/desklab.svg"
# %h and %t are systemd's; the program's place is ours.
for u in desklab.socket desklab.service; do put 644 "$p/$u" "$to/lib/systemd/user/$u"; done
