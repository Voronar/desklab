desklab guest tools

They let this virtual machine use the computer's NVIDIA GPU. To install them, open a terminal
in this folder and run:

    sudo bash install

It needs an internet connection, for the compiler and the kernel's headers. Then shut down, and
start the virtual machine without --safe. Later NVIDIA driver updates on the computer need
nothing in here: this disk changes with them.
