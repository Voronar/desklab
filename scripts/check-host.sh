#!/usr/bin/env bash
# Can this computer build and run desklab? Changes nothing. Checks only what `nix develop` can't
# bring: the kernel, the NVIDIA driver, access to devices, the desktop, memory and disk.
# Exit 1 if something is missing.
set -uo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
bad=0
ok() { printf '  ok    %s\n' "$*"; }
no() { printf '  NO    %s\n' "$*"; bad=1; }
warn() { printf '  note  %s\n' "$*"; }

echo "programs and libraries"
if [ "${DESKLAB_BUILD_TAG:-}" = nix ]; then ok "in the shell of nix develop"
elif command -v nix >/dev/null; then warn "not in the shell that has them: run nix develop first"
else no "no nix (https://nixos.org/download), which brings them all"; fi
command -v python3 >/dev/null || { echo "  the next checks need python3: run this in nix develop"; exit 1; }

echo "kernel"
# QEMU asks KVM for this (honor-guest-pat=on) and stops without it. 213 is
# KVM_CAP_DISABLE_QUIRKS2, bit 9 KVM_X86_QUIRK_IGNORE_GUEST_PAT.
if [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then warn "$(uname -r); KVM can't be asked, see devices"
elif python3 -I -c 'import fcntl
with open("/dev/kvm", "rb+", 0) as f: raise SystemExit(not fcntl.ioctl(f, 0xAE03, 213) & 1 << 9)' 2>/dev/null
then ok "$(uname -r), KVM can keep the guest's memory types"
else no "$(uname -r): KVM can't keep the guest's memory types (honor-guest-pat); works with Linux 7.0"; fi

echo "NVIDIA driver"
read -r level text < <(python3 -I "$root/cli/driver.py")
case $level in ok) ok "$text" ;; note) warn "$text" ;; *) no "${text:-could not run cli/driver.py}" ;; esac
case $(nvidia-smi 2>&1) in *mismatch*)
  warn "the NVIDIA libraries were updated and the loaded driver wasn't: until you restart the computer, VMs work, but the manager and other new GPU programs don't" ;; esac

echo "devices"
for d in /dev/kvm /dev/nvidiactl /dev/nvidia0 /dev/dri/renderD128; do
  if [ -r $d ] && [ -w $d ]; then ok "$d"; else no "no read and write access to $d (groups kvm and render, or a desktop login)"; fi
done

echo "the rest"
[ -n "${WAYLAND_DISPLAY:-}" ] && ok "a Wayland session" || no "no Wayland session (WAYLAND_DISPLAY is unset); needed to show a guest, not to build"
mem=$(awk '/MemTotal/ {print int($2 / 1048576 + 0.5)}' /proc/meminfo)
[ "$mem" -ge 15 ] && ok "$mem GiB of memory (a guest takes 8)" || warn "$mem GiB of memory; a guest takes 8, see guests/*.toml"
free=$(df -BG --output=avail "$root" | tail -1 | tr -dc 0-9)
[ "$free" -ge 80 ] && ok "$free GiB free" || warn "$free GiB free; all guests together need about 80"
[ ${#root} -le 60 ] || no "the path $root is too long: sockets under build/run/ would pass the 108-character limit"
[ $bad = 0 ] && echo "ready" || echo "not ready"
exit $bad
