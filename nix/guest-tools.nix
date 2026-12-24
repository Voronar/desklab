# Guest tools for NixOS: the counterpart of guest-tools/install, which can't work here (no
# /usr/lib or ld.so.conf.d).
{ config, lib, pkgs, ... }:
let
  # NVIDIA's libraries must be of the host driver's version, so they are not part of the system:
  # the service below takes them from the guest tools disk that desklab attaches. They expect a
  # normal distro's library folders, so it copies them here and sets their search path, as
  # nixpkgs does when it builds them. Only when the disk or the system's libraries changed.
  state = "/var/lib/desklab";
  libPath = lib.makeLibraryPath (with pkgs; [
    libdrm libxext libx11 libxv libxrandr libxcb zlib stdenv.cc.cc wayland libgbm libGL openssl
  ]);

  # What programs look for in /run/opengl-driver, as links to there. Until the service has run
  # they lead nowhere, and programs use Mesa.
  nvidia = pkgs.runCommand "desklab-nvidia-links" { } ''
    mkdir -p $out/lib/gbm $out/share/glvnd/egl_vendor.d $out/share/vulkan/{icd.d,implicit_layer.d}
    for l in libEGL_nvidia.so.0 libGLX_nvidia.so.0 libGLESv1_CM_nvidia.so.1 libGLESv2_nvidia.so.2 \
      libcuda.so.1 libnvcuvid.so.1 libnvidia-allocator.so.1 libnvidia-cfg.so.1 libnvidia-encode.so.1 \
      libnvidia-fbc.so.1 libnvidia-ml.so.1 libnvidia-opticalflow.so.1 libnvidia-ptxjitcompiler.so.1; do
      ln -s ${state}/nvidia/lib/$l $out/lib/$l
    done
    ln -s ${state}/nvidia/lib/libnvidia-allocator.so.1 $out/lib/gbm/nvidia-drm_gbm.so
    for j in glvnd/egl_vendor.d/10_nvidia.json vulkan/icd.d/nvidia_icd.json vulkan/implicit_layer.d/nvidia_layers.json; do
      ln -s ${state}/nvidia/share/$j $out/share/$j
    done
  '';
  tools = pkgs.runCommand "desklab-nvidia-tools" { } ''
    mkdir -p $out/bin
    for b in nvidia-smi nvidia-debugdump; do ln -s ${state}/nvidia/bin/$b $out/bin/$b; done
  '';

  virtio-gpu-nv = config.boot.kernelPackages.callPackage
    ({ stdenv, kernel, kernelModuleMakeFlags }: stdenv.mkDerivation {
      pname = "virtio-gpu-nv";
      version = "0.1-${kernel.version}";
      src = ./driver;
      hardeningDisable = [ "pic" "format" ];
      nativeBuildInputs = kernel.moduleBuildDependencies;
      # nixpkgs' kernels want a signature certificate per module, which modules_install
      # makes through these flags (INSTALL_MOD_STRIP strips first); don't strip after it.
      dontStrip = true;
      kbuild = "-C ${kernel.dev}/lib/modules/${kernel.modDirVersion}/build CONFIG_VIRTIO_GPU_NV=m";
      makeFlags = kernelModuleMakeFlags;
      buildPhase = ''
        runHook preBuild
        make $kbuild M=$PWD $makeFlags -j$NIX_BUILD_CORES modules
        runHook postBuild
      '';
      installPhase = ''
        runHook preInstall
        make $kbuild M=$PWD $makeFlags INSTALL_MOD_PATH=$out modules_install
        runHook postInstall
      '';
      meta.license = lib.licenses.gpl2Only;
    })
    { };

  never = [ "nouveau" "nova_core" "nvidia" "nvidia_drm" "nvidia_modeset" "nvidia_uvm" "nvidia_peermem" "spi_virtio" ];
