//! The guest tools disk: an ISO with NVIDIA's libraries of the host driver's version, the guest
//! module's source and their installer (guest-tools/). Made when something in it changed, and
//! attached to every VM as a CD.
use crate::config::Config;
use crate::sys;
use desklab_api::{Action, Code, Problem};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How the guest finds the disk (guest-tools/install).
pub const SERIAL: &str = "desklab-tools";

/// What a start tells those who wait for it, and hears from them.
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

/// A tree's files, by path.
fn files(top: &Path) -> Result<Vec<PathBuf>> {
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
    Ok(files(top)?.into_iter().filter(|p| !left_over(p)).collect())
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
pub fn module_id(cfg: &Config) -> Result<String> {
    let mut id = Id::default();
    id.tree(cfg.module())?;
    Ok(id.end())
}

/// NVIDIA's libraries for a release, as scripts/nvidia-userspace.py lays them out.
pub fn libraries(cfg: &Config, version: &str) -> PathBuf { cfg.cache.join("nvidia").join(version) }

fn fetch(cfg: &Config, version: &str, to: &Path, progress: &Progress) -> Result<()> {
    progress.say(format!("getting NVIDIA's libraries {version}"));
    let dir = to.parent().unwrap();
    fs::create_dir_all(dir).map_err(io(dir))?;
    let log = dir.join("fetch.log");
    let out = fs::File::create(&log).map_err(io(&log))?;
    let mut child = sys::detached(Command::new("python3").arg("-I").arg(cfg.userspace()).arg("stage").arg(version).arg(to)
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

/// The path of the disk for the driver that runs now; made if it isn't there.
pub fn iso(cfg: &Config, progress: &Progress) -> Result<PathBuf> {
    let version = cfg.driver().ok_or("the NVIDIA driver is not loaded")?;
    let dir = cfg.cache.join("tools");
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let _lock = sys::lock(&dir.join("lock")).map_err(io(&dir))?;
    let stage = libraries(cfg, &version);
    if !stage.exists() { fetch(cfg, &version, &stage, progress)?; }
    let module = module_id(cfg)?;
    let mut id = Id::default();
    for s in [&version, &module] { id.add(s.as_bytes()); }
    id.tree(cfg.installer())?;
    id.add(&fs::read(cfg.nixos()).map_err(io(cfg.nixos()))?);
    for p in files(&stage)? {
        let m = fs::symlink_metadata(stage.join(&p)).map_err(io(&p))?;
        id.add(format!("{} {} {}.{}", p.display(), m.size(), m.mtime(), m.mtime_nsec()).as_bytes());
    }
    let id = id.end();
    let path = dir.join(format!("guest-tools-{version}-{id}.iso"));
    if path.exists() { return Ok(path); }
    progress.say(format!("making the guest tools disk for NVIDIA {version}"));
    let work = dir.join("new");
    let _ = fs::remove_dir_all(&work);
    let made = burn(cfg, &work, &stage, &version, &module, &id);
    if made.is_ok() {
        // One VM at a time, and none that runs uses an old one: its file stays open there.
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".iso") { let _ = fs::remove_file(e.path()); }
        }
        fs::rename(work.join("new.iso"), &path).map_err(io(&path))?;
        // An installed copy keeps one release and no installers, about 1 GB each; the repository
        // keeps them for work on the tables.
        if cfg.root.is_none() {
            for e in fs::read_dir(stage.parent().unwrap()).into_iter().flatten().flatten().filter(|e| e.path() != stage) {
                let _ = if e.path().is_dir() { fs::remove_dir_all(e.path()) } else { fs::remove_file(e.path()) };
            }
        }
    }
    let _ = fs::remove_dir_all(&work);
    made.map(|()| path)
}

fn burn(cfg: &Config, work: &Path, stage: &Path, version: &str, module: &str, id: &str) -> Result<()> {
    // Only small files are copied; the libraries go in from where they are.
    let top = work.join("top");
    let copy = |from: &Path, to: &Path| -> Result<()> {
        fs::create_dir_all(to.parent().unwrap()).and_then(|()| fs::copy(from, to)).map(|_| ()).map_err(io(from))
    };
    for (from, name) in [(cfg.installer(), ""), (cfg.module(), "src"), (cfg.module(), "nixos/driver")] {
        for p in sources(from)? { copy(&from.join(&p), &top.join(name).join(&p))?; }
    }
    copy(cfg.nixos(), &top.join("nixos/guest-tools.nix"))?;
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

/// For a start. Safe mode is for when things are broken: the last disk made will do, or none.
pub fn for_start(cfg: &Config, safe: bool, progress: &Progress) -> std::result::Result<Option<PathBuf>, Problem> {
    let last = || {
        let all = fs::read_dir(cfg.cache.join("tools")).into_iter().flatten().flatten();
        all.filter(|e| e.file_name().to_string_lossy().ends_with(".iso"))
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok()).map(|e| e.path())
    };
    match iso(cfg, progress) {
        Ok(p) => Ok(Some(p)),
        Err(_) if safe && !progress.cancelled() => Ok(last()),
        Err(e) => Err(Problem::new(Code::ToolsDiskFailed, format!("guest tools disk: {e}")).offer(&[Action::Start, Action::StartSafe])),
    }
}
