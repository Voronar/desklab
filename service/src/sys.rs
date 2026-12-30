//! Processes, locks, QEMU's control connection and the like.
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A process, named so that a reused pid isn't mistaken for it: pid and kernel start time.
pub type Proc = (i32, u64);

/// Kernel start time of a live process; none if it is gone or a zombie.
pub fn start_time(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    if matches!(*fields.first()?, "Z" | "X") { None } else { fields.get(19)?.parse().ok() }
}

pub fn alive(p: Proc) -> bool { start_time(p.0) == Some(p.1) }

pub fn signal(p: Proc, sig: i32) {
    if alive(p) {
        unsafe { libc::kill(p.0, sig) };
    }
}

/// Ends a process: `sig`, then SIGKILL when that takes longer than `patience`. If it is our
/// child, someone has to wait for it meanwhile.
pub fn end(p: Proc, sig: i32, patience: Duration) {
    signal(p, sig);
    if !wait(patience, || !alive(p)) {
        signal(p, libc::SIGKILL);
        wait(Duration::from_secs(5), || !alive(p));
    }
}

/// Whether `done` came true within `patience`.
pub fn wait(patience: Duration, mut done: impl FnMut() -> bool) -> bool {
    let t0 = Instant::now();
    loop {
        if done() { return true; }
        if t0.elapsed() > patience { return false; }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn memory_mib() -> u64 {
    let read = || std::fs::read_to_string("/proc/meminfo").ok()?.lines().next()?.split_whitespace().nth(1)?.parse::<u64>().ok();
    read().unwrap_or(0) / 1024
}

pub fn cpus() -> u32 { std::thread::available_parallelism().map_or(1, |n| n.get() as u32) }

/// Its own session, so that a Ctrl+C in our terminal doesn't reach it.
pub fn detached(cmd: &mut Command) -> &mut Command {
    unsafe { cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) }
}

/// Holds a lock file until dropped.
pub struct Lock(#[allow(dead_code)] File);
pub fn lock(path: &Path) -> std::io::Result<Lock> { flock(path, libc::LOCK_EX) }
/// Fails when another process holds it.
pub fn try_lock(path: &Path) -> std::io::Result<Lock> { flock(path, libc::LOCK_EX | libc::LOCK_NB) }
fn flock(path: &Path, how: i32) -> std::io::Result<Lock> {
    let f = File::options().create(true).append(true).open(path)?;
    if unsafe { libc::flock(f.as_raw_fd(), how) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Lock(f))
}

/// One command to QEMU. It serves one client at a time, so the connection is not kept.
pub fn qmp(socket: &Path, command: &str, args: Value) -> std::io::Result<()> {
    let bad = |m: String| std::io::Error::other(m);
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut lines = BufReader::new(s.try_clone()?).lines();
    lines.next().transpose()?; // its greeting
    for (c, args) in [("qmp_capabilities", json!({})), (command, args)] {
        s.write_all(format!("{}\n", json!({"execute": c, "arguments": args})).as_bytes())?;
        loop {
            let line = lines.next().ok_or_else(|| bad("QEMU closed the connection".into()))??;
            let v: Value = serde_json::from_str(&line)?;
            if let Some(e) = v.get("error") { return Err(bad(format!("QEMU: {c}: {}", e["desc"]))); }
            if v.get("return").is_some() { break; }
        }
    }
    Ok(())
}

/// Asks QEMU's agent in the guest to shut it down. Fails within 2 s when none answers: not
/// installed, or not started yet.
pub fn agent_shutdown(socket: &Path) -> std::io::Result<()> {
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    // The channel may hold answers to someone before us; ours is the one with our number.
    let id = std::process::id();
    s.write_all(format!("{}\n", json!({"execute": "guest-sync", "arguments": {"id": id}})).as_bytes())?;
    let mut lines = BufReader::new(s.try_clone()?).lines();
    loop {
        let line = lines.next().ok_or(std::io::ErrorKind::UnexpectedEof)??;
        if serde_json::from_str::<Value>(&line).is_ok_and(|v| v["return"] == id) { break; }
    }
    // It answers only when it can't.
    s.write_all(b"{\"execute\": \"guest-shutdown\"}\n")?;
    match lines.next() {
        Some(Ok(line)) if line.contains("\"error\"") => Err(std::io::Error::other(line)),
        _ => Ok(()),
    }
}

/// Local time for file names, as strftime does.
pub fn local_time(format: &str) -> String {
    let f = std::ffi::CString::new(format).unwrap();
    let mut buf = [0u8; 64];
    let n = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        libc::strftime(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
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

/// Size of a qcow2 image as the guest sees it, and the image it builds on.
pub fn qcow2(path: &Path) -> Option<(u64, Option<PathBuf>)> {
    let mut f = File::open(path).ok()?;
    let mut h = [0u8; 32];
    f.read_exact(&mut h).ok()?;
    if &h[..4] != b"QFI\xfb" { return None; }
    let at = u64::from_be_bytes(h[8..16].try_into().unwrap());
    let len = u32::from_be_bytes(h[16..20].try_into().unwrap()) as usize;
    let size = u64::from_be_bytes(h[24..32].try_into().unwrap());
    if at == 0 || len == 0 || len > 1023 { return Some((size, None)); }
    let mut name = vec![0; len];
    f.seek(SeekFrom::Start(at)).ok()?;
    f.read_exact(&mut name).ok()?;
    let name = String::from_utf8(name).ok()?;
    Some((size, Some(path.parent()?.join(name)))) // join keeps an absolute one
}

/// An 8-bit P6 image as PNG.
pub fn ppm_to_png(ppm: &[u8]) -> Option<Vec<u8>> {
    let mut parts = ppm.splitn(4, |b| *b == b'\n');
    let (kind, size, _, pixels) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let (w, h) = std::str::from_utf8(size).ok()?.split_once(' ')?;
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    if kind != b"P6" || pixels.len() != w as usize * h as usize * 3 { return None; }
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    e.write_header().ok()?.write_image_data(pixels).ok()?;
    Some(out)
}

/// For the file system a folder is on, or will be.
pub fn free_gib(dir: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let dir = dir.ancestors().find(|d| d.exists()).unwrap_or(dir);
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return 0 };
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut s) != 0 { return 0; }
        (s.f_bavail as u64 * s.f_frsize as u64) >> 30
    }
}

/// A copy to write to. The original may be read-only, as everything in the Nix store is.
pub fn copy_writable(from: &Path, to: &Path) -> std::io::Result<()> {
    let new = to.with_extension("new");
    let _ = std::fs::remove_file(&new);
    std::fs::copy(from, &new)?;
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(new, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_a_read_only_file_is_writable() {
        let dir = std::env::temp_dir().join(format!("desklab-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("a.fd"), dir.join("b.fd"));
        std::fs::write(&from, "x").unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o444)).unwrap();
        for _ in 0..2 { copy_writable(&from, &to).unwrap(); }
        let ok = std::fs::write(&to, "y").is_ok();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(ok);
    }
}
