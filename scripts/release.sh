#!/usr/bin/env bash
# Makes the release files, in a container of an older Ubuntu (packaging/Dockerfile), so that they
# run there and on everything newer. In build/release/, publishing nothing:
#   desklab_<version>_amd64.deb              desklab; needs the next one
#   desklab-gpu_<version>_amd64.deb          the GPU part alone, also for other VM managers
#   desklab-<version>-x86_64.tar.zst         both
#   desklab-gpu-<version>-x86_64.tar.zst     the GPU part alone
#   scripts/release.sh             the quick tests, then the files
#   scripts/release.sh --no-tests
# The first run takes about 5 minutes; the container's builds are kept in build/release/.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/service/cli/Cargo.toml" | head -1)
tag=release

if [ "${1:-}" = --in-container ]; then
  cd "$root"
  export DESKLAB_BUILD_TAG=$tag
  scripts/build.sh qemu backend viewer gpu service manager tools
  out=$root/build/$tag work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
  tarball() { # <name> [part]
    local top=$work/$1-$version
    scripts/install.sh "$top" "${@:2}"
    cp "packaging/INSTALL${2:+-$2}.txt" "$top/INSTALL.txt"
    tar -C "$work" --owner=0 --group=0 --sort=name -cf - "$1-$version" | zstd -q -T0 -10 -f -o "$out/$1-$version-x86_64.tar.zst"
  }
  tarball desklab
  tarball desklab-gpu gpu

  deb() { # <name> <part> <more dependencies> <other fields>
    local d=$work/deb-$1 deps
    mkdir -p "$d/DEBIAN" "$d/debian"
    scripts/install.sh "$d/usr" "$2"
    echo "Source: desklab" > "$d/debian/control"
    deps=$(cd "$d" && dpkg-shlibdeps -O --ignore-missing-info "usr/lib/$1"/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
    rm -r "$d/debian"
    [ -n "$deps" ] || { echo "no dependencies found" >&2; return 1; }
    { printf '%s\n' "Package: $1" "Version: $version" "Architecture: amd64" "Section: admin" "Priority: optional" \
        "Maintainer: desklab" "Installed-Size: $(du -sk "$d/usr" | cut -f1)" "Depends: $deps, $3"
      cat; } > "$d/DEBIAN/control"
  }
  pack() { dpkg-deb -Zzstd --root-owner-group -b "$work/deb-$1" "$out/$1_${version}_amd64.deb" >/dev/null; }

  # Loaded at run time, so not found by dpkg-shlibdeps: by NVIDIA's Vulkan driver, and by the manager.
  deb desklab-gpu gpu "ca-certificates, python3, xorriso, libegl1, libwayland-client0" <<'X'
Description: the NVIDIA GPU of this computer for virtual machines, with QEMU
 For programs that manage virtual machines: a command that starts the GPU's backend for a QEMU
 guest, QEMU with the changes that needs, a window without copies, and the tools for the guest.
 It needs the NVIDIA driver with the open kernel modules, 535.129.03 or newer. NVIDIA's libraries
 for the guests are downloaded from NVIDIA at the first start.
X
  pack desklab-gpu
  deb desklab app "desklab-gpu (= $version), libegl1, libwayland-client0, libwayland-egl1" <<'X'
Recommends: openssh-client
Description: Linux desktops in virtual machines, on this computer's NVIDIA GPU
 Virtual machines whose desktops use the host's NVIDIA GPU without giving it up, with a
 manager and a command.
X
  # The socket for everyone who logs in, as other packages with user units do.
  cat > "$work/deb-desklab/DEBIAN/postinst" <<'X'
#!/bin/sh
set -e
[ "$1" != configure ] || ! command -v systemctl >/dev/null || systemctl --global enable desklab.socket >/dev/null 2>&1 || true
X
  cat > "$work/deb-desklab/DEBIAN/prerm" <<'X'
#!/bin/sh
set -e
[ "$1" != remove ] || ! command -v systemctl >/dev/null || systemctl --global disable desklab.socket >/dev/null 2>&1 || true
X
  chmod 755 "$work"/deb-desklab/DEBIAN/{postinst,prerm}
  pack desklab
  exit
fi

[ "${1:-}" = --no-tests ] || "$root/desklab" test quick
"$root/scripts/sources.sh" check virtio-nvgpu qemu
docker build -q -t desklab-release "$root/packaging" >/dev/null
mkdir -p "$root/build/$tag/home" "$root/build/$tag/cargo"
# Only the folders it needs, and only its own build folder to write to: no keys, no guests.
mounts=()
for d in cli docs examples gpu guest-tools manager nix packaging patches scripts service tools upstream viewer; do mounts+=(-v "$root/$d:/desklab/$d:ro"); done
docker run --rm -u "$(id -u):$(id -g)" "${mounts[@]}" -v "$root/build/$tag:/desklab/build/$tag" \
  -e HOME="/desklab/build/$tag/home" -e CARGO_HOME="/desklab/build/$tag/cargo" \
  desklab-release /desklab/scripts/release.sh --in-container
ls -lh "$root/build/$tag/"desklab*"$version"*
