//! The GPU part of desklab for other VM managers: JSON on stdout, one object per line, each with
//! an "event". docs/gpu.md has the details.
use desklab_gpu::backend::{self, Sockets};
use desklab_gpu::disk::{self, Disk, Progress};
use desklab_gpu::driver::{self, Level};
use desklab_gpu::files::Files;
use desklab_gpu::status::{self, Mismatch, Watch};
use desklab_gpu::{qemu, sys};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const USAGE: &str = "\
desklab-gpu: the host's NVIDIA GPU for a QEMU guest. JSON on stdout, one object per line.

  desklab-gpu check          can this computer do it?
  desklab-gpu disk --output FILE
                             write the guest tools disk (an ISO) to FILE, which is then yours
  desklab-gpu run --dir DIR --memory-mib N [--vram-mib N] [--caps LIST] [--no-disk]
                             serve the GPU to one VM until its QEMU disconnects or SIGTERM; DIR is
                             for its sockets and log, one per VM. Says which options QEMU needs.
Options for all: --cache DIR   for NVIDIA's libraries and the disk (default ~/.cache/desklab-gpu)";

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: i32) { STOP.store(true, Relaxed) }

/// A reader that went away doesn't end us: the VM runs on.
fn say(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}").and_then(|()| out.flush());
}

type Failure = (&'static str, String);

struct Options { dir: Option<PathBuf>, output: Option<PathBuf>, memory_mib: Option<u32>, vram_mib: u32, caps: String, disk: bool, cache: Option<PathBuf> }

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options { dir: None, output: None, memory_mib: None, vram_mib: 6144, caps: backend::CAPS.into(), disk: true, cache: None };
    let mut args = args.iter();
    while let Some(a) = args.next() {
        if a == "--no-disk" { o.disk = false; continue; }
        let v = args.next().ok_or(format!("{a}: unknown, or its value is missing"))?;
        let number = || v.parse::<u32>().ok().filter(|n| *n > 0).ok_or(format!("{a}: {v} is not a size in MiB"));
        // QEMU and the viewer may run in another folder.
        let folder = || std::path::absolute(v).map_err(|e| format!("{a}: {e}"));
        match a.as_str() {
            "--dir" => o.dir = Some(folder()?),
            "--output" => o.output = Some(folder()?),
            "--cache" => o.cache = Some(folder()?),
            "--memory-mib" => o.memory_mib = Some(number()?),
            "--vram-mib" => o.vram_mib = number()?,
            "--caps" => o.caps = v.clone(),
            _ => return Err(format!("unknown option {a}")),
        }
    }
    Ok(o)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = |why: &str| -> ! { eprintln!("{why}{USAGE}"); std::process::exit(2) };
    let Some((what, rest)) = args.split_first() else { usage("") };
    let o = options(rest).unwrap_or_else(|e| usage(&format!("desklab-gpu: {e}\n\n")));
    let files = Files::find().map(|f| Files { cache: o.cache.clone().unwrap_or(f.cache.clone()), ..f }).map_err(|e| ("not_installed", e));
    let r = match what.as_str() {
        "check" => files.and_then(|f| check(&f)),
        "disk" => match &o.output {
            Some(to) => files.and_then(|f| export_disk(&f, to)),
            _ => usage("desklab-gpu: disk needs --output\n\n"),
        },
        "run" => match (&o.dir, o.memory_mib) {
            (Some(dir), Some(memory)) => files.and_then(|f| run(&f, dir, memory, &o)).map(|reason| say(json!({"event": "ended", "reason": reason}))),
            _ => usage("desklab-gpu: run needs --dir and --memory-mib\n\n"),
        },
        _ => usage(""),
    };
    if let Err((code, message)) = r {
        say(json!({"event": "error", "code": code, "message": message}));
        std::process::exit(1);
    }
}

/// Why this computer can't, if so.
fn obstacle(files: &Files) -> Option<Failure> {
    let d = driver::host(files);
    if d.level == Level::Stop {
        let code = match d.reason {
            Some(driver::Reason::Missing) => "driver_missing",
            Some(driver::Reason::ClosedModules) => "driver_closed_modules",
            _ => "driver_unsupported",
        };
        return Some((code, d.message));
    }
    if fs::File::options().read(true).write(true).open("/dev/kvm").is_err() {
        return Some(("no_kvm", "this user can't use /dev/kvm: turn virtualization on in the firmware, or join the group kvm".into()));
    }
    let missing = [&files.qemu, &files.backend, &files.viewer].into_iter().find(|p| !p.exists())?;
    Some(("not_installed", format!("{} is missing", missing.display())))
}

fn check(files: &Files) -> Result<(), Failure> {
    let d = driver::host(files);
    let libraries = d.version.as_ref().is_some_and(|v| disk::libraries(files, v).exists());
    let o = obstacle(files);
    say(json!({"event": "check", "ready": o.is_none(), "driver": d, "libraries": libraries, "qemu": files.qemu,
               "problem": o.map(|(code, message)| json!({"code": code, "message": message}))}));
    Ok(())
}

fn make_disk(files: &Files) -> Result<Disk, Failure> {
    let progress = Progress::default();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        // The first time, NVIDIA's libraries are downloaded.
        s.spawn(|| {
            let mut told = None;
            while !done.load(Relaxed) {
                if STOP.load(Relaxed) { progress.cancel.store(true, Relaxed); }
                let now = progress.text.lock().unwrap().clone();
                if now != told {
                    if let Some(t) = &now { say(json!({"event": "progress", "message": t})); }
                    told = now;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let r = disk::iso(files, &progress).map_err(|e| ("tools_disk_failed", format!("guest tools disk: {e}")));
        done.store(true, Relaxed);
        r
    })
}

/// So that what we started ends with us.
fn catch_signals() {
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(s, on_signal as extern "C" fn(i32) as libc::sighandler_t) };
    }
}

