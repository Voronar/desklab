# Where releases are built: the oldest Ubuntu they run on, as programs need the glibc they were
# built with or a newer one. Used by scripts/release.sh.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl git patch pkg-config ninja-build python3 python3-venv python3-pip-whl \
    python3-setuptools-whl flex bison glslang-tools dpkg-dev file zstd ovmf xorriso openssh-client \
    libglib2.0-dev libpixman-1-dev libgtk-3-dev libepoxy-dev libslirp-dev libvirglrenderer-dev libgbm-dev libdrm-dev \
    zlib1g-dev libzstd-dev libseccomp-dev libpng-dev \
    libwayland-dev wayland-protocols libegl-dev libgles-dev libvulkan-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
  && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup
RUN curl -fsSL https://sh.rustup.rs -o /tmp/rustup.sh \
  && CARGO_HOME=/opt/cargo sh /tmp/rustup.sh -y --profile minimal --default-toolchain 1.100.1 --no-modify-path \
  && rm /tmp/rustup.sh
ENV PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
