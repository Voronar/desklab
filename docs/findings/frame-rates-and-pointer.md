# Frame rates and the pointer

## desklab 0.1, milestone 6: half rate on GNOME (2026-12-23) - cause found
- **Cause: egl-wayland2.** It starts a program's next frame only when the last one is reported as shown. A real display reports that at the vblank; here it comes some ms later, and the program misses the next refresh. Same guest and boot, only the library changed (`wlsync` fullscreen, ITER=400, private screen, 3 runs each): 71, 47 and 46 fps with egl-wayland2 1.0.1; 120.0, 120.0 and 120.0 with egl-wayland 1.1.21.
- **Worked around:** the guest tools don't register egl-wayland2 when egl-wayland is there, and the NixOS module leaves it out. A program that waits for presentation feedback by itself can still be slowed down.
- **Ruled out on the way:** GPU clocks (half rate at 1605 MHz, full rate at 210 MHz, also with a trivial client), and Mutter's own deadlines (its log shows it waking up with nothing new to draw).
- With the change, on the private screen: Pop 120.0 fps, NixOS 119.8, GNOME 118.3-119.5. The real screen agrees, see below.
- **COSMIC at 120 Hz: fixed** (patch 0014). The virtual output offered 60 Hz modes, though the host paces every mode alike, and COSMIC went back to one it had saved. Every size now has the host's refresh only.

## desklab 0.1, milestone 6: rates on the real screen (2026-12-24)
Scratch copies, 1920x1080 window on the 120 Hz desktop, `wlsync` fullscreen for 6 s, two runs each (KDE four; its last two in the resized window, 1280x720). "To screen" is from the viewer receiving a frame to the host showing it (median).

| Guest | fps | late per 1000 | to screen |
|---|---|---|---|
| Pop | 120.0, 119.8 | 0, 1.5 | 19-22 ms |
| NixOS | 119.8, 119.8 | 1.5, 1.5 | 17 ms |
| GNOME | 118.0, 118.2 | 15, 15 | 21-22 ms |
| KDE | 98.0, 112.3, 108.8, 102.2 | 225, 58, 82, 166 | 9-13 ms |
| KDE, `kms_vblank_us=3500` | 115.1, 117.4, 117.5, 118.9 | 38, 21, 18, 9 | 13-16 ms |

- **KDE:** most of its late frames leave the guest late already. A longer vertical blank (set at boot; KWin doesn't take it over later) was better in every run here, but not on the private screen (104.3 and 114.4 fps), whose monitor has no fixed refresh. To become the default once the other guests are checked with it.
- **Open:** a frame waits about two refreshes in the host before it is shown. Not looked into.
- **The viewer's window can be resized** (`viewer/src/window.rs`): the host's compositor scales the picture. Tests on the desktop open in the right half: Wayland has no way to ask for a position and GNOME centres new windows, so an invisible, click-through strip of the same width stands to the left of the picture. A scaled window may give slightly different frame times than the table above.
- **Calmer test colours:** `wlsync` and `gbmprobe` count frames in small steps of a dark blue (12 bits) instead of sweeping red to magenta. `dlp-check` still finds stale frames: 10 of 10 shown on purpose.

## desklab 0.1, milestone 6: the host draws the pointer (2026-12-24)
- **How:** a cursor plane in the driver (patch 0015), whose image goes to the viewer, which gives it to the host's compositor. The pointer moves with the host's own and needs no guest frame: 754 moves on GNOME made 6 new frames.
- **The hotspot** isn't in what compositors send (Mutter never asks for the hotspot property, and offering it hides the plane from Mutter). The viewer knows where it sent the pointer and where the guest put the image; once both are still for 60 ms, the difference is the hotspot. It is remembered per image, so a new shape can sit a few pixels off until the pointer first rests.
- **Used by all four desktops** on the private screen: COSMIC, Hyprland, GNOME and KDE. KDE needed one more thing: NVIDIA can't render to linear buffers, so KWin passes a dumb buffer through a dma-buf, and our import refused what wasn't host memory.
- **Hyprland** still draws a frame for nearly every pointer move (728 frames in the same test). Not looked into.
- **`kms_vblank_us=3500` is the default now.** Private screen, two runs each: Pop 120.0 and 119.8 fps, NixOS 119.7 and 120.0, GNOME 118.5 and 119.5, all as before. KDE 104.5 and 99.6 there; its gain shows on the real screen only (table above).
- `kms_lead_us` (flip times ahead of the host's vblank) made no reliable difference and is gone.
- **KDE is slower with it, cause not found.** Real screen, 4 runs each, a reboot between settings: 105.2-114.4 fps with the pointer plane, 114.8-119.3 without (`kms_cursor=0`). Private screen: 90-102 (6 runs) against 97-120 (8 runs). To turn the plane off in a guest: `virtio_gpu_nv.kms_cursor=0` on its kernel command line.
  - Not our driver's pointer code: with the pointer hidden it takes under 1 us per frame, and KDE is as slow.
  - KWin's direct display of a fullscreen program's buffers: inconclusive. With `KWIN_DRM_NO_DIRECT_SCANOUT=1` KDE wasn't faster (84-94 fps against 95-108), but it wasn't confirmed that KWin got the variable.
- **Full tests with all of this:** no failures on scratch copies of the four guests (177-217 s), with the new `pointer` check.
- **Installed on the real guests:** all four boot with the new driver and pass the full tests on throwaway copies (175-218 s).
