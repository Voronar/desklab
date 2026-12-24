#!/usr/bin/env bash
# Builds everything the host needs, from the pinned upstream sources plus patches/.
#   scripts/build.sh [part...]    (default: all parts, in this order)
#     key        build/ssh/desklab_ed25519, the SSH key all guests are made with (kept if there)
#     sources    fetch what is missing in upstream/, check it against patches/
#     qemu       build/qemu/qemu-system-x86_64
#     backend    build/target/release/vhost-user-nvgpu, nvgpu-userspace
#     viewer     build/target-viewer/release/desklab-viewer
#     service    build/target-service/release/desklab-service
#     manager    build/target-manager/release/desklab-manager (minutes the first time)
#     tools      the C test tools, in build/exp2 and build/exp4
#     userspace  build/exp4/nvidia-stage: the host's NVIDIA libraries, for the guest tools
# Needs: see scripts/check-host.sh and docs/setup.md.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
b=$root/build
export CARGO_HOME=${CARGO_HOME:-$HOME/.cache/cargo-desklab}
cflags=(-O2 -g -Wall -Wextra -Wno-missing-field-initializers)
quiet() { # <log name> command...: output only on failure
  local log=$b/logs/$1.log; shift; mkdir -p "$b/logs"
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

# A venv with pip, and the meson and pycotap that QEMU ships, unpacked by hand: running
# pip fails in some sandboxes, and QEMU's configure is satisfied with what it finds here.
pybase() {
  rm -rf "$b/pybase"; python3 -m venv --without-pip --system-site-packages "$b/pybase"
  "$b/pybase/bin/python3" -I - "$b/pybase" "$root/upstream/qemu/python/wheels" <<'PY'
import ensurepip, glob, os, sys, sysconfig, zipfile
venv, wheels = sys.argv[1:]
bundled = glob.glob(os.path.join(os.path.dirname(ensurepip.__file__), "_bundled", "pip-*.whl"))
pip = bundled or glob.glob("/usr/share/python-wheels/pip-*.whl")
if not pip: sys.exit("no pip wheel (Ubuntu: python3-venv, python3-pip-whl)")
for w in [pip[0], *glob.glob(wheels + "/meson-*.whl"), *glob.glob(wheels + "/pycotap-*.whl")]:
    zipfile.ZipFile(w).extractall(sysconfig.get_path("purelib"))
m = os.path.join(venv, "bin", "meson")
with open(m, "w") as f:
    f.write(f"#!{venv}/bin/python3\nimport sys\nfrom mesonbuild.mesonmain import main\nsys.exit(main())\n")
os.chmod(m, 0o755)
PY
}

qemu() {
  if [ ! -f "$b/qemu/build.ninja" ]; then
    # QEMU's configure wants a python that can create venvs with pip.
    [ -x "$b/pybase/bin/meson" ] || pybase
    mkdir -p "$b/qemu"
    ( cd "$b/qemu" && quiet qemu-configure "$root/upstream/qemu/configure" --python="$b/pybase/bin/python3" \
        --target-list=x86_64-softmmu --enable-kvm --enable-gtk --enable-opengl --enable-virglrenderer \
        --enable-slirp --enable-vhost-user --disable-docs --disable-werror --disable-debug-info )
  fi
  quiet qemu-build ninja -C "$b/qemu" qemu-system-x86_64 qemu-img
  "$b/qemu/qemu-system-x86_64" --version | head -1
}

backend() {
  ( cd "$root/upstream/virtio-nvgpu" && cargo build -q --locked --release --features vhost-user \
      --bin vhost-user-nvgpu --bin nvgpu-userspace --target-dir "$b/target" )
}

viewer() { cargo build -q --locked --release --manifest-path "$root/viewer/Cargo.toml" --target-dir "$b/target-viewer"; }

service() { cargo build -q --locked --release --manifest-path "$root/service/Cargo.toml" --target-dir "$b/target-service"; }

manager() { cargo build -q --locked --release --manifest-path "$root/manager/Cargo.toml" --target-dir "$b/target-manager"; }

cc_() { # <output> <pkg-config modules or ""> args...
  local out=$1 pc=$2; shift 2
  # shellcheck disable=SC2046,SC2086
  gcc "${cflags[@]}" ${pc:+$(pkg-config --cflags $pc)} -o "$out" "$@" ${pc:+$(pkg-config --libs $pc)}
}

tools() {
  local t=$root/tools p=$root/tools/present x2=$b/exp2 x4=$b/exp4 s xml
  mkdir -p "$x2/gen" "$x4/wlsync-gen"
  for s in vert frag; do
    glslangValidator -V -o "$x2/gen/$s.spv" "$p/present.$s" >/dev/null
    { echo "static const unsigned char present_${s}_spv[] = {"
      od -An -tx1 -v < "$x2/gen/$s.spv" | sed 's/ \([0-9a-f][0-9a-f]\)/0x\1,/g'
      echo "};"
    } > "$x2/gen/present_$s.h"
  done
  cc_ "$x2/presenter" libdrm -I"$p" -I"$x2/gen" "$p/presenter.c" -lvulkan
  cc_ "$x2/dlp-check" libdrm -I"$p" "$p/dlp-check.c" -lvulkan
  for s in xdg-shell presentation-time; do
    xml=/usr/share/wayland-protocols/stable/$s/$s.xml
    wayland-scanner client-header "$xml" "$x4/wlsync-gen/$s-client-protocol.h"
    wayland-scanner private-code "$xml" "$x4/wlsync-gen/$s-protocol.c"
  done
  cc_ "$x4/wlsync" "wayland-client wayland-egl egl glesv2" -I"$x4/wlsync-gen" "$t/wlsync/wlsync.c" \
    "$x4/wlsync-gen/xdg-shell-protocol.c" "$x4/wlsync-gen/presentation-time-protocol.c"
  cc_ "$x4/gbmprobe" "libdrm gbm egl glesv2" -I"$p" "$t/gbmprobe/gbmprobe.c"
  cc_ "$x4/fenceprobe" "gbm egl glesv2" "$t/fenceprobe/fenceprobe.c"
  cc_ "$x4/nofence.so" "" -shared -fPIC "$t/nofence/nofence.c" -ldl
}

userspace() {
  # Only when missing or from another driver release: guests must match the host's driver.
  local ver; ver=$(cat /sys/module/nvidia/version)
  [ -e "$b/exp4/nvidia-stage/lib/libnvidia-glcore.so.$ver" ] && { echo "already staged: $ver"; return; }
  mkdir -p "$b/exp4"; rm -rf "$b/exp4/nvidia-stage"
  "$b/target/release/nvgpu-userspace" --stage "$b/exp4/nvidia-stage" >/dev/null
}

[ $# -gt 0 ] || set -- key sources qemu backend viewer service manager tools userspace
for part in "$@"; do
  case $part in key|sources|qemu|backend|viewer|service|manager|tools|userspace) ;; *) echo "unknown part: $part" >&2; exit 2 ;; esac
done
for part in "$@"; do
  t=$SECONDS; echo "== $part"; $part; echo "== $part: $((SECONDS - t)) s"
done
