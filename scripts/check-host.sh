#!/usr/bin/env bash
# Can this computer build and run desklab? Changes nothing. Names of missing packages are
# Ubuntu 26.04's. Exit 1 if something is missing.
set -uo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
bad=0 pkgs=()
ok() { printf '  ok    %s\n' "$*"; }
no() { printf '  NO    %s\n' "$*"; bad=1; }
warn() { printf '  note  %s\n' "$*"; }

echo "programs, libraries and files"
need() { # <package> <what> test...
  local pkg=$1 what=$2; shift 2
  "$@" >/dev/null 2>&1 || { no "$what (package $pkg)"; pkgs+=("$pkg"); }
}
while read -r pkg cmd; do need "$pkg" "$cmd" command -v "$cmd"; done <<'L'
git git
patch patch
gcc gcc
ninja-build ninja
pkgconf pkg-config
glslang-tools glslangValidator
libwayland-bin wayland-scanner
xorriso xorriso
curl curl
openssh-client ssh-keygen
qemu-system-x86 qemu-system-x86_64
qemu-utils qemu-img
L
while read -r pkg mod; do need "$pkg" "$mod" pkg-config --exists "$mod"; done <<'L'
libgtk-3-dev gtk+-3.0
libslirp-dev slirp
libvirglrenderer-dev virglrenderer
libepoxy-dev epoxy
libpixman-1-dev pixman-1
libdrm-dev libdrm
libgbm-dev gbm
libegl-dev egl
libgles-dev glesv2
libwayland-dev wayland-client
libvulkan-dev vulkan
wayland-protocols wayland-protocols
L
need ovmf "UEFI firmware in /usr/share/OVMF" test -f /usr/share/OVMF/OVMF_CODE_4M.fd
need python3-venv "python3's ensurepip" python3 -c 'import ensurepip'
need python3-pip-whl "a pip wheel" python3 -c 'import ensurepip, glob, os, sys
sys.exit(not (glob.glob(os.path.dirname(ensurepip.__file__) + "/_bundled/pip-*.whl") or glob.glob("/usr/share/python-wheels/pip-*.whl")))'
python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null || no "Python 3.11 or newer"
command -v cargo >/dev/null || no "cargo (https://rustup.rs, or package cargo)"
[ $bad = 0 ] && ok "all there"
[ ${#pkgs[@]} = 0 ] || printf '\n    sudo apt install %s\n\n' "${pkgs[*]}"

echo "NVIDIA driver"
want=595.112.07 have=$(cat /sys/module/nvidia/version 2>/dev/null || echo none)
if [ "$have" = "$want" ]; then ok "$have"; else
  no "driver $have. It must be exactly $want: the backend knows that release's interfaces (patches/virtio-nvgpu/0001)"; fi
if [ "$have" != none ]; then
  grep -q "Open Kernel Module" /proc/driver/nvidia/version 2>/dev/null && ok "open kernel modules" || no "NVIDIA's open kernel modules (tested only with them)"
fi
ls /usr/share/egl/egl_external_platform.d/*nvidia* >/dev/null 2>&1 && ok "EGL platform files" ||
  no "/usr/share/egl/egl_external_platform.d has no NVIDIA files (part of the driver's packages)"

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
