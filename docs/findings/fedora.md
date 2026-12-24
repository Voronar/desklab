# Fedora with GNOME and KDE, and the guest tools disk

## Fedora 45 GNOME, first run of Mutter as a guest (2026-12-23)
- **Install:** `scripts/fedora-install.sh gnome`, from the unmodified network installer. It reads its answers (`scripts/fedora.ks`) from a second disk labelled `OEMDRV`. About 7 minutes, then 1-2 minutes for the guest tools. GNOME 51 came up on the NVIDIA path at 1920x1080@120 without changes to the driver; SELinux stays enforcing, no denials seen.
- Found on the way, now in the scripts: a text-mode install boots to a console unless told otherwise; installing `dkms` upgraded `libzstd` but not `zstd`, which then refuses to run and breaks `dracut`; files copied from `/tmp` need `restorecon`.
- The guest tools now do a trial build of the driver before changing anything, on every distro, and refuse an untested host driver without `FORCE=1`. A kernel update inside the guest has not been tried yet.
- Mutter logs "Couldn't find suitable cursor plane format" and draws the pointer into the frame (milestone 6).
- **An idle desktop showed nothing to a new viewer: fixed** (patch 0009). Frames were only sent when the guest drew one, and an idle GNOME draws none; the other desktops hid it with a blinking cursor or a clock with seconds. The backend now keeps the last frame and sends it after the viewer's HELLO.
- Mutter doesn't let programs take screenshots, so `desklab shot` saves a frame on the host there.
- **"no free hold slot" on Pop: fixed** (patch 0010). When a program exited while the viewer showed its buffer, the backend kept the later RELEASE to itself; the guest's display lost one of four slots and stalled 100 ms. Per 1000 flips on Pop: 15 watchdog stalls before, 0 after.
- **GNOME often runs at half rate** (`wlsync` fullscreen, ITER=400, windowed viewer): it settles at either about 120 or about 55-60 fps, and can switch by itself. With `kms_host_vblank=0` it ran at 85-120 fps, with our host-based flip times mostly at 55. Likely cause, not proven: the flip event names the right vblank but arrives so late in the refresh that Mutter plans for the one after. Milestone 6. (A KDE install was running at the same time, so the exact numbers are rough.)

## Fedora 45 KDE, first run of KWin as a guest (2026-12-23)
- `scripts/fedora-install.sh kde` from an empty disk to a ready guest in one command. Plasma 6.8 came up at 1920x1080@120 at the first start.
- The first-run setup (`plasma-setup`) had to be skipped with `/etc/plasma-setup-done`; the login manager is `plasmalogin`, not SDDM.
- **Half rate, as on GNOME:** 150-154 frames after each viewer restart, where 300 would be the full rate.

## Fedora kernel update, and what it showed (2026-12-23)
- Tested on throwaway copies, `dnf upgrade 'kernel*'` from 7.2.11 to 7.3.10, about 1 minute:
  - normal (GNOME): DKMS built our module for the new kernel, the guest rebooted into it on the NVIDIA path, frames correct;
  - with our driver's source broken on purpose (KDE): the build failed, `/etc/kernel/install.d/99-zz-desklab.install` kept 7.2.11 as the default, and the guest rebooted into it with a working desktop.
- The first Fedora disks had pulled in half of kernel 7.3.10 through `kernel-devel`. The guest tools now install `kernel-devel-matched` for the running kernel, and a fresh install has one kernel.
- **After a guest reboot the desktop offered only 60 Hz** (patch 0011). The viewer says its refresh once, when it connects; the backend now remembers it and repeats it when the guest's driver asks for the host's proc files, which it does once per start. (A first version hung it on the relay thread's start; that thread outlives a guest reboot.) The reboot check had missed it, and now compares the mode before and after.
- **A reinstalled guest refused SSH:** the old install's host key was still in `build/run/<guest>/known_hosts`. The install scripts now remove it, and the old UEFI settings.

## Guest tools disk, Fedora 45 (2026-12-24)

- **First install** in safe mode on a stock GNOME: the desktop mounts the CD by itself, `sudo bash install` takes about 60 s. A KDE guest with the older tools (over SSH) moved to the disk the same way.
- **The libraries run straight from the ISO**, mounted with `context=system_u:object_r:lib_t:s0`: no SELinux denials. The boot service takes 1.9 s with a new disk (`ldconfig`) and 0.04 s otherwise.
- **A disk with other module source:** the guest starts in the usual 12 s with the old module, builds the new one in the background (about 48 s) and loads it at the next start (checked by build ID). A real driver change is not tried.
- `dracut` has no command-line option for its syslog level; it writes about 7000 lines to the guest's journal at each module update.
- **Shutdown of Fedora GNOME:** 2-3 s with the virtual power button, usually 22-25 s with `systemctl poweroff` over SSH, and once 55 s right after the install. Cause not looked into.
