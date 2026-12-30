{
  description = "desklab: virtual machines whose desktops use this computer's NVIDIA GPU";

  # The revision is the one nix/flake.lock pins for the NixOS guests; update both together.
  # nix/ has a flake of its own because it is copied into guests.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs = { self, nixpkgs }:
    let pkgs = nixpkgs.legacyPackages.x86_64-linux; in {
      # `nix run` starts the manager, `nix run .#desklab -- up <name>` the command;
      # `nix run .#gpu -- check` the GPU part for other VM managers.
      packages.x86_64-linux = rec {
        default = pkgs.callPackage ./nix/packages.nix { };
        inherit (default.passthru) gpu machine backend module service viewer manager frame;
      };
      apps.x86_64-linux.desklab = { type = "app"; program = "${self.packages.x86_64-linux.default}/bin/desklab"; };
      devShells.x86_64-linux.default = pkgs.callPackage ./nix/dev/shell.nix { };
    };
}
