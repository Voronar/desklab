//! The program that serves the GPU to one VM (vhost-user-nvgpu, from upstream/virtio-nvgpu). It
//! ends by itself when that VM's QEMU does.
use crate::files::Files;
use crate::{status, sys};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where QEMU and the viewer reach it. They appear when it is ready.
#[derive(Clone, Debug)]
pub struct Sockets { pub gpu: PathBuf, pub present: PathBuf }

impl Sockets {
    pub fn in_folder(dir: &Path) -> Sockets { Sockets { gpu: dir.join("nvgpu.sock"), present: dir.join("present.sock") } }
    pub fn ready(&self) -> bool { self.gpu.exists() && self.present.exists() }
}

/// What a guest may do with the GPU: graphics, video, utility, compute.
pub const CAPS: &str = "graphics,video,utility";

/// The command that starts it, in a session of its own, and what it will tell about its guest.
/// Drop the command once it is started, or the reports never end.
pub fn command(files: &Files, sockets: &Sockets, caps: &str, vram_mib: u32) -> io::Result<(Command, status::Lines)> {
    let mut p = [0; 2];
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } < 0 { return Err(io::Error::last_os_error()); }
    let (ours, its) = unsafe { (File::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    let mut c = Command::new(&files.backend);
    c.arg("--socket").arg(&sockets.gpu).arg("--present-socket").arg(&sockets.present)
        .args(["--status-fd", &its.as_raw_fd().to_string(), "--caps", caps, "--vram-limit-mib", &vram_mib.to_string()])
        .env("RUST_LOG", std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()));
    // Only this program inherits it: whatever another thread starts meanwhile doesn't.
    unsafe { c.pre_exec(move || if libc::fcntl(its.as_raw_fd(), libc::F_SETFD, 0) < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }) };
    sys::detached(&mut c);
    Ok((c, status::Lines::new(ours)))
}
