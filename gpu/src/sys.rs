//! Processes, locks and logs.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Its own session, so that a Ctrl+C in our terminal doesn't reach it. Asking twice does no harm.
pub fn detached(cmd: &mut Command) -> &mut Command {
    unsafe {
        cmd.pre_exec(|| if libc::setsid() < 0 && libc::getsid(0) != libc::getpid() { Err(std::io::Error::last_os_error()) } else { Ok(()) })
    }
}

/// Holds a lock file until dropped.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);
pub fn lock(path: &Path) -> std::io::Result<Lock> { flock(own(path)?, libc::LOCK_EX) }
/// Fails when another process holds it.
pub fn try_lock(path: &Path) -> std::io::Result<Lock> { flock(own(path)?, libc::LOCK_EX | libc::LOCK_NB) }
/// On a file that is there, together with others; `unused` is false meanwhile.
pub fn hold(path: &Path) -> std::io::Result<Lock> { flock(File::open(path)?, libc::LOCK_SH) }
pub fn unused(path: &Path) -> bool { File::open(path).and_then(|f| flock(f, libc::LOCK_EX | libc::LOCK_NB)).is_ok() }

fn own(path: &Path) -> std::io::Result<File> { File::options().create(true).append(true).open(path) }
fn flock(f: File, how: i32) -> std::io::Result<Lock> {
    if unsafe { libc::flock(f.as_raw_fd(), how) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Lock(f))
}

/// The end of a file, at most `max` bytes; empty if it can't be read.
pub fn tail(path: &Path, max: u64) -> Vec<u8> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(max)))?;
        let mut v = vec![];
        f.take(max).read_to_end(&mut v)?;
        Ok(v)
    };
    read().unwrap_or_default()
}
