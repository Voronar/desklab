#!/usr/bin/env bash
# Build Exp 2: build/exp2/presenter (C, Vulkan producer), build/exp2/dlp-check
# (C, pixel checker) and
# build/target-viewer/release/desklab-viewer (Rust, Wayland viewer).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
src=$root/tools/present
out=$root/build/exp2
mkdir -p "$out/gen"
for s in vert frag; do
  glslangValidator -V -o "$out/gen/$s.spv" "$src/present.$s" >/dev/null
  { echo "static const unsigned char present_${s}_spv[] = {"
    od -An -tx1 -v < "$out/gen/$s.spv" | sed 's/ \([0-9a-f][0-9a-f]\)/0x\1,/g'
    echo "};"
  } > "$out/gen/present_$s.h"
done
gcc -O2 -g -Wall -Wextra -Wno-missing-field-initializers -I"$src" -I"$out/gen" \
  $(pkg-config --cflags libdrm) -o "$out/presenter" "$src/presenter.c" -lvulkan
echo "built: $out/presenter"
gcc -O2 -g -Wall -Wextra -Wno-missing-field-initializers -I"$src" \
  $(pkg-config --cflags libdrm) -o "$out/dlp-check" "$src/dlp-check.c" -lvulkan
echo "built: $out/dlp-check"
export CARGO_HOME=${CARGO_HOME:-$HOME/.cache/cargo-desklab}
cargo build --release --manifest-path "$root/viewer/Cargo.toml" --target-dir "$root/build/target-viewer"
cargo test --release --manifest-path "$root/viewer/Cargo.toml" --target-dir "$root/build/target-viewer" -q
echo "built: $root/build/target-viewer/release/desklab-viewer"
