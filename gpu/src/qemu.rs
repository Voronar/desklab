//! QEMU's options for a guest with the GPU. It has to be our QEMU (files.rs), until upstream has
//! the patches in patches/qemu.
//!
//! The order of devices on the command line decides their places on the guest's PCI bus, so keep
//! it from one start to the next.
use crate::backend::Sockets;
use std::path::Path;

/// How the guest finds its tools (guest-tools/install).
pub const SERIAL: &str = "desklab-tools";

/// To add to `-machine`: the memory of `memory`.
pub const MACHINE: &str = "memory-backend=nvgpu-mem";
/// To add to `-accel kvm`: on Intel, the guest's say in how GPU memory is cached.
pub const ACCEL: &str = "honor-guest-pat=on";

/// A value in one of QEMU's comma-separated options.
pub fn option(value: &str) -> String { value.replace(',', ",,") }

fn args<const N: usize>(a: [String; N]) -> Vec<String> { a.into() }

/// The guest's memory, as much as `-m` says, shared with the backend.
pub fn memory(mib: u32) -> Vec<String> {
    args(["-object".into(), format!("memory-backend-memfd,id=nvgpu-mem,size={mib}M,share=on")])
}

/// The GPU, which is the guest's only display: no other display adapter, or its desktop may take that one.
pub fn gpu(sockets: &Sockets) -> Vec<String> {
    args(["-chardev".into(), format!("socket,id=nvgpu,path={}", option(&sockets.gpu.display().to_string())),
          "-device".into(), "vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024,chardev=nvgpu".into()])
}

/// The guest tools disk, as a CD. The guest looks for it by its serial number.
pub fn disk(path: &Path) -> Vec<String> {
    args(["-drive".into(), format!("if=none,id=nvgpu-tools,file={},format=raw,media=cdrom,readonly=on", option(&path.display().to_string())),
          "-device".into(), format!("ide-cd,drive=nvgpu-tools,serial={SERIAL}")])
}
