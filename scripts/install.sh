#!/usr/bin/env bash
# Copies what scripts/build.sh made into an installed layout. Packages are made with it.
#   scripts/install.sh <folder> [gpu|app]   e.g. pkg/usr or ~/.local; the folder can be moved later
#     gpu   the GPU part, which other VM managers can use without the rest: programs in
#           lib/desklab-gpu, data in share/desklab-gpu (read by gpu/src/files.rs)
#     app   desklab itself, which needs it: lib/desklab, share/desklab (service/api/src/paths.rs)
#   Without the second word, both.
# Env: DESKLAB_BUILD_TAG  as in scripts/build.sh
#      DESKLAB_OVMF       the folder with OVMF_CODE_4M.fd and OVMF_VARS_4M.fd (default: Ubuntu's)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
to=${1:?folder}
b=$root/build${DESKLAB_BUILD_TAG:+/$DESKLAB_BUILD_TAG}
p=$root/packaging
put() { install -Dm"$1" "$2" "$3"; } # <mode> <from> <to>

programs() { # <folder in lib> <built file>...
  local d=$to/lib/$1 f; shift
  for f; do install -Dsm755 "$b/$f" "$d/${f##*/}"; done
}
link() { mkdir -p "$to/bin"; ln -sfn "../lib/$1/$2" "$to/bin/$2"; }

gpu() {
  local share=$to/share/desklab-gpu f
  programs desklab-gpu qemu/qemu-system-x86_64 qemu/qemu-img target/release/vhost-user-nvgpu \
    target-viewer/release/desklab-viewer target-gpu/release/desklab-gpu exp2/dlp-check
  link desklab-gpu desklab-gpu
  # What a QEMU command line for a PC with common devices and VNC loads; no other machines' firmware.
  for f in bios-256k.bin kvmvapic.bin linuxboot_dma.bin vgabios-virtio.bin vgabios-stdvga.bin efi-{virtio,e1000,e1000e}.rom \
    $(cd "$root/upstream/qemu/pc-bios" && ls -d keymaps/* | grep -v meson); do
    put 644 "$root/upstream/qemu/pc-bios/$f" "$share/qemu/$f"
  done
  # The guest tools. NVIDIA's libraries aren't here: they are fetched for the user's own driver.
  rm -rf "$share/module" "$share/guest-tools"
  mkdir -p "$share/module" "$share/guest-tools"
  tar -C "$root/upstream/virtio-nvgpu/driver" --exclude='*.o' --exclude='*.ko' --exclude='*.mod*' --exclude='.*' \
    --exclude='Module.symvers' --exclude='modules.order' -cf - $(cd "$root/upstream/virtio-nvgpu/driver" && ls) | tar -C "$share/module" -xf -
  cp -r "$root/guest-tools/." "$share/guest-tools/"
  put 644 "$root/nix/guest-tools.nix" "$share/guest-tools.nix"
  put 755 "$root/scripts/nvidia-userspace.py" "$share/nvidia-userspace.py"
  for f in gpu frame-protocol; do put 644 "$root/docs/$f.md" "$to/share/doc/desklab-gpu/$f.md"; done
  put 755 "$root/examples/gpu-vm.py" "$to/share/doc/desklab-gpu/gpu-vm.py"
}

app() {
  local f
  programs desklab target-service/release/desklab-service target-service/release/desklab target-manager/release/desklab-manager
  for f in desklab desklab-manager; do link desklab $f; done
  for f in OVMF_CODE_4M.fd OVMF_VARS_4M.fd; do put 644 "${DESKLAB_OVMF:-/usr/share/OVMF}/$f" "$to/share/desklab/ovmf/$f"; done
  for f in desklab-manager desklab-viewer; do put 644 "$p/$f.desktop" "$to/share/applications/$f.desktop"; done
  put 644 "$p/desklab.svg" "$to/share/icons/hicolor/scalable/apps/desklab.svg"
  # %h and %t are systemd's; the program's place is ours.
  for f in desklab.socket desklab.service; do put 644 "$p/$f" "$to/lib/systemd/user/$f"; done
}

case ${2:-both} in both) gpu; app ;; gpu|app) $2 ;; *) echo "unknown part: $2" >&2; exit 2 ;; esac
