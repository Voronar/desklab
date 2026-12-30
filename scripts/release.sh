#!/usr/bin/env bash
# Makes the release files, in a container of an older Ubuntu (packaging/Dockerfile), so that they
# run there and on everything newer: build/release/desklab-<version>-x86_64.tar.zst and
# build/release/desklab_<version>_amd64.deb. Publishes nothing.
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
  scripts/build.sh qemu backend viewer service manager tools
  out=$root/build/$tag work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
  top=$work/desklab-$version
  scripts/install.sh "$top"
  cp packaging/INSTALL.txt "$top/"
  tar -C "$work" --owner=0 --group=0 --sort=name -cf - "desklab-$version" | zstd -q -T0 -10 -f -o "$out/desklab-$version-x86_64.tar.zst"

  deb=$work/deb; mkdir -p "$deb/DEBIAN" "$deb/debian"
  scripts/install.sh "$deb/usr"
  echo "Source: desklab" > "$deb/debian/control"
  deps=$(cd "$deb" && dpkg-shlibdeps -O --ignore-missing-info usr/lib/desklab/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
  rm -r "$deb/debian"
  [ -n "$deps" ] || { echo "no dependencies found" >&2; exit 1; }
  # Loaded at run time, so not found above: by the manager, and by NVIDIA's Vulkan driver.
  deps+=", libegl1, libwayland-client0, libwayland-egl1"
  cat > "$deb/DEBIAN/control" <<X
Package: desklab
Version: $version
Architecture: amd64
Section: admin
Priority: optional
Maintainer: desklab
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: $deps, ca-certificates, python3, xorriso
Recommends: openssh-client
Description: Linux desktops in virtual machines, on this computer's NVIDIA GPU
 Virtual machines whose desktops use the host's NVIDIA GPU without giving it up, with a
 manager and a command. It needs the NVIDIA driver with the open kernel modules, 535.129.03 or
 newer. NVIDIA's libraries for the guests are downloaded from NVIDIA at the first start.
X
  # The socket for everyone who logs in, as other packages with user units do.
  cat > "$deb/DEBIAN/postinst" <<'X'
#!/bin/sh
set -e
[ "$1" != configure ] || ! command -v systemctl >/dev/null || systemctl --global enable desklab.socket >/dev/null 2>&1 || true
X
  cat > "$deb/DEBIAN/prerm" <<'X'
#!/bin/sh
set -e
[ "$1" != remove ] || ! command -v systemctl >/dev/null || systemctl --global disable desklab.socket >/dev/null 2>&1 || true
X
  chmod 755 "$deb/DEBIAN/postinst" "$deb/DEBIAN/prerm"
  dpkg-deb -Zzstd --root-owner-group -b "$deb" "$out/desklab_${version}_amd64.deb" >/dev/null
  exit
fi

[ "${1:-}" = --no-tests ] || "$root/desklab" test quick
"$root/scripts/sources.sh" check virtio-nvgpu qemu
docker build -q -t desklab-release "$root/packaging" >/dev/null
mkdir -p "$root/build/$tag/home" "$root/build/$tag/cargo"
# Only the folders it needs, and only its own build folder to write to: no keys, no guests.
mounts=()
for d in cli guest-tools manager nix packaging patches scripts service tools upstream viewer; do mounts+=(-v "$root/$d:/desklab/$d:ro"); done
docker run --rm -u "$(id -u):$(id -g)" "${mounts[@]}" -v "$root/build/$tag:/desklab/build/$tag" \
  -e HOME="/desklab/build/$tag/home" -e CARGO_HOME="/desklab/build/$tag/cargo" \
  desklab-release /desklab/scripts/release.sh --in-container
ls -lh "$root/build/$tag/"desklab[-_]"$version"*
