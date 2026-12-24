desklab guest tools

They let this virtual machine use the computer's NVIDIA GPU. To install them, open a terminal
in this folder and run:

    sudo bash install

This works on Fedora, and on Ubuntu and its relatives such as Pop!_OS. It needs an internet
connection, for the compiler and the kernel's headers. Then restart with acceleration: press
"The guest tools are installed" in the manager, or shut down and start the virtual machine
without safe mode. Later NVIDIA driver updates on the computer need nothing in here: this disk
changes with them.

NixOS: copy the folder "nixos" to /etc/nixos/desklab, add ./desklab/guest-tools.nix to the
imports of your configuration, and run nixos-rebuild boot.
