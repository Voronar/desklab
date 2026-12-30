//! The host's NVIDIA GPU for a QEMU guest, for any program that runs virtual machines. Knows
//! nothing of desklab's own VMs: desklab-service is one user of this library, and others use the
//! `desklab-gpu` command (src/main.rs), which has all of it as JSON. docs/gpu.md describes both.
//!
//! In the order a VM manager needs them: `driver` says whether it can work, `disk` makes the disk
//! with what the guest has to have, `backend` starts the program that serves the GPU, `qemu` has
//! QEMU's options for it, and `status` tells how the guest is doing.
pub mod backend;
pub mod disk;
pub mod driver;
pub mod files;
pub mod qemu;
pub mod status;
pub mod sys;
