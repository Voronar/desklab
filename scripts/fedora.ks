# Kickstart for scripts/fedora-install.sh, which fills in the @...@ parts.
text
lang en_US.UTF-8
keyboard --xlayouts=us
timezone Etc/UTC --utc
network --bootproto=dhcp --hostname=@HOST@
url --metalink=https://mirrors.fedoraproject.org/metalink?repo=fedora-@REL@&arch=x86_64
# The release's own versions, so that every install is the same; update in the guest with dnf.

ignoredisk --only-use=vda
zerombr
clearpart --all --initlabel --drives=vda
autopart --type=btrfs
bootloader --timeout=1

rootpw --lock
user --name=user --password=user --plaintext --groups=wheel
sshkey --username=user "@KEY@"
services --enabled=sshd
firstboot --disable
poweroff

%packages
@^@ENV@
openssh-server
%end

%post --erroronfail
echo 'user ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/90-desklab
chmod 440 /etc/sudoers.d/90-desklab
# A text-mode install would boot to a console.
systemctl set-default graphical.target

if [ -f /etc/gdm/custom.conf ]; then
  sed -i 's/^\[daemon\]/[daemon]\nAutomaticLoginEnable=True\nAutomaticLogin=user/' /etc/gdm/custom.conf
  # The first-login tour is for a person setting up their own computer.
  install -d -o user -g user -m 700 /home/user/.config
  echo yes > /home/user/.config/gnome-initial-setup-done
  chown user:user /home/user/.config/gnome-initial-setup-done
  mkdir -p /etc/dconf/db/local.d
  cat > /etc/dconf/db/local.d/90-desklab <<'D'
[org/gnome/desktop/session]
idle-delay=uint32 0
[org/gnome/desktop/screensaver]
lock-enabled=false
[org/gnome/settings-daemon/plugins/power]
sleep-inactive-ac-type='nothing'
D
  dconf update
fi

if [ -f /usr/share/wayland-sessions/plasma.desktop ]; then
  # Fedora's KDE uses Plasma Login Manager; older installs SDDM. Same file format.
  for d in plasmalogin sddm; do
    mkdir -p /etc/$d.conf.d
    printf '[Autologin]\nUser=user\nSession=plasma\n' > /etc/$d.conf.d/90-desklab.conf
  done
  # Plasma's first-run setup is for a person setting up their own computer.
  touch /etc/plasma-setup-done
  mkdir -p /etc/xdg
  printf '[Daemon]\nAutolock=false\nLockOnResume=false\n' > /etc/xdg/kscreenlockerrc
  printf '[AC][Display]\nTurnOffDisplayWhenIdle=false\nDimDisplayWhenIdle=false\n[AC][SuspendAndShutdown]\nAutoSuspendAction=0\n' > /etc/xdg/powerdevilrc
fi
restorecon -R /etc/sudoers.d /home/user /etc/xdg /etc/dconf 2>/dev/null || true
echo "desklab: installed" > /dev/ttyS0
%end
