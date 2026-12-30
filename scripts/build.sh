#!/usr/bin/env bash
# Builds everything the host needs, from the pinned upstream sources plus patches/.
#   nix develop                   the shell with everything it needs (flake.nix)
#   scripts/build.sh [part...]    (default: all parts, in this order)
#     key        build/ssh/desklab_ed25519, the SSH key all guests are made with (kept if there)
#     sources    fetch what is missing in upstream/, check it against patches/
#     qemu       build/qemu/qemu-system-x86_64
#     backend    build/target/release/vhost-user-nvgpu, nvgpu-userspace
#     viewer     build/target-viewer/release/desklab-viewer
#     gpu        build/target-gpu/release/desklab-gpu, the GPU part for other VM managers
#     service    build/target-service/release/desklab-service, desklab
#     manager    build/target-manager/release/desklab-manager (minutes the first time)
#     tools      the C test tools, in build/exp2 and build/exp4
#     userspace  build/exp4/nvidia-stage: NVIDIA's libraries of the running driver's release, for
#                programs of the Nix shell, and for tests after a driver update
# Env: DESKLAB_BUILD_TAG  build into build/<tag>/ instead of build/, so that builds from different
#        shells don't mix; `nix develop` sets it to "nix". The SSH key and nvidia-stage are the
#        same for all and stay where they are.
#      DESKLAB_WAYLAND_PROTOCOLS, DESKLAB_PIP_WHEELS  folders; Ubuntu's if unset
#      DESKLAB_GUEST_CC      compiler for the tools that run inside guests (default gcc)
#      DESKLAB_HOST_LDFLAGS  extra linker flags for host programs that load graphics libraries
# What the host must have: scripts/check-host.sh.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
b=$root/build
o=$b${DESKLAB_BUILD_TAG:+/$DESKLAB_BUILD_TAG}   # what we build; $b is for what all builds share
protocols=${DESKLAB_WAYLAND_PROTOCOLS:-/usr/share/wayland-protocols}
export DESKLAB_PIP_WHEELS=${DESKLAB_PIP_WHEELS:-/usr/share/python-wheels}
export ZIG_GLOBAL_CACHE_DIR=${ZIG_GLOBAL_CACHE_DIR:-$o/zig-cache}
export CARGO_HOME=${CARGO_HOME:-$HOME/.cache/cargo-desklab}
cflags=(-O2 -g -Wall -Wextra -Wno-missing-field-initializers)
quiet() { # <log name> command...: output only on failure
  local log=$o/logs/$1.log; shift; mkdir -p "$o/logs"
  "$@" > "$log" 2>&1 || { tail -40 "$log" >&2; echo "failed, see $log" >&2; return 1; }
}

key() {
  local k=$b/ssh/desklab_ed25519
  [ -f "$k" ] && { echo "already there"; return; }
  mkdir -p "$b/ssh"; chmod 700 "$b/ssh"
  ssh-keygen -q -t ed25519 -N '' -C desklab -f "$k"
}

sources() {
  "$root/scripts/sources.sh" fetch virtio-nvgpu qemu
  "$root/scripts/sources.sh" check virtio-nvgpu qemu
}

# A venv with pip, setuptools and the meson and pycotap that QEMU ships, unpacked by hand:
# running pip fails in some sandboxes, and QEMU's configure is satisfied with what it finds here.
pybase() {
  rm -rf "$o/pybase"; python3 -m venv --without-pip --system-site-packages "$o/pybase"
  "$o/pybase/bin/python3" -I - "$o/pybase" "$root/upstream/qemu/python/wheels" <<'PY'
import ensurepip, glob, os, sys, sysconfig, zipfile
venv, wheels = sys.argv[1:]
given = os.environ["DESKLAB_PIP_WHEELS"]
bundled = os.path.join(os.path.dirname(ensurepip.__file__), "_bundled")
pip = glob.glob(given + "/pip-*.whl") or glob.glob(bundled + "/pip-*.whl")
if not pip: sys.exit(f"no pip wheel in {given}")
pip = pip[:1] + glob.glob(given + "/setuptools-*.whl")[:1]
for w in [*pip, *glob.glob(wheels + "/meson-*.whl"), *glob.glob(wheels + "/pycotap-*.whl")]:
    zipfile.ZipFile(w).extractall(sysconfig.get_path("purelib"))
m = os.path.join(venv, "bin", "meson")
with open(m, "w") as f:
    f.write(f"#!{venv}/bin/python3\nimport sys\nfrom mesonbuild.mesonmain import main\nsys.exit(main())\n")
os.chmod(m, 0o755)
PY
}

qemu() {
  if [ ! -f "$o/qemu/build.ninja" ]; then
    # QEMU's configure wants a python that can create venvs with pip.
    [ -x "$o/pybase/bin/meson" ] || pybase
    mkdir -p "$o/qemu"
    ( cd "$o/qemu" && quiet qemu-configure "$root/upstream/qemu/configure" --python="$o/pybase/bin/python3" \
        --target-list=x86_64-softmmu --enable-kvm --enable-gtk --enable-opengl --enable-virglrenderer \
        --enable-slirp --enable-vhost-user --disable-docs --disable-werror --disable-debug-info )
  fi
  quiet qemu-build ninja -C "$o/qemu" qemu-system-x86_64 qemu-img
  "$o/qemu/qemu-system-x86_64" --version | head -1
}

