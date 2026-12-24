# Guest tools for NixOS (Exp 7, N2): virtio-nvgpu's guest side. The counterpart of
# scripts/guest-tools-guest.sh, which can't work here (no /usr/lib or ld.so.conf.d).
{ config, lib, pkgs, ... }:
let
  # Must be exactly the host's driver version.
  hostVersion = "595.112.07";

  # Userspace only, from NVIDIA's installer: no `openSha256`, and `mod` is never built.
  nvidia = (config.boot.kernelPackages.nvidiaPackages.mkDriver {
    version = hostVersion;
    sha256_64bit = "sha256-Gjjs1Tii2mIypzMBhAY69Z6fyUbJCMylVb0HkJhIufA=";
    useSettings = false;
    usePersistenced = false;
  }).override { disable32Bit = true; };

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
  nixpkgs.config = {
    allowUnfreePredicate = p: lib.getName p == "nvidia-x11";
    nvidia.acceptLicense = true;
  };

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
    extraPackages = [ nvidia.out pkgs.egl-wayland pkgs.egl-gbm pkgs.egl-x11 ];
  };
  environment.etc = {
    "egl/egl_external_platform.d".source = "/run/opengl-driver/share/egl/egl_external_platform.d/";
    "nvidia/nvidia-application-profiles-rc".source =
      "${nvidia.bin}/share/nvidia/nvidia-application-profiles-rc";
    "desklab/host-driver-version".text = "${hostVersion}\n";
  };
  environment.systemPackages = [ nvidia.bin pkgs.vulkan-tools pkgs.mesa-demos ];

  # Runs the test tools the host builds (offscreen-draw, wlsync), which expect a normal distro.
  programs.nix-ld = {
    enable = true;
    libraries = with pkgs; [ vulkan-loader libglvnd wayland libgbm libdrm stdenv.cc.cc ];
  };
}
