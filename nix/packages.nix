# desklab for `nix run`: the same revisions and patches as scripts/build.sh, in the installed
# layout (service/api/src/paths.rs). scripts/build.sh stays for working on the code.
{ lib, stdenv, runCommand, fetchgit, makeRustPlatform, rustPackages_1_100, qemu, makeWrapper, linkFarm
, pkg-config, python3, xorriso, libslirp, pixman, openssh, OVMF
, vulkan-loader, vulkan-headers, libdrm, wayland, libGL, libxcb, libxkbcommon, libx11, libxext, fontconfig, freetype
}:
let
  src = ../.;
  # The backend's tests and ours need sockets and a GPU; scripts/build.sh and `desklab test` run them.
  rust = makeRustPlatform { inherit (rustPackages_1_100) rustc cargo; };
  version = (lib.importTOML (src + "/service/cli/Cargo.toml")).package.version;

  pins = lib.listToAttrs (map (l: let w = lib.splitString " " l; in lib.nameValuePair (lib.head w) { url = lib.elemAt w 1; rev = lib.elemAt w 2; })
    (lib.filter (l: l != "" && !lib.hasPrefix "#" l) (lib.splitString "\n" (builtins.readFile (src + "/patches/sources")))));
  patchesOf = name: map (f: src + "/patches/${name}/${f}")
    (lib.filter (lib.hasSuffix ".patch") (lib.attrNames (builtins.readDir (src + "/patches/${name}"))));

  # When a revision in patches/sources changes: put lib.fakeHash here, build, and take the hash that the error names.
  nvgpuSrc = fetchgit { inherit (pins.virtio-nvgpu) url rev; hash = "sha256-Y4RrrLUcBZoScun9oR1/6I+1w2iIlfWP78+3uCkPZg0="; };
  qemuSrc = fetchgit { inherit (pins.qemu) url rev; hash = "sha256-mX5WgAwq66aHd44bx3PkpCEcmFL1KPCP1bwnby2JkAM="; };
  # QEMU's releases bring this along, its repository doesn't.
  keycodemapdb = let
    wrap = builtins.readFile "${qemuSrc}/subprojects/keycodemapdb.wrap";
    rev = lib.head (builtins.match ".*revision = ([0-9a-f]+).*" (lib.replaceStrings [ "\n" ] [ " " ] wrap));
  in fetchgit { url = "https://gitlab.com/qemu-project/keycodemapdb.git"; inherit rev; hash = "sha256-EQrnBAXQhllbVCHpOsgREzYGncMUPEIoWFGnjo+hrH4="; };

  machine = (qemu.override {
    hostCpuTargets = [ "x86_64-softmmu" ];
    minimal = true;
    enableTools = true;
    enableBlobs = true;
    gtkSupport = true;
    openGLSupport = true;
    virglSupport = true;
    seccompSupport = true;
    rutabagaSupport = false;
    sdlSupport = false;
  }).overrideAttrs (old: {
    pname = "desklab-qemu";
    version = "${lib.substring 0 10 pins.qemu.rev}";
    src = qemuSrc;
    patches = patchesOf "qemu";
    buildInputs = old.buildInputs ++ [ libslirp pixman ];
    postPatch = old.postPatch + ''
      cp -r ${keycodemapdb} subprojects/keycodemapdb
      chmod -R u+w subprojects/keycodemapdb
    '';
    # Without TCG, QEMU's own processor emulation: we always use KVM, and its tests need more downloads.
    configureFlags = old.configureFlags ++ [ "--disable-download" "--disable-tcg" "--enable-slirp" "--enable-vhost-user" "--disable-werror" ];
  });

  backend = rust.buildRustPackage {
    pname = "vhost-user-nvgpu";
    inherit version;
    src = nvgpuSrc;
    patches = patchesOf "virtio-nvgpu";
    cargoLock.lockFile = "${nvgpuSrc}/Cargo.lock";
    buildFeatures = [ "vhost-user" ];
    cargoBuildFlags = [ "--bin" "vhost-user-nvgpu" ];
    doCheck = false;
  };
  # What the guests build their module from.
  module = runCommand "desklab-module-source" { } ''
    cp -r ${nvgpuSrc} s; chmod -R u+w s
    for p in ${toString (map (p: "${p}") (patchesOf "virtio-nvgpu"))}; do patch -d s -p1 -s --no-backup-if-mismatch < $p; done
    cp -r s/driver $out
  '';

  program = name: dir: args: rust.buildRustPackage ({
    pname = name;
    inherit version;
    src = lib.fileset.toSource { root = src; fileset = lib.fileset.unions ([ (src + "/${dir}") ] ++ lib.optional (dir == "manager") (src + "/service")); };
    sourceRoot = "source/${dir}";
    cargoLock.lockFile = src + "/${dir}/Cargo.lock";
    doCheck = false;
  } // args);
  service = program "desklab-service" "service" { cargoBuildFlags = [ "--workspace" ]; };
  viewer = program "desklab-viewer" "viewer" { };
  manager = program "desklab-manager" "manager" {
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [ libxcb libxkbcommon fontconfig freetype ];
  };
  frame = stdenv.mkDerivation {
    name = "desklab-dlp-check";
    src = src + "/tools/present";
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [ libdrm vulkan-loader vulkan-headers ];
    buildPhase = "$CC -O2 -Wall -o dlp-check dlp-check.c $(pkg-config --cflags --libs libdrm vulkan)";
    installPhase = "install -D dlp-check $out/bin/dlp-check";
  };

  libexec = linkFarm "desklab-lib" {
    qemu-system-x86_64 = "${machine}/bin/qemu-system-x86_64";
    qemu-img = "${machine}/bin/qemu-img";
    vhost-user-nvgpu = "${backend}/bin/vhost-user-nvgpu";
    desklab-service = "${service}/bin/desklab-service";
    desklab-viewer = "${viewer}/bin/desklab-viewer";
    dlp-check = "${frame}/bin/dlp-check";
  };
  share = linkFarm "desklab-share" {
    qemu = "${machine}/share/qemu";
    "ovmf/OVMF_CODE_4M.fd" = "${OVMF.fd}/FV/OVMF_CODE.fd";
    "ovmf/OVMF_VARS_4M.fd" = "${OVMF.fd}/FV/OVMF_VARS.fd";
    guest-tools = src + "/guest-tools";
    inherit module;
    "guest-tools.nix" = src + "/nix/guest-tools.nix";
    "nvidia-userspace.py" = src + "/scripts/nvidia-userspace.py";
  };
in
runCommand "desklab-${version}" {
  nativeBuildInputs = [ makeWrapper ];
  passthru = { inherit machine backend module service viewer manager frame; };
  meta = { description = "Linux desktops in virtual machines, on the host's NVIDIA GPU"; mainProgram = "desklab-manager"; platforms = [ "x86_64-linux" ]; };
} ''
  for p in ${service}/bin/desklab ${manager}/bin/desklab-manager; do
    makeWrapper $p $out/bin/''${p##*/} \
      --set DESKLAB_LIB ${libexec} --set DESKLAB_SHARE ${share} \
      --suffix PATH : ${lib.makeBinPath [ python3 xorriso openssh ]} \
      --suffix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ vulkan-loader wayland libGL libxkbcommon libxcb libx11 libxext fontconfig ]}
  done
  for a in desklab-manager desklab-viewer; do install -Dm644 ${src}/packaging/$a.desktop $out/share/applications/$a.desktop; done
  install -Dm644 ${src}/packaging/desklab.svg $out/share/icons/hicolor/scalable/apps/desklab.svg
''