/// The path of the disk in the cache is no use to the caller: once we have ended, it can go.
fn export_disk(files: &Files, to: &Path) -> Result<(), Failure> {
    catch_signals();
    let disk = make_disk(files)?;
    disk::export(&disk, to).map_err(|e| ("tools_disk_failed", format!("guest tools disk: {e}")))?;
    say(json!({"event": "disk", "path": to}));
    Ok(())
}

/// Why `run` ended. Neither says that the VM did: that is for QEMU to tell.
const STOPPED: &str = "stopped"; // by a signal
const DISCONNECTED: &str = "disconnected"; // QEMU closed its connection to the GPU

fn run(files: &Files, dir: &Path, memory_mib: u32, o: &Options) -> Result<&'static str, Failure> {
    catch_signals();
    if let Some(o) = obstacle(files) { return Err(o); }
    let failed = |what: &str, e: std::io::Error| ("start_failed", format!("{what}: {e}"));
    let sockets = Sockets::in_folder(dir);
    // What a Unix socket's address has room for.
    if sockets.present.as_os_str().len() > 107 {
        return Err(("start_failed", format!("{}: the path is too long for a socket", dir.display())));
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| failed("--dir", e))?;
    let _one = sys::try_lock(&dir.join("lock")).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => ("in_use", format!("{} is in use by another VM", dir.display())),
        _ => failed("--dir", e),
    })?;
    // Held until we end, so that no newer one replaces it before QEMU has opened it.
    let disk = match o.disk.then(|| make_disk(files)).transpose() {
        Err(_) if STOP.load(Relaxed) => return Ok(STOPPED),
        d => d?,
    };
    for s in [&sockets.gpu, &sockets.present] { let _ = fs::remove_file(s); }

    let log = dir.join("backend.log");
    let out = fs::File::create(&log).map_err(|e| failed("log", e))?;
    let (mut c, lines) = backend::command(files, &sockets, &o.caps, o.vram_mib).map_err(|e| failed("backend", e))?;
    c.stdin(Stdio::null()).stdout(out.try_clone().map_err(|e| failed("log", e))?).stderr(out);
    // However we end, it isn't left behind.
    unsafe { c.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
    let mut child = c.spawn().map_err(|e| failed("backend", e))?;
    drop(c);
    let why = || String::from_utf8_lossy(&sys::tail(&log, 600)).trim().to_owned();

    let t0 = Instant::now();
    while !sockets.ready() {
        let ended = !matches!(child.try_wait(), Ok(None));
        if ended || t0.elapsed() > Duration::from_secs(10) || STOP.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            if !ended && STOP.load(Relaxed) { return Ok(STOPPED); }
            return Err(("start_failed", format!("the backend {}. {}", if ended { "ended at once" } else { "is not ready" }, why())));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut args = qemu::memory(memory_mib);
    args.extend(qemu::gpu(&sockets));
    if let Some(d) = &disk { args.extend(qemu::disk(&d.path)); }
    say(json!({"event": "ready",
               "qemu": {"program": files.qemu, "data": files.qemu_data, "machine": qemu::MACHINE, "accel": qemu::ACCEL, "args": args},
               "viewer": {"program": files.viewer, "args": [sockets.present]},
               "disk": disk.as_ref().map(|d| &d.path), "log": log}));

    let mut watch = Watch::new(lines, driver::version(files));
    let status = loop {
        let ended = child.try_wait();
        if watch.read() { say(event("guest", &watch.guest)); }
        if let Some(m) = watch.mismatch(status::PATIENCE) { say(problem(&m)); }
        match ended {
            Ok(None) => {}
            Ok(Some(s)) => break s,
            Err(e) => return Err(failed("backend", e)),
        }
        if STOP.load(Relaxed) {
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            let t0 = Instant::now();
            while matches!(child.try_wait(), Ok(None)) && t0.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(50)); }
            let _ = child.kill();
            let _ = child.wait();
            for s in [&sockets.gpu, &sockets.present] { let _ = fs::remove_file(s); }
            return Ok(STOPPED);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    for s in [&sockets.gpu, &sockets.present] { let _ = fs::remove_file(s); }
    if !status.success() { return Err(("gpu_lost", format!("the backend ended ({status}), so the guest has no GPU any more. {}", why()))); }
    Ok(DISCONNECTED)
}

fn event(name: &str, v: &impl serde::Serialize) -> Value {
    let mut v = serde_json::to_value(v).unwrap();
    v["event"] = name.into();
    v
}

fn problem(m: &Mismatch) -> Value {
    let (code, message) = match m {
        Mismatch::Protocol { guest, host } => ("protocol_mismatch", format!(
            "the guest tools are {} than desklab-gpu (protocol {guest}, not {host}). The guest builds the new ones by itself: wait \
             two minutes, then shut it down and start it again", if guest < host { "older" } else { "newer" })),
        Mismatch::Libraries { guest, host } => ("libraries_mismatch", format!(
            "the guest has the libraries of NVIDIA {guest}, but this computer runs {host}, so its desktop can't use the GPU. Start \
             it with another display adapter and run the installer on the disk DESKLAB there")),
    };
    json!({"event": "problem", "code": code, "message": message})
}