in
{
  boot.extraModulePackages = [ virtio-gpu-nv ];
  # nvidia.ko would take char major 195 from virtio_gpu_nv. spi_virtio matches virtio
  # id 45 (the spec's SPI id), which virtio-nvgpu uses, and would bind it first.
  boot.blacklistedKernelModules = never;
  boot.extraModprobeConfig = lib.concatMapStrings (m: "install ${m} ${pkgs.coreutils}/bin/false\n") never;

  # NVIDIA's libraries next to Mesa in /run/opengl-driver. Mesa's EGL vendor has to stay:
  # compositors need it. The pieces of nixpkgs' hardware.nvidia for driver 595, without
  # egl-wayland2: programs lose frames with it here (docs/findings/frame-rates-and-pointer.md).
  hardware.graphics = {
    enable = true;
    extraPackages = [ nvidia pkgs.egl-wayland pkgs.egl-gbm pkgs.egl-x11 ];
  };
  environment.etc = {
    "egl/egl_external_platform.d".source = "/run/opengl-driver/share/egl/egl_external_platform.d/";
    "desklab/module-id" = lib.mkIf (builtins.pathExists ./driver/DESKLAB_ID) { source = ./driver/DESKLAB_ID; };
    "nvidia/nvidia-application-profiles-rc".source = "${state}/nvidia/application-profiles-rc";
  };

  systemd.services.desklab-tools = {
    description = "desklab guest tools: NVIDIA libraries of the host's version";
    wantedBy = [ "multi-user.target" ];
    before = [ "display-manager.service" "getty@tty1.service" "greetd.service" ];
    after = [ "local-fs.target" ];
    path = with pkgs; [ util-linux patchelf gnused findutils ];
    serviceConfig = { Type = "oneshot"; RemainAfterExit = true; };
    script = ''
      dev=/dev/disk/by-id/ata-QEMU_DVD-ROM_desklab-tools mnt=/run/desklab/disk new=${state}/new
      for _ in $(seq 50); do [ -e $dev ] && break; sleep 0.1; done
      [ -e $dev ] || { echo "no guest tools disk: the libraries stay as they are"; exit 0; }
      mkdir -p $mnt ${state}
      mountpoint -q $mnt || mount -t iso9660 -o ro,nosuid,nodev $dev $mnt
      trap 'umount $mnt' EXIT
      want="$(cat $mnt/ID) ${libPath}"
      if [ "$(cat ${state}/nvidia/id 2>/dev/null)" != "$want" ]; then
        rm -rf $new; mkdir $new
        cp -r --no-preserve=mode,ownership $mnt/nvidia/. $new/
        rm -f $new/lib/libnvidia-egl-* $new/lib/libOpenCL* $new/lib/libnvidia-pkcs11.so*
        find $new/lib -type f -name '*.so*' -print0 |
          xargs -0 -P 4 -n 1 patchelf --set-rpath "${state}/nvidia/lib:${libPath}"
        for b in nvidia-smi nvidia-debugdump; do
          patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} $new/bin/$b
          patchelf --set-rpath "${state}/nvidia/lib:${libPath}" $new/bin/$b
          chmod 755 $new/bin/$b
        done
        find $new/share -name '*.json' -exec sed -i -E 's#"(lib[^"/]*\.so[^"]*)"#"${state}/nvidia/lib/\1"#' {} +
        echo "$want" > $new/id
        rm -rf ${state}/old
        [ ! -e ${state}/nvidia ] || mv ${state}/nvidia ${state}/old
        mv $new ${state}/nvidia
        rm -rf ${state}/old
        cp $mnt/VERSION ${state}/host-driver-version
      fi
      echo "NVIDIA libraries: $(cat ${state}/host-driver-version)"
    '';
  };
  # So that the host can shut the guest down without a desktop asking its user first.
  services.qemuGuest.enable = true;

  # The disk is for the service, not something to click on.
  services.udev.extraRules = ''
    SUBSYSTEM=="block", ENV{ID_SERIAL}=="QEMU_DVD-ROM_desklab-tools", ENV{UDISKS_IGNORE}="1"
  '';
  environment.systemPackages = [ tools pkgs.vulkan-tools pkgs.mesa-demos ];

  # Runs the test tools the host builds (offscreen-draw, wlsync), which expect a normal distro.
  programs.nix-ld = {
    enable = true;
    libraries = with pkgs; [ vulkan-loader libglvnd wayland libgbm libdrm stdenv.cc.cc ];
  };
}
