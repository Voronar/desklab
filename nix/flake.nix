{
  description = "desklab: NixOS desktop lab guest (Exp 7), one configuration per desktop";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  # This directory is copied to the guest's /etc/nixos by scripts/nixos-deploy.sh,
  # which adds two things that aren't in it here: authorized_keys (build/ssh) and
  # driver/ (the patched upstream/virtio-nvgpu/driver).
  outputs = { self, nixpkgs }:
    let
      guest = modules: nixpkgs.lib.nixosSystem {
        system = "x86_64-linux";
        modules = [ ./base.nix ] ++ modules;
      };
      desktop = module: guest [ ./guest-tools.nix ./session.nix module ];
    in
    {
      nixosConfigurations = {
        # Plain virtio-vga, text console: installs and recovery.
        base = guest [ ];
        # The NVIDIA path (desklab up), still a text console.
        nvgpu = guest [ ./guest-tools.nix ];

        # Desktops.
        hyprland = desktop ./desktops/hyprland.nix;
        hyprland-dux = desktop ./desktops/hyprland-dux.nix;
        hyprland-noctalia = desktop ./desktops/hyprland-noctalia.nix;
        niri = desktop ./desktops/niri.nix;
        niri-noctalia = desktop ./desktops/niri-noctalia.nix;
      };
    };
}
