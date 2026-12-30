# Everything scripts/build.sh and the tests need, except what only the host can give:
# scripts/check-host.sh lists that.
{ lib, mkShell, linkFarm, symlinkJoin, runCommand, patchelf
, rustPackages_1_100, python3, zig, ninja, pkg-config, glslang, wayland-scanner, git, patch
, xorriso, curl, openssh, qemu_kvm, OVMF
, glib, pixman, gtk3, libepoxy, libslirp, virglrenderer, libgbm, libdrm, zlib, zstd, libseccomp
, wayland, wayland-protocols, libGL, libglvnd, vulkan-loader, vulkan-headers
, libxcb, libxkbcommon, libx11, libxext
}:

let
  # The two that load a graphics driver, for programs that run on the host. On Ubuntu the
  # driver is named without a folder. Nix's libraries would look for it only among their own;
  # without a path of their own they look where the program says (DESKLAB_HOST_LDFLAGS).
  # This needs no VK_* or __EGL_* variables, which would also reach Ubuntu's programs.
  loaders = runCommand "desklab-graphics-loaders" { nativeBuildInputs = [ patchelf ]; } ''
    mkdir -p $out/lib
    cp -P ${vulkan-loader}/lib/libvulkan.so* ${libglvnd}/lib/lib*.so* $out/lib
    chmod -R u+w $out/lib
    find $out/lib -type f -exec patchelf --remove-rpath {} +
  '';
in
mkShell {
  packages = [
    # nixpkgs' default Rust is 1.99; the code is built and tested with 1.100.
    rustPackages_1_100.rustc rustPackages_1_100.cargo
    python3 zig ninja pkg-config glslang wayland-scanner git patch
    xorriso curl openssh
    qemu_kvm # for installing guests; the one that runs them is built
  ];
  buildInputs = [
    glib pixman gtk3 libepoxy libslirp virglrenderer libgbm libdrm zlib zstd libseccomp # QEMU
    wayland wayland-protocols libGL vulkan-loader vulkan-headers # test tools
    libxcb libxkbcommon # manager
  ];
  # It warns without -O, and `desklab test` compiles with -Werror and without -O.
  hardeningDisable = [ "fortify" ];

  # Builds go in build/nix, next to those of a plain Ubuntu shell.
  DESKLAB_BUILD_TAG = "nix";
  DESKLAB_OVMF = linkFarm "desklab-ovmf" {
    "OVMF_CODE_4M.fd" = "${OVMF.fd}/FV/OVMF_CODE.fd";
    "OVMF_VARS_4M.fd" = "${OVMF.fd}/FV/OVMF_VARS.fd";
  };
  DESKLAB_WAYLAND_PROTOCOLS = "${wayland-protocols}/share/wayland-protocols";
  DESKLAB_PIP_WHEELS = symlinkJoin {
    name = "desklab-pip-wheels";
    paths = with python3.pkgs; [ pip.dist setuptools.dist ];
  };

  # For what runs inside guests. Nix's gcc makes programs that start only where /nix/store is;
  # zig makes them for any distribution with this glibc or a newer one. The libraries it links
  # to are Nix's and want a newer glibc, which is no concern of the result.
  DESKLAB_GUEST_CC = "zig cc -target x86_64-linux-gnu.2.34 -Wl,--allow-shlib-undefined";

  # Where programs for the host find what they load when they start; scripts/build.sh adds the
  # copy of NVIDIA's libraries in build/exp4/nvidia-stage. The old kind of rpath, because only
  # that also counts for the libraries' own libraries.
  DESKLAB_HOST_LDFLAGS = "--disable-new-dtags -rpath "
    + lib.makeLibraryPath [ loaders wayland libxkbcommon libxcb libx11 libxext ];

  shellHook = ''
    # Nix sets it to 1980 for its own builds; files we make would get that date.
    unset SOURCE_DATE_EPOCH
    # Nix sets it to its own packages, which hides the default if it was unset. The host's
    # graphics driver is registered in /usr/share.
    case :$XDG_DATA_DIRS: in
      *:/usr/share:*) ;;
      *) export XDG_DATA_DIRS=$XDG_DATA_DIRS:/usr/local/share:/usr/share ;;
    esac
  '';
}