backend() {
  ( cd "$root/upstream/virtio-nvgpu" && cargo build -q --locked --release --features vhost-user \
      --bin vhost-user-nvgpu --bin nvgpu-userspace --target-dir "$o/target" )
}

viewer() { cargo build -q --locked --release --manifest-path "$root/viewer/Cargo.toml" --target-dir "$o/target-viewer"; }

gpu() { cargo build -q --locked --release --manifest-path "$root/gpu/Cargo.toml" --target-dir "$o/target-gpu"; }

service() { cargo build -q --locked --release --workspace --manifest-path "$root/service/Cargo.toml" --target-dir "$o/target-service"; }

# It loads the graphics libraries when it starts. $ORIGIN is the program's own folder.
manager() {
  NIX_LDFLAGS="${NIX_LDFLAGS:-}${DESKLAB_HOST_LDFLAGS:+ $DESKLAB_HOST_LDFLAGS:\$ORIGIN/../../../exp4/nvidia-stage/lib}" \
    cargo build -q --locked --release --manifest-path "$root/manager/Cargo.toml" --target-dir "$o/target-manager"
}

cc_() { # <compiler> <output> <pkg-config modules or ""> args...
  local cc=$1 out=$2 pc=$3; shift 3
  # shellcheck disable=SC2046,SC2086
  $cc "${cflags[@]}" ${pc:+$(pkg-config --cflags $pc)} -o "$out" "$@" -Wl,--as-needed ${pc:+$(pkg-config --libs $pc)}
}
guest() { cc_ "${DESKLAB_GUEST_CC:-gcc}" "$@"; }
host() { # like guest, for this computer: finds its NVIDIA driver, also from the Nix shell
  NIX_LDFLAGS="${NIX_LDFLAGS:-}${DESKLAB_HOST_LDFLAGS:+ $DESKLAB_HOST_LDFLAGS:\$ORIGIN/../../exp4/nvidia-stage/lib}" cc_ gcc "$@"
}

tools() {
  local t=$root/tools p=$root/tools/present x2=$o/exp2 x4=$o/exp4 s xml
  mkdir -p "$x2/gen" "$x4/wlsync-gen"
  for s in vert frag; do
    glslangValidator -V -o "$x2/gen/$s.spv" "$p/present.$s" >/dev/null
    { echo "static const unsigned char present_${s}_spv[] = {"
      od -An -tx1 -v < "$x2/gen/$s.spv" | sed 's/ \([0-9a-f][0-9a-f]\)/0x\1,/g'
      echo "};"
    } > "$x2/gen/present_$s.h"
  done
  guest "$x2/presenter" "libdrm vulkan" -I"$p" -I"$x2/gen" "$p/presenter.c"
  host "$x2/dlp-check" "libdrm vulkan" -I"$p" "$p/dlp-check.c"
  for s in xdg-shell presentation-time; do
    xml=$protocols/stable/$s/$s.xml
    wayland-scanner client-header "$xml" "$x4/wlsync-gen/$s-client-protocol.h"
    wayland-scanner private-code "$xml" "$x4/wlsync-gen/$s-protocol.c"
  done
  local wlsync=("wayland-client wayland-egl egl glesv2" -I"$x4/wlsync-gen" "$t/wlsync/wlsync.c"
    "$x4/wlsync-gen/xdg-shell-protocol.c" "$x4/wlsync-gen/presentation-time-protocol.c")
  guest "$x4/wlsync" "${wlsync[@]}"
  # `desklab test perf` compares with the same program on the host. The guests' one finds the
  # host's driver like any other program there, but doesn't start on NixOS.
  rm -f "$x4/wlsync-host"
  if [ -e /run/opengl-driver ]; then host "$x4/wlsync-host" "${wlsync[@]}"; else ln -s wlsync "$x4/wlsync-host"; fi
  guest "$x4/gbmprobe" "libdrm gbm egl glesv2" -I"$p" "$t/gbmprobe/gbmprobe.c"
  guest "$x4/fenceprobe" "gbm egl glesv2" "$t/fenceprobe/fenceprobe.c"
  guest "$x4/nofence.so" "" -shared -fPIC "$t/nofence/nofence.c" -ldl
}

userspace() {
  # Only when missing or from another driver release.
  local ver; ver=$(cat /sys/module/nvidia/version)
  [ -e "$b/exp4/nvidia-stage/lib/libnvidia-glcore.so.$ver" ] && { echo "already staged: $ver"; return; }
  python3 -I "$root/scripts/nvidia-userspace.py" stage "$ver" "$b/exp4/nvidia-stage"
}

[ $# -gt 0 ] || set -- key sources qemu backend viewer gpu service manager tools userspace
for part in "$@"; do
  case $part in key|sources|qemu|backend|viewer|gpu|service|manager|tools|userspace) ;; *) echo "unknown part: $part" >&2; exit 2 ;; esac
done
for part in "$@"; do
  t=$SECONDS; echo "== $part"; $part; echo "== $part: $((SECONDS - t)) s"
done
