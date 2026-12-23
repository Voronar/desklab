#!/usr/bin/env bash
# Live-ISO side of scripts/arch-install.sh; runs as root, PUBKEY = the SSH key to allow.
set -euo pipefail
disk=/dev/vda
log() { echo "[$(date +%T)] arch-install: $*"; }
[ -d /run/archiso ] || { echo "not the Arch live ISO" >&2; exit 1; }
if [ "$(lsblk -nro NAME $disk | wc -l)" != 1 ]; then echo "$disk has partitions, refusing" >&2; exit 1; fi

sfdisk -q $disk <<E
label: gpt
size=1GiB, type=U
type=L
E
udevadm settle
mkfs.fat -F32 ${disk}1 >/dev/null; mkfs.ext4 -q ${disk}2
mount ${disk}2 /mnt; mount -m -o umask=0077 ${disk}1 /mnt/boot
sed -i 's/^#\?ParallelDownloads.*/ParallelDownloads = 10/' /etc/pacman.conf

log "base system"
pacstrap -K /mnt base linux linux-headers dkms gcc make openssh sudo > /root/base.log 2>&1 || { tail -20 /root/base.log; exit 1; }
sed -i 's/^#\?ParallelDownloads.*/ParallelDownloads = 10/' /mnt/etc/pacman.conf
kver=$(ls /mnt/usr/lib/modules | head -1)

log "driver build test for $kver, and desktop packages"
cp -r /root/nvsrc /mnt/root/nvsrc
( if arch-chroot /mnt make -j4 -C /usr/lib/modules/$kver/build M=/root/nvsrc CONFIG_VIRTIO_GPU_NV=m modules \
    > /root/driver.log 2>&1 < /dev/null; then log "DRIVER BUILD OK"; else log "DRIVER BUILD FAILED"; grep -E 'error|Error' /root/driver.log | head -40; fi ) &
arch-chroot /mnt pacman -S --noconfirm --needed hyprland xdg-desktop-portal-hyprland waybar wofi kitty \
  mesa egl-wayland libglvnd vulkan-icd-loader vulkan-tools mesa-utils ttf-dejavu otf-font-awesome \
  polkit grim less vim > /root/desktop.log 2>&1 < /dev/null || { tail -20 /root/desktop.log; exit 1; }
wait

log "configure"
genfstab -U /mnt >> /mnt/etc/fstab
echo desklab-arch > /mnt/etc/hostname
echo 'LANG=en_US.UTF-8' > /mnt/etc/locale.conf
sed -i 's/^#en_US.UTF-8/en_US.UTF-8/' /mnt/etc/locale.gen
cat > /mnt/etc/systemd/network/20-wired.network <<E
[Match]
Name=en*
[Network]
DHCP=yes
E
ln -sf ../run/systemd/resolve/stub-resolv.conf /mnt/etc/resolv.conf
echo 'PasswordAuthentication no' > /mnt/etc/ssh/sshd_config.d/10-desklab.conf
echo 'user ALL=(ALL) NOPASSWD: ALL' > /mnt/etc/sudoers.d/90-desklab
chmod 440 /mnt/etc/sudoers.d/90-desklab
mkdir -p /mnt/etc/systemd/system/getty@tty1.service.d
cat > /mnt/etc/systemd/system/getty@tty1.service.d/autologin.conf <<'E'
[Service]
ExecStart=
ExecStart=-/usr/bin/agetty --noreset --noclear --autologin user - ${TERM}
E
cat > /root/chroot.sh <<'E'
set -euo pipefail
locale-gen >/dev/null
useradd -m -G wheel,video,input user
echo user:user | chpasswd
systemctl enable systemd-networkd systemd-resolved sshd systemd-timesyncd 2>/dev/null
bootctl install --quiet || bootctl install
E
cp /root/chroot.sh /mnt/root/chroot.sh
arch-chroot /mnt bash /root/chroot.sh < /dev/null
rm /mnt/root/chroot.sh
cat > /mnt/boot/loader/loader.conf <<E
default arch.conf
timeout 1
E
cat > /mnt/boot/loader/entries/arch.conf <<E
title Arch Linux
linux /vmlinuz-linux
initrd /initramfs-linux.img
options root=UUID=$(blkid -s UUID -o value ${disk}2) rw console=ttyS0 console=tty0
E
install -d -m 700 /mnt/home/user/.ssh
echo "$PUBKEY" > /mnt/home/user/.ssh/authorized_keys; chmod 600 /mnt/home/user/.ssh/authorized_keys
cat > /mnt/home/user/.bash_profile <<'E'
[[ -f ~/.bashrc ]] && . ~/.bashrc
# desklab: Hyprland on tty1 (not exec'd: a crash leaves a shell instead of a login loop)
if [ "$(tty)" = /dev/tty1 ] && [ ! -e ~/.no-hyprland ]; then
  start-hyprland > ~/hyprland.log 2>&1
fi
E
touch /mnt/home/user/.no-hyprland   # until the guest tools are in
arch-chroot /mnt chown -R user:user /home/user < /dev/null
sync
log "done"
