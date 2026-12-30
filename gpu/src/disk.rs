//! The guest tools disk: an ISO with NVIDIA's libraries of the host driver's version, the guest
//! module's source and their installer (guest-tools/). Made when something in it changed, and
//! attached to every VM as a CD.
use crate::files::Files;
use crate::{driver, sys};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What takes time here tells those who wait for it, and hears from them.
#[derive(Clone, Default)]
pub struct Progress { pub text: Arc<Mutex<Option<String>>>, pub cancel: Arc<AtomicBool> }

impl Progress {
    pub fn say(&self, text: impl Into<String>) { *self.text.lock().unwrap() = Some(text.into()); }
    pub fn cancelled(&self) -> bool { self.cancel.load(Relaxed) }
}

type Result<T> = std::result::Result<T, String>;

fn io(what: &Path) -> impl Fn(std::io::Error) -> String + '_ { move |e| format!("{}: {e}", what.display()) }

fn walk(top: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        if fs::symlink_metadata(&p)?.is_dir() { walk(top, &p, out)?; } else { out.push(p.strip_prefix(top).unwrap().into()); }
    }
    Ok(())
}

/// A disk that no one removes while this lives. After that a newer one may take its place, so don't
/// hand out the path alone: `export` makes a copy for that.
#[derive(Debug)]
pub struct Disk { pub path: PathBuf, _held: sys::Lock }

fn held(path: PathBuf) -> Result<Disk> {
    let _held = sys::hold(&path).map_err(io(&path))?;
    Ok(Disk { path, _held })
}

/// A tree's files, by path.
fn tree(top: &Path) -> Result<Vec<PathBuf>> {
    let mut v = vec![];
    walk(top, top, &mut v).map_err(io(top))?;
    v.sort();
    Ok(v)
}

/// Without what building the module there leaves behind.
fn sources(top: &Path) -> Result<Vec<PathBuf>> {
    let left_over = |p: &PathBuf| {
        let name = p.file_name().unwrap().to_string_lossy();
        [".o", ".ko", ".cmd"].iter().any(|e| name.ends_with(e)) || name.contains(".mod")
            || name == "Module.symvers" || name == "modules.order"
    };
    Ok(tree(top)?.into_iter().filter(|p| !left_over(p)).collect())
}

#[derive(Default)]
struct Id(Sha256);

impl Id {
    fn add(&mut self, part: &[u8]) {
        self.0.update((part.len() as u64).to_be_bytes());
        self.0.update(part);
    }
    fn tree(&mut self, top: &Path) -> Result<()> {
        for p in sources(top)? {
            self.add(p.as_os_str().as_encoded_bytes());
            self.add(&fs::read(top.join(&p)).map_err(io(&p))?);
        }
        Ok(())
    }
    fn end(self) -> String { self.0.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect() }
}

/// Names the module's source; a guest records it with the module it built.
pub fn module_id(files: &Files) -> Result<String> {
    let mut id = Id::default();
    id.tree(&files.module)?;
    Ok(id.end())
}

/// NVIDIA's libraries for a release, as scripts/nvidia-userspace.py lays them out.
pub fn libraries(files: &Files, version: &str) -> PathBuf { files.cache.join("nvidia").join(version) }

fn fetch(files: &Files, version: &str, to: &Path, progress: &Progress) -> Result<()> {
    progress.say(format!("getting NVIDIA's libraries {version}"));
    let dir = to.parent().unwrap();
    fs::create_dir_all(dir).map_err(io(dir))?;
    let log = dir.join("fetch.log");
    let out = fs::File::create(&log).map_err(io(&log))?;
    let mut child = sys::detached(Command::new("python3").arg("-I").arg(&files.userspace).arg("stage").arg(version).arg(to)
        .arg("--downloads").arg(dir)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(out)).spawn().map_err(|e| format!("python3: {e}"))?;
    let lines = BufReader::new(child.stdout.take().unwrap());
    let p = progress.clone();
    // It says what it does, one line each time.
    std::thread::spawn(move || for l in lines.lines().map_while(std::result::Result::ok) { p.say(l) });
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? { break s; }
        if progress.cancelled() {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM) };
            let _ = child.wait();
            return Err("cancelled".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if status.success() && to.join("lib").is_dir() { return Ok(()); }
    Err(String::from_utf8_lossy(&sys::tail(&log, 600)).trim().to_owned())
}

