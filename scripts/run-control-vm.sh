#!/usr/bin/env bash
# Exp 0 control VM: stock QEMU + virtio-gpu (Venus or VirGL) on a qcow2 disk.
# Usage: scripts/run-control-vm.sh <venus|virgl|safe> <disk.qcow2> [install.iso]
# safe = no host 3D (plain virtio-vga); use it for installs and recovery.
# SSH into the guest: ssh -p 2222 -i build/ssh/desklab_ed25519 <user>@127.0.0.1
# Env: QEMU_BIN=<qemu binary> (default: system qemu), PAT=on|off|auto (needs QEMU >= 11;
#      honor guest PAT, required on Intel hosts for blob/host-visible memory).
#      HEADLESS=1  no window (unattended installs)
#      SSH_PORT=<port>  instead of 2222, here and for scripts/gssh
#      TOOLS=1  attach the guest tools disk, as `desklab up` does
#      SEED=<iso>  attach an installer's answer disk (see scripts/fedora-install.sh).
#      SSHKEY=<.pub>  allow this key for root in a guest whose systemd reads SMBIOS
#             credentials (NixOS live ISO, see scripts/nixos-install.sh).
set -euo pipefail

mode=${1:?venus|virgl|safe}
disk=${2:?disk.qcow2}
iso=${3:-}

root=$(cd "$(dirname "$0")/.." && pwd)
# One run dir (UEFI vars, QMP socket, serial log) per disk, shared by both modes,
# so the installed boot entry is found whichever GPU mode boots it.
run="$root/build/run/$(basename "$disk" .qcow2)"
mkdir -p "$run"

# Writable UEFI vars per VM.
[ -f "$run/OVMF_VARS.fd" ] || cp "${DESKLAB_OVMF:-/usr/share/OVMF}/OVMF_VARS_4M.fd" "$run/OVMF_VARS.fd"

case "$mode" in
  venus) gpu="virtio-vga-gl,hostmem=4G,blob=on,venus=on" ;;
  virgl) gpu="virtio-vga-gl" ;;
  safe)  gpu="virtio-vga" ;;
  *) echo "unknown mode $mode" >&2; exit 2 ;;
esac

export GSETTINGS_BACKEND=memory
# Host has Mesa lavapipe installed too; Venus would expose it as the guest's
# first Vulkan device. Offer only the NVIDIA ICD to virglrenderer.
[ "$mode" = venus ] && export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json

qemu=${QEMU_BIN:-qemu-system-x86_64}
accel=kvm
[ -n "${PAT:-}" ] && accel="kvm,honor-guest-pat=$PAT"

args=(
  -name "desklab-$mode"
  -machine q35
  -accel "$accel"
  -cpu host -smp 8 -m 8G
  # Venus needs shared host memory for blob resources.
  -object memory-backend-memfd,id=mem,size=8G,share=on
  -numa node,memdev=mem
  -drive if=pflash,format=raw,readonly=on,file="${DESKLAB_OVMF:-/usr/share/OVMF}/OVMF_CODE_4M.fd"
  -drive if=pflash,format=raw,file="$run/OVMF_VARS.fd"
  -device "$gpu"
  -display "gtk,gl=$([ "$mode" = safe ] && echo off || echo on),show-cursor=on"
  -device qemu-xhci -device usb-tablet
  -netdev user,id=n0,hostfwd=tcp:127.0.0.1:${SSH_PORT:-2222}-:22 -device virtio-net-pci,netdev=n0
  -drive file="$disk",if=virtio,format=qcow2,discard=unmap
  -qmp unix:"$run/qmp.sock",server=on,wait=off
  -serial file:"$run/serial.log"
)
[ -n "${HEADLESS:-}" ] && args+=(-display none)
[ -n "$iso" ] && args+=(-drive if=none,id=cd0,file="$iso",media=cdrom,readonly=on -device ide-cd,drive=cd0,bootindex=0)
if [ -n "${SSHKEY:-}" ]; then
  # systemd-tmpfiles reads extra lines from this credential. (NixOS doesn't ship
  # provision.conf, which the simpler ssh.authorized_keys.root credential needs.)
  cred=$(printf 'd /root/.ssh 0700 root root -\nf+ /root/.ssh/authorized_keys 0600 root root - %s\n' "$(cat "$SSHKEY")" | base64 -w0)
  args+=(-smbios "type=11,value=io.systemd.credential.binary:tmpfiles.extra=$cred")
fi
if [ -n "${TOOLS:-}" ]; then
  tools=$("$root/build/${DESKLAB_BUILD_TAG:+$DESKLAB_BUILD_TAG/}target-service/release/desklab-service" tools iso)
  args+=(-drive if=none,id=tools,file="$tools",format=raw,media=cdrom,readonly=on -device ide-cd,drive=tools,serial=desklab-tools)
fi
[ -n "${SEED:-}" ] && args+=(-drive file="$SEED",if=virtio,format=raw,readonly=on)

echo "desklab: $($qemu --version | head -1), accel=$accel, gpu=$gpu" >&2
exec "$qemu" "${args[@]}"
