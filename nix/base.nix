# What every desklab guest shares: disk, boot, network, SSH and the user.
{ pkgs, modulesPath, ... }:
{
  imports = [ (modulesPath + "/profiles/qemu-guest.nix") ];

  # Labels are set by scripts/nixos-install-guest.sh.
  fileSystems."/" = { device = "/dev/disk/by-label/nixos"; fsType = "ext4"; };
  fileSystems."/boot" = {
    device = "/dev/disk/by-label/ESP";
    fsType = "vfat";
    options = [ "umask=0077" ];
  };

  boot.loader.systemd-boot = { enable = true; configurationLimit = 10; };
  boot.loader.efi.canTouchEfiVariables = true;
  boot.loader.timeout = 1;
  # virtio_gpu_nv has only been built on 7.2 and 7.3, so not the default LTS kernel.
  boot.kernelPackages = pkgs.linuxPackages_latest;
  boot.kernelParams = [ "console=ttyS0" "console=tty0" ];

  networking.hostName = "desklab-nixos";
  networking.useNetworkd = true;
  time.timeZone = "UTC";
  i18n.defaultLocale = "en_US.UTF-8";

  services.openssh = {
    enable = true;
    settings.PasswordAuthentication = false;
  };
  users.users.user = {
    isNormalUser = true;
    extraGroups = [ "wheel" "video" "render" "input" ];
    initialPassword = "user"; # console only, SSH takes keys
    openssh.authorizedKeys.keyFiles = [ ./authorized_keys ];
  };
  security.sudo.wheelNeedsPassword = false;

  nix.settings.experimental-features = [ "nix-command" "flakes" ];
  environment.systemPackages = with pkgs; [ git vim pciutils ];

  system.stateVersion = "26.11";
}