/// The disk for the driver that runs now; made if it isn't there.
pub fn iso(files: &Files, progress: &Progress) -> Result<Disk> {
    let version = driver::version(files).ok_or("the NVIDIA driver is not loaded")?;
    let dir = files.cache.join("tools");
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let _lock = sys::lock(&dir.join("lock")).map_err(io(&dir))?;
    let stage = libraries(files, &version);
    if !stage.exists() { fetch(files, &version, &stage, progress)?; }
    let module = module_id(files)?;
    let mut id = Id::default();
    for s in [&version, &module] { id.add(s.as_bytes()); }
    id.tree(&files.installer)?;
    id.add(&fs::read(&files.nixos).map_err(io(&files.nixos))?);
    for p in tree(&stage)? {
        let m = fs::symlink_metadata(stage.join(&p)).map_err(io(&p))?;
        id.add(format!("{} {} {}.{}", p.display(), m.size(), m.mtime(), m.mtime_nsec()).as_bytes());
    }
    let id = id.end();
    let path = dir.join(format!("guest-tools-{version}-{id}.iso"));
    if path.exists() { return held(path); }
    progress.say(format!("making the guest tools disk for NVIDIA {version}"));
    let work = dir.join("new");
    let _ = fs::remove_dir_all(&work);
    let made = burn(files, &work, &stage, &version, &module, &id);
    if made.is_ok() {
        // Other VMs may be using older ones, or be about to.
        for p in made_before(files).into_iter().filter(|p| sys::unused(p)) { let _ = fs::remove_file(p); }
        fs::rename(work.join("new.iso"), &path).map_err(io(&path))?;
        if !files.keep_all {
            for e in fs::read_dir(stage.parent().unwrap()).into_iter().flatten().flatten().filter(|e| e.path() != stage) {
                let _ = if e.path().is_dir() { fs::remove_dir_all(e.path()) } else { fs::remove_file(e.path()) };
            }
        }
    }
    let _ = fs::remove_dir_all(&work);
    made?;
    held(path)
}

/// A copy that is the caller's own. Whoever has an older one open at that place keeps it.
pub fn export(disk: &Disk, to: &Path) -> Result<()> {
    let mut name = to.file_name().ok_or(format!("{}: not a file's name", to.display()))?.to_owned();
    name.push(format!(".{}.new", std::process::id()));
    let new = to.with_file_name(name);
    fs::copy(&disk.path, &new).and_then(|_| fs::rename(&new, to)).map_err(|e| {
        let _ = fs::remove_file(&new);
        io(to)(e)
    })
}

fn made_before(files: &Files) -> Vec<PathBuf> {
    fs::read_dir(files.cache.join("tools")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "iso")).collect()
}

/// The newest disk there is, whatever driver it is for. Good enough for a guest without the GPU.
pub fn last(files: &Files) -> Option<Disk> {
    let newest = made_before(files).into_iter().max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())?;
    held(newest).ok()
}

fn burn(files: &Files, work: &Path, stage: &Path, version: &str, module: &str, id: &str) -> Result<()> {
    // Only small files are copied; the libraries go in from where they are.
    let top = work.join("top");
    let copy = |from: &Path, to: &Path| -> Result<()> {
        fs::create_dir_all(to.parent().unwrap()).and_then(|()| fs::copy(from, to)).map(|_| ()).map_err(io(from))
    };
    for (from, name) in [(&files.installer, ""), (&files.module, "src"), (&files.module, "nixos/driver")] {
        for p in sources(from)? { copy(&from.join(&p), &top.join(name).join(&p))?; }
    }
    copy(&files.nixos, &top.join("nixos/guest-tools.nix"))?;
    for (name, text) in [("VERSION", version), ("MODULE", module), ("ID", id), ("nixos/driver/DESKLAB_ID", module)] {
        fs::write(top.join(name), format!("{text}\n")).map_err(io(&top))?;
    }
    let graft = |at: &str, from: &Path| {
        let mut s = std::ffi::OsString::from(format!("/{at}="));
        s.push(from);
        s
    };
    let out = Command::new("xorriso").args(["-as", "mkisofs", "-quiet", "-V", "DESKLAB", "-J", "-joliet-long", "-r", "-o"])
        .arg(work.join("new.iso")).arg("-graft-points").args([graft("", &top), graft("nvidia", stage)])
        // Where installed guests have their links to.
        .args(stage.join("egl").is_dir().then(|| graft("egl", &stage.join("egl"))))
        .stdin(Stdio::null()).output().map_err(|e| format!("xorriso: {e}"))?;
    if out.status.success() { return Ok(()); }
    Err(format!("xorriso could not make the guest tools disk: {}", String::from_utf8_lossy(&out.stderr).trim()))
}
