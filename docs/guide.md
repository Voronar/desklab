# Using desklab

desklab runs Linux desktops in virtual machines that draw with your NVIDIA GPU, while your own desktop goes on using it. This guide is for using it; [setup](setup.md) is for building it from the repository.

## What you need
- An NVIDIA GPU with the driver's **open kernel modules**, version 535.129.03 or newer. Tested: 595.112.07. With other versions desklab says that they are untested and tries.
- Linux 7.0 or newer on x86-64, a Wayland desktop, 16 GiB of memory or more.
- The internet at the first start: NVIDIA's libraries for the guests (400-550 MB) come from NVIDIA, for exactly your driver's version. A new driver version means another download.

`desklab host` says whether this computer can run VMs, and why not.

## A new virtual machine
Open **desklab** from the menu (or run `desklab-manager`) and choose **New virtual machine**. It asks for a name, the installer of a Linux system (an ISO file) and sizes, then leads through three steps:
1. **System.** The VM starts in safe mode, in a plain window without acceleration. Install as on any computer and let the installer restart. Leave the disk unencrypted: with acceleration there is no picture before the guest tools' module is loaded, so you would probably not see the question for the password.
2. **Guest tools.** In the new system, open the disk DESKLAB in the file manager, open a terminal in that folder and run `sudo bash install`. It takes a minute or two and needs the internet.
3. **Graphics card.** The manager shuts the VM down and starts it with acceleration. If no picture comes, it leads back to step 2.

You say when a step is done. The manager can be closed at any time: VMs go on without it, and it remembers the step.

It works with Fedora, Ubuntu and Pop!_OS. For NixOS, see the README on the disk DESKLAB. Other systems stay in safe mode.

The same with the command:
```
desklab create work --iso ~/Downloads/Fedora.iso --memory 8 --cpus 8
desklab up --safe work          # install, then shut it down
desklab up --safe work          # in it: sudo bash install, from the disk DESKLAB
desklab up work                 # with acceleration, from now on
desklab set work --ready --iso none
```

## Every day
| | Manager | Command |
|---|---|---|
| Start, shut down | the buttons | `desklab up work`, `desklab down work` |
| Without acceleration, for repairs | Start ▾ > safe mode | `desklab up --safe work` |
| Try something and throw it away | Start ▾ > temporary copy | `desklab up --temporary work` |
| Open the window again | Open window | `desklab view work` |
| Cut the power | Shut down ▾ | `desklab down --force work` |
| Save the disk's state, go back to it | More | `desklab checkpoint work`, `desklab reset work` |
| Sizes, installer | More > Settings | `desklab set work --memory 12` |
| Picture of its screen | | `desklab shot work` |
| Why did it fail? | shown in red, with buttons | `desklab logs work backend` |
| Delete it | More | `desklab delete work` |

- One VM runs at a time.
- There is one saved state per VM; a new one replaces it.
- Changed settings apply at the VM's next start. The name and the disk's size can't be changed.
- **SSH** is off. `desklab set work --ssh-port 2210` makes the VM's SSH server answer on that port of this computer only; then `desklab ssh work`.

## The window
- **Size:** pull its edges and corners (just outside the window), tile it or maximize it. The picture is scaled and keeps its shape.
- **Closing it leaves the VM running.** To end the VM, use Machine > Shut down.
- **Machine:** shut down, reset, cut the power. The last two need a second click.
- **View:** full screen, and the picture's actual size. In full screen, rest the pointer at the middle of the top edge to get the bar.
- **Keys:** who gets Super, Alt+Tab and the like, and combinations that your desktop would take for itself.
- **Right Ctrl:** a tap on it alone switches who gets the shortcuts. Right Ctrl + F is full screen, there and back.

**Keep the screen on and unlocked while a VM runs.** When the GPU goes to sleep, a VM can stop for good; a fix is built but not tested yet.

## Updates
- **Your NVIDIA driver:** restart the computer, then start the VM. desklab gets the new libraries, and the guest uses them from that start on. Between the update and the restart, VMs still work, but the manager can't start; use the command.
- **desklab:** running VMs go on. A newer version can bring a newer kernel module; Fedora, Ubuntu and Pop build it by themselves in the background and use it from their next start.
- **The guest's kernel:** the module is rebuilt with it. On Fedora the old kernel stays the default if that fails.

## When there is no picture
desklab says what it knows: the message in the manager, or what `desklab up` prints.

| It says | Do |
|---|---|
| the guest tools have not connected | `desklab up --safe`, then install them from the disk DESKLAB |
| libraries of another NVIDIA version | the same; it repairs the installation |
| guest tools older or newer than desklab | wait two minutes, shut it down, start it again |
| the driver is too old, or has the closed modules | install a newer driver, or the open modules; safe mode works meanwhile |

`desklab logs <name> serial` has the guest's own messages, `backend`, `qemu`, `viewer` and `supervisor` are desklab's.

## Where things are
Installed: settings in `~/.config/desklab`, disks in `~/.local/share/desklab`, logs in `~/.local/state/desklab`, NVIDIA's libraries and other things that are made again in `~/.cache/desklab`. In the repository, all of it is in `build/`.
