# Findings

Results, measurements and causes, by topic. Inside each file the notes are in the order they were made, so a later one can overrule an earlier one. "Exp" numbers are from [the experiment plan](../plans/2026-12-20-vm-first-feasibility-experiments.md), milestones from [the 0.1 plan](../plans/2026-12-23-desklab-0.1.md).

| File | What it settles |
|---|---|
| [GPU in a guest](gpu-in-a-guest.md) | A guest renders on the RTX 4070 with NVIDIA's own libraries through virtio-nvgpu. The test computer, what the source audit found, the first run. NVIDIA's libraries from its installer; what differs between releases. |
| [Standard virtio-gpu](standard-virtio-gpu.md) | Why not VirGL or Venus: below 60 fps here, and Venus draws many windows wrong. |
| [Frames to the host](frames-to-the-host.md) | A guest's buffer reaches a host window as a dma-buf, without copies, on QEMU too. |
| [Virtual display](virtual-display.md) | The guest module's display output. Fences stopped Chrome's flicker; flips follow the host's refresh. |
| [COSMIC on Pop](cosmic-on-pop.md) | The stock install works, with pixel-exact frames. |
| [Hyprland, niri, shells](hyprland-niri-shells.md) | Both run on NixOS, with the Noctalia and Dux shells. The Arch measurements, kept for comparison. |
| [Fedora](fedora.md) | GNOME and KDE, kernel updates, and the guest tools disk. |
| [Frame rates and pointer](frame-rates-and-pointer.md) | Half rate came from egl-wayland2; about 118-120 fps on the real screen, KDE less. The host draws the pointer. |
| [Robustness](robustness.md) | Resets and buffer reuse are fixed. **Open:** the host's GPU going to sleep can stop a guest; a fix is written, not tested. |
| [Tools and manager](tools-and-manager.md) | Build and start times, the manager and the viewer's bar, the command on the service, the packages. |

New notes go into the file of their topic, dated. A result that changes the short version above changes it here too.
