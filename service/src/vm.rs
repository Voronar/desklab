//! One VM: its settings, its files and its processes.
//!
//! What runs is recorded in <run dir>/state.json. Only recorded processes are ever signalled.
use crate::config::Config;
use crate::sys::{self, Proc};
use crate::tools;
use desklab_api::{is_session_env, Action, Code, Disk, Problem, Settings, Setup, Start, State, Vm, Window};
use desklab_gpu::backend::Sockets;
use desklab_gpu::disk::{self, Progress};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// QEMU's; those of the GPU are in desklab_gpu::backend.
pub const SOCKETS: [&str; 3] = ["qmp.sock", "control.sock", "agent.sock"];

type Result<T> = std::result::Result<T, Problem>;

/// guests/<name>.toml for the repository's own, vms/<name>.toml for one made through the API
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Conf {
    pub disk: String,
    /// The state to go back to, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// For SSH, on the host; 0 is none.
    pub port: u16,
    pub cpus: u32,
    pub mem_gib: u32,
    pub vram_mib: u32,
    pub caps: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<Setup>,
}

impl Default for Conf {
    fn default() -> Self {
        Conf { disk: String::new(), base: None, port: 0, cpus: 8, mem_gib: 8, vram_mib: 6144,
               caps: desklab_gpu::backend::CAPS.into(), iso: None, setup: None }
    }
}

/// state.json
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub tag: String,
    pub started: f64,
    pub safe: bool,
    pub tools: Option<String>,
    pub procs: BTreeMap<String, Proc>,
    /// When a stop was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopping: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
    /// What the backend's log said about the guest; none in safe mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guest: Option<desklab_api::Guest>,
    /// Whether it was to have a window; in safe mode that is QEMU's own.
    pub window: bool,
}

#[derive(Clone, Debug)]
pub struct Guest {
    pub cfg: Config,
    pub name: String,
    pub conf: Conf,
    /// Where the settings are from.
    pub file: PathBuf,
    pub removable: bool,
    pub temporary: bool,
    pub home: PathBuf,
    pub run: PathBuf,
    pub logs: PathBuf,
    pub disk: PathBuf,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

fn failed(what: &str) -> impl Fn(std::io::Error) -> Problem + '_ {
    move |e| Problem::new(Code::StartFailed, format!("{what}: {e}"))
}

pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn names(cfg: &Config) -> Vec<String> {
    let mut v: Vec<String> = [cfg.guests(), Some(cfg.vms.clone())].into_iter().flatten().flat_map(fs::read_dir).flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".toml").map(str::to_owned))
        .filter(|n| valid_name(n)).collect();
    v.sort();
    v.dedup();
    v
}

/// The VM that runs now, a temporary one included.
pub fn active(cfg: &Config) -> Option<Guest> {
    names(cfg).iter().flat_map(|n| [false, true].map(|t| Guest::open(cfg, n, t))).flatten().find(Guest::busy)
}

impl Guest {
    pub fn open(cfg: &Config, name: &str, temporary: bool) -> Result<Guest> {
        let own = cfg.vms.join(format!("{name}.toml"));
        let removable = own.exists();
        let file = if removable { Some(own) } else { cfg.guests().map(|g| g.join(format!("{name}.toml"))) };
        let Some(file) = file.filter(|f| valid_name(name) && f.exists()) else {
            return Err(Problem::new(Code::NotFound, format!("there is no virtual machine '{name}'")));
        };
        let text = fs::read_to_string(&file).map_err(|e| Problem::new(Code::Internal, format!("{}: {e}", file.display())))?;
        let conf: Conf = toml::from_str(&text)
            .map_err(|e| Problem::new(Code::Invalid, format!("{}: {}", file.display(), e.message())))?;
        // No VM's name has a dot.
        let as_run = if temporary { format!("{name}.test") } else { name.to_owned() };
        let run = cfg.run.join(&as_run);
        let logs = cfg.logs(&as_run, &run);
        let disk = if temporary { cfg.disks.join(format!("{as_run}.qcow2")) } else { cfg.disks.join(&conf.disk) };
        Ok(Guest { cfg: cfg.clone(), name: name.into(), conf, file, removable, temporary, home: cfg.home(name), run, logs, disk })
    }

    /// The one of the two that clients see: the temporary one while it runs.
    pub fn current(cfg: &Config, name: &str) -> Result<Guest> {
        let t = Guest::open(cfg, name, true)?;
        if t.busy() { Ok(t) } else { Guest::open(cfg, name, false) }
    }

    // --- its record

    pub fn record(&self) -> Record {
        fs::read(self.run.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn edit(&self, change: impl FnOnce(&mut Record)) -> std::io::Result<()> {
        let _lock = sys::lock(&self.run.join("state.lock"))?;
        let mut r = self.record();
        change(&mut r);
        let new = self.run.join("state.new");
        fs::write(&new, serde_json::to_vec_pretty(&r)?)?;
        fs::rename(new, self.run.join("state.json"))
    }

    pub fn clear_problem(&self) {
        if self.record().problem.is_some() {
            let _ = self.edit(|r| r.problem = None);
        }
    }

    /// Kept until the next start or stop.
    pub fn set_problem(&self, p: Problem) {
        let _ = self.prepare_run_dir();
        if let Err(e) = self.edit(|r| r.problem = Some(p)) {
            eprintln!("{}: {e}", self.name);
        }
    }

    pub fn pid(&self, role: &str) -> Option<Proc> {
        self.record().procs.get(role).copied().filter(|p| sys::alive(*p))
    }

    pub fn busy(&self) -> bool {
        self.record().procs.values().any(|p| sys::alive(*p))
    }

    pub fn log(&self, tag: &str, kind: &str) -> PathBuf {
        self.logs.join(format!("{tag}.{kind}"))
    }

    /// Starts a program of this VM in a session of its own, and records it.
    pub fn spawn(&self, role: &str, cmd: &mut Command, log: &str) -> std::io::Result<Child> {
        let out = fs::File::options().create(true).append(true).open(self.log(&self.record().tag, log))?;
        cmd.stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out);
        let child = sys::detached(cmd).spawn()?;
        let pid = child.id() as i32;
        let start = sys::start_time(pid).unwrap_or(0);
        self.edit(|r| { r.procs.insert(role.into(), (pid, start)); })?;
        Ok(child)
    }

    // --- what clients see

    pub fn view(&self) -> Vm {
        let r = self.record();
        let alive = |role: &str| r.procs.get(role).is_some_and(|p| sys::alive(*p));
        let (qemu, supervisor) = (alive("qemu"), alive("supervisor"));
        // A service that was ended during a stop leaves the mark behind.
        let stopping = r.stopping.is_some_and(|t| now() - t < self.cfg.stop_patience.as_secs_f64() + 30.0);
        let state = match (qemu, supervisor) {
            (false, false) => State::Off,
            _ if stopping => State::Stopping,
            (true, _) if self.run.join("control.sock").exists() => State::Running,
            _ => State::Starting,
        };
        let on = state != State::Off;
        Vm {
            name: self.name.clone(),
            state,
            progress: None,
            safe: on && r.safe,
            temporary: on && self.temporary,
            since: on.then(|| rfc3339(r.started)),
            settings: Settings { cpus: self.conf.cpus, memory_mib: self.conf.mem_gib * 1024,
                                 video_memory_mib: self.conf.vram_mib, ssh_port: Some(self.conf.port).filter(|p| *p != 0), iso: self.conf.iso.clone() },
            disk: self.disk_view(),
            guest: r.guest.filter(|_| state == State::Running && !r.safe),
            // In safe mode the window is QEMU's own.
            window: alive("viewer") || qemu && r.safe && r.window,
            removable: self.removable,
            setup: self.conf.setup,
            problem: r.problem,
        }
    }

    fn disk_view(&self) -> Option<Disk> {
        let base = self.conf.base.as_ref().map(|b| self.cfg.disks.join(b));
        let mut next = [Some(self.cfg.disks.join(&self.conf.disk)), base.clone()].into_iter().flatten().find(|p| p.exists());
        let (mut size, mut used) = (None, 0);
        for _ in 0..8 {
            let Some(p) = next.take() else { break };
            used += fs::metadata(&p).map(|m| m.blocks() * 512).unwrap_or(0);
            if let Some((s, below)) = sys::qcow2(&p) {
                size = size.or(Some(s));
                next = below;
            }
        }
        let gib = |b: u64| (b as f64 / (1u64 << 30) as f64 * 10.0).round() / 10.0;
        let made = base.and_then(|b| fs::metadata(b).ok()?.modified().ok());
        Some(Disk { size_gib: gib(size?), used_gib: gib(used),
                    checkpoint: made.map(|t| humantime::format_rfc3339_seconds(t).to_string()) })
    }

    // --- start

    fn prepare_run_dir(&self) -> std::io::Result<()> {
        for d in [&self.cfg.run, &self.home, &self.run] {
            fs::create_dir_all(d)?;
            fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
        }
        fs::create_dir_all(&self.logs)?;
        let own = self.home.join("OVMF_VARS.fd");
        if !own.exists() {
            sys::copy_writable(&self.cfg.ovmf("OVMF_VARS_4M.fd"), &own)?;
        }
        if self.temporary {
            sys::copy_writable(&own, &self.uefi_settings())?;
        }
        Ok(())
    }

    pub fn uefi_settings(&self) -> PathBuf {
        if self.temporary { &self.run } else { &self.home }.join("OVMF_VARS.fd")
    }

    fn overlay(&self, on: &Path, disk: &Path) -> Result<()> {
        let out = Command::new(&self.cfg.gpu.qemu_img).args(["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"])
            .arg(on).arg(disk).stdin(Stdio::null()).output().map_err(failed("qemu-img"))?;
        if out.status.success() { return Ok(()); }
        Err(Problem::new(Code::StartFailed, format!("could not make {}: {}", disk.display(),
                                                    String::from_utf8_lossy(&out.stderr).trim())))
    }

    fn prepare_disk(&self) -> Result<()> {
        let own = self.cfg.disks.join(&self.conf.disk);
        if !own.exists() {
            let base = self.conf.base.as_ref().filter(|b| self.cfg.disks.join(b).exists())
                .ok_or_else(|| Problem::new(Code::StartFailed, format!("{} has no disk: {} is missing", self.name, own.display())))?;
            self.overlay(Path::new(base), &own)?; // a relative name, so that the folder can move
        }
        if self.temporary {
            let _ = fs::remove_file(&self.disk);
            self.overlay(&own, &self.disk)?;
        }
        Ok(())
    }

    /// Everything between "it may start" and "QEMU runs". Takes some seconds.
    pub fn start(&self, how: &Start, progress: &Progress) -> Result<()> {
        let Start { safe, window, .. } = *how;
        self.prepare_run_dir().map_err(failed("run folder"))?;
        // First, as it can take minutes, and others wait for the lock. Nobody removes the disk
        // before we return, and by then the supervisor holds it.
        let tools = tools::for_start(&self.cfg, safe, progress)?;
        let supervisor = {
            let _lock = sys::lock(&self.cfg.run.join("up.lock")).map_err(failed("lock"))?;
            if let Some(other) = active(&self.cfg) {
                return Err(other_running(&other));
            }
            for p in [&self.cfg.gpu.qemu, &self.cfg.gpu.backend, &self.cfg.gpu.viewer].iter().take(if safe { 1 } else { 3 }) {
                if !p.exists() {
                    let fix = if self.cfg.root.is_some() { "run scripts/build.sh" } else { "install desklab again" };
                    return Err(Problem::new(Code::StartFailed, format!("{} is missing: {fix}", p.display())));
                }
            }
            // QEMU stops a guest that can't write any more.
            let free = sys::free_gib(&self.cfg.disks);
            if free < 2 {
                return Err(Problem::new(Code::NotEnoughDisk, format!("only {free} GiB are free in {}, where the disks grow", self.cfg.disks.display())));
            }
            if let Some(iso) = self.conf.iso.as_ref().filter(|i| fs::File::open(i).is_err()) {
                return Err(Problem::new(Code::StartFailed, format!("the installer {iso} can't be read; take it out or choose another")));
            }
            if self.conf.port != 0 {
                std::net::TcpListener::bind(("127.0.0.1", self.conf.port)).map_err(|_| {
                    Problem::new(Code::StartFailed, format!("port {} is in use by another program", self.conf.port))
                })?;
            }
            if progress.cancelled() { return Ok(()); }
            self.prepare_disk()?;
            let tag = sys::local_time("%m%d-%H%M%S");
            let _ = fs::remove_file(self.run.join("control.sock")); // it means "running"
            self.edit(|r| {
                *r = Record { tag: tag.clone(), started: now(), safe, window, tools: tools.as_ref().map(|t| t.path.display().to_string()), ..Record::default() };
            }).map_err(failed("state file"))?;
            let mut cmd = Command::new(&self.cfg.exe);
            cmd.args(["_run", &self.name]).env("DESKLAB_DRIVER_VERSION", &self.cfg.gpu.driver_version)
                .env("DESKLAB_LIBRARIES_PATIENCE_MS", self.cfg.libraries_patience.as_millis().to_string()).current_dir("/");
            if let Some(r) = &self.cfg.root { cmd.env("DESKLAB_ROOT", r); }
            on_desktop(&mut cmd, &how.env);
            for (on, flag) in [(self.temporary, "--temporary"), (safe, "--safe"), (!window, "--no-window")] {
                if on { cmd.arg(flag); }
            }
            let mut child = self.spawn("supervisor", &mut cmd, "supervisor.log").map_err(failed("supervisor"))?;
            let p = self.pid("supervisor");
            std::thread::spawn(move || child.wait());
            p
        };
        let gone = || supervisor.is_none_or(|p| !sys::alive(p));
        let up = sys::wait(Duration::from_secs(30), || gone() || self.view().state == State::Running);
        if up && !gone() { return Ok(()); }
        let r = self.record();
        if r.stopping.is_some() { return Ok(()); } // stopped meanwhile, as asked
        if !up { self.kill(); }
        Err(r.problem.unwrap_or_else(|| {
            let log = |k| String::from_utf8_lossy(&sys::tail(&self.log(&r.tag, k), 600)).trim().to_owned();
            Problem::new(Code::StartFailed, format!("{} did not start. {}\n{}", self.name, log("supervisor.log"), log("qemu.log")))
        }))
    }

    pub fn open_window(&self, how: &Window) -> Result<()> {
        let r = self.record();
        if r.safe || self.pid("viewer").is_some() { return Ok(()); }
        let log = how.frame_log.as_deref().unwrap_or("viewer");
        if !valid_name(log) { return Err(invalid("frame_log: 1 to 32 characters of a-z, 0-9 and -")); }
        let mut cmd = self.viewer_command(&r.tag, log);
        on_desktop(&mut cmd, &how.env);
        let mut child = self.spawn("viewer", &mut cmd, "viewer.log")
            .map_err(|e| Problem::new(Code::Internal, format!("the window did not open: {e}")))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// The VM runs on without it.
    pub fn close_window(&self) -> Result<()> {
        if self.record().safe {
            return Err(invalid(format!("{} runs in safe mode, in QEMU's own window; that one can't be closed", self.name)));
        }
        if let Some(p) = self.pid("viewer") { sys::end(p, libc::SIGINT, Duration::from_secs(5)); } // it then writes its frame log
        Ok(())
    }

    /// The picture as it reaches the host, as PNG. Without the pointer, which the host draws.
    pub fn screenshot(&self) -> Result<Vec<u8>> {
        let fail = |why: String| Problem::new(Code::Internal, format!("no picture of {}: {}", self.name, why.trim()));
        let file = self.run.join(format!("shot-{}.ppm", now()));
        let taken = if self.record().safe {
            sys::qmp(&self.run.join("control.sock"), "screendump", json!({"filename": file})).map_err(|e| fail(e.to_string()))
        } else {
            let take = |libraries: Option<PathBuf>| {
                let mut c = Command::new(&self.cfg.gpu.frame);
                c.arg(self.sockets().present).arg("glance").arg(&file).stdin(Stdio::null());
                if let Some(l) = libraries {
                    // Before what is there: the Nix package's wrapper has other libraries in it.
                    let mut path = l.join("lib").into_os_string();
                    if let Some(p) = std::env::var_os("LD_LIBRARY_PATH") { path.push(":"); path.push(p); }
                    c.env("LD_LIBRARY_PATH", path).env("VK_DRIVER_FILES", l.join("share/vulkan/icd.d/nvidia_icd.json"));
                }
                c.output().map_err(|e| fail(format!("{}: {e}", self.cfg.gpu.frame.display())))
                    .and_then(|o| if o.status.success() { Ok(()) } else { Err(fail(String::from_utf8_lossy(&o.stderr).into())) })
            };
            // From a driver update to the next restart of the computer, the installed libraries
            // don't fit the driver that runs. The guest's do.
            take(None).or_else(|p| {
                let l = self.cfg.driver().map(|v| disk::libraries(&self.cfg.gpu, &v)).filter(|l| l.is_dir());
                l.map_or(Err(p), |l| take(Some(l)))
            })
        };
        let ppm = fs::read(&file);
        let _ = fs::remove_file(&file);
        taken?;
        ppm.ok().and_then(|p| sys::ppm_to_png(&p)).ok_or_else(|| fail("it can't be read".into()))
    }

    pub fn sockets(&self) -> Sockets { Sockets::in_folder(&self.run) }

    pub fn viewer_command(&self, tag: &str, frame_log: &str) -> Command {
        let mut c = Command::new(&self.cfg.gpu.viewer);
        c.arg(self.sockets().present).arg("--title").arg(&self.name).arg("--window-title").arg(format!("{} - desklab", self.name))
            .arg("--qmp").arg(self.run.join("qmp.sock")).arg("--agent").arg(self.run.join("agent.sock"))
            .arg("--log").arg(self.log(tag, &format!("{frame_log}.csv")));
        c
    }

    // --- stop

    /// Asks the guest to shut down and waits until the VM is off. The power button is second
    /// best: desktops ask the user then, KDE for as long as it takes and COSMIC for a minute.
    pub fn stop(&self) -> Result<()> {
        // Started again since then, it is another run, which is none of our business.
        let run = self.record().started;
        let off = || !self.busy() || self.record().started != run;
        let pressed = sys::agent_shutdown(&self.run.join("agent.sock"))
            .or_else(|_| sys::qmp(&self.run.join("control.sock"), "system_powerdown", json!({})));
        if pressed.is_ok() && sys::wait(self.cfg.stop_patience, off) { return Ok(()); }
        if self.record().started != run { return Ok(()); }
        if self.pid("qemu").is_none() {
            self.kill(); // only leftovers
            return Ok(());
        }
        let _ = self.edit(|r| r.stopping = None);
        let why = match pressed {
            Ok(()) => format!("did not shut down within {} s", self.cfg.stop_patience.as_secs()),
            Err(e) => format!("could not be asked to shut down: {e}"),
        };
        Err(Problem::new(Code::StopTimeout, format!("{} {why}", self.name)).offer(&[Action::Stop, Action::StopForce]))
    }

    /// Cuts the power.
    pub fn kill(&self) {
        // The supervisor ends the others; what is left when it was gone already, we end here.
        for role in ["supervisor", "viewer", "qemu", "backend"] {
            if let Some(p) = self.pid(role) {
                sys::end(p, libc::SIGTERM, Duration::from_secs(15));
            }
        }
        if self.temporary {
            let _ = fs::remove_file(&self.disk);
        }
    }

    pub fn mark_stopping(&self) {
        let _ = self.edit(|r| { r.stopping = Some(now()); r.problem = None; });
    }
}

/// Makes a window of this program open where the client is.
fn on_desktop(cmd: &mut Command, env: &BTreeMap<String, String>) {
    if env.is_empty() { return; } // one that doesn't say: where the service was started
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(is_session_env) { cmd.env_remove(k); }
    }
    cmd.envs(env);
}

/// What a client sent along with a start or a window.
pub fn check_env(env: &BTreeMap<String, String>) -> Result<()> {
    match env.keys().find(|k| !is_session_env(k)) {
        Some(k) => Err(invalid(format!("env: {k} is not one of those passed on; see docs/api.md"))),
        None => Ok(()),
    }
}

// --- making and changing them

fn internal(what: &str) -> impl Fn(std::io::Error) -> Problem + '_ {
    move |e| Problem::new(Code::Internal, format!("{what}: {e}"))
}

fn invalid(m: impl Into<String>) -> Problem { Problem::new(Code::Invalid, m) }

/// Refuses settings that can't work, with the limits of this computer.
fn check(cpus: Option<u32>, memory_mib: Option<u32>, video_mib: Option<u32>, iso: Option<&String>) -> Result<()> {
    let host_cpus = sys::cpus();
    if cpus.is_some_and(|n| n == 0 || n > host_cpus) {
        return Err(invalid(format!("processors: 1 to {host_cpus}, as many as this computer has")));
    }
    let host_mib = sys::memory_mib() as u32;
    if let Some(m) = memory_mib {
        if m % 1024 != 0 || m < 2048 || m > host_mib {
            return Err(invalid(format!("memory: whole GiB (1024 MiB), from 2 to {}", host_mib / 1024)));
        }
    }
    if video_mib.is_some_and(|m| m < 512) {
        return Err(invalid("video memory: at least 512 MiB"));
    }
    if let Some(iso) = iso {
        let file = Path::new(iso);
        if !file.is_absolute() || !file.is_file() || fs::File::open(file).is_err() {
            return Err(invalid(format!("the installer {iso} is not a file that can be read")));
        }
    }
    Ok(())
}

/// Writes the settings of a VM made through the API, all or nothing.
fn save(file: &Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, file)
}

pub fn create(cfg: &Config, c: &desklab_api::Create) -> Result<Guest> {
    if !valid_name(&c.name) {
        return Err(invalid("the name: 1 to 32 characters of a-z, 0-9 and -"));
    }
    check(Some(c.cpus), Some(c.memory_mib), Some(c.video_memory_mib), c.iso.as_ref())?;
    if !(8..=4096).contains(&c.disk_gib) {
        return Err(invalid("the disk: 8 to 4096 GiB"));
    }
    for d in [&cfg.vms, &cfg.disks, &cfg.run] { fs::create_dir_all(d).map_err(internal("folder"))?; }
    let _lock = sys::lock(&cfg.run.join("up.lock")).map_err(internal("lock"))?;
    let disk = format!("{}.qcow2", c.name);
    let path = cfg.disks.join(&disk);
    // A disk without settings may be one that was kept; it is never overwritten.
    if names(cfg).contains(&c.name) || path.exists() || cfg.disks.join(base_name(&c.name)).exists() {
        return Err(Problem::new(Code::NameTaken, format!("there is a virtual machine or a disk named {} already", c.name)));
    }
    let run = cfg.run.join(&c.name);
    if run.exists() && !run.join("state.json").exists() {
        return Err(Problem::new(Code::NameTaken, format!("{} is used for something else", run.display())));
    }
    // What an earlier one of this name left: its boot entries, its record and its SSH key.
    for f in ["OVMF_VARS.fd", "state.json", "known_hosts"] {
        for d in [&run, &cfg.home(&c.name)] { let _ = fs::remove_file(d.join(f)); }
    }
    qemu_img(cfg, &["create", "-q", "-f", "qcow2"], &[&path], &[&format!("{}G", c.disk_gib)])?;
    let conf = Conf { disk, cpus: c.cpus, mem_gib: c.memory_mib / 1024, vram_mib: c.video_memory_mib, iso: c.iso.clone(),
                      setup: Some(Setup::Install), ..Conf::default() };
    let text = toml::to_string(&conf).map_err(|e| Problem::new(Code::Internal, e.to_string()))?;
    if let Err(e) = save(&cfg.vms.join(format!("{}.toml", c.name)), &text) {
        let _ = fs::remove_file(path);
        return Err(internal("settings")(e));
    }
    Guest::open(cfg, &c.name, false)
}

fn base_name(name: &str) -> String { format!("{name}-base.qcow2") }

fn qemu_img(cfg: &Config, args: &[&str], files: &[&Path], more: &[&str]) -> Result<()> {
    let out = Command::new(&cfg.gpu.qemu_img).args(args).args(files).args(more).stdin(Stdio::null()).output().map_err(internal("qemu-img"))?;
    if out.status.success() { return Ok(()); }
    Err(Problem::new(Code::Internal, format!("qemu-img {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim())))
}

impl Guest {
    /// Applies at the next start. Comments in the file stay.
    pub fn change(&self, c: &desklab_api::Change) -> Result<()> {
        check(c.cpus, c.memory_mib, c.video_memory_mib, c.iso.as_ref().and_then(|i| i.as_ref()))?;
        if let Some(Some(port)) = c.ssh_port {
            if port < 1024 { return Err(invalid("ssh_port: 1024 to 65535")); }
            let taken = names(&self.cfg).into_iter().filter(|n| *n != self.name)
                .find(|n| Guest::open(&self.cfg, n, false).is_ok_and(|g| g.conf.port == port));
            if let Some(other) = taken { return Err(invalid(format!("ssh_port: {other} has {port} already"))); }
        }
        if c.setup == Some(Some(Setup::Unknown)) { return Err(invalid("setup: install, tools, accelerate or null")); }
        self.edit_settings(|d| {
            if let Some(n) = c.cpus { d["cpus"] = toml_edit::value(n as i64); }
            if let Some(n) = c.memory_mib { d["mem_gib"] = toml_edit::value((n / 1024) as i64); }
            if let Some(n) = c.video_memory_mib { d["vram_mib"] = toml_edit::value(n as i64); }
            match &c.iso {
                Some(Some(i)) => d["iso"] = toml_edit::value(i),
                Some(None) => { d.remove("iso"); }
                None => {}
            }
            match c.ssh_port {
                Some(Some(n)) => d["port"] = toml_edit::value(n as i64),
                Some(None) => { d.remove("port"); }
                None => {}
            }
            match c.setup {
                Some(Some(s)) => d["setup"] = toml_edit::value(serde_json::to_value(s).unwrap().as_str().unwrap()),
                Some(None) => { d.remove("setup"); }
                None => {}
            }
        })
    }

    fn edit_settings(&self, change: impl FnOnce(&mut toml_edit::DocumentMut)) -> Result<()> {
        let text = fs::read_to_string(&self.file).map_err(internal("settings"))?;
        let mut d: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| invalid(e.to_string()))?;
        change(&mut d);
        save(&self.file, &d.to_string()).map_err(internal("settings"))
    }

    /// Nothing may start while a disk is replaced.
    fn while_off<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        fs::create_dir_all(&self.cfg.run).map_err(internal("run folder"))?;
        let _lock = sys::lock(&self.cfg.run.join("up.lock")).map_err(internal("lock"))?;
        if Guest::current(&self.cfg, &self.name)?.busy() {
            return Err(Problem::new(Code::VmRunning, format!("{} is running", self.name)).offer(&[Action::Stop]));
        }
        work()
    }

    /// Makes the disk's present state the one to go back to.
    pub fn checkpoint(&self) -> Result<()> {
        self.while_off(|| {
            let disk = self.cfg.disks.join(&self.conf.disk);
            if !disk.exists() { return Ok(()); } // nothing has changed since the last one
            match self.conf.base.as_ref().map(|b| self.cfg.disks.join(b)).filter(|b| b.exists()) {
                // Until the overlay is gone it has everything, so an interruption loses nothing.
                Some(_) => {
                    qemu_img(&self.cfg, &["commit", "-q", "-d"], &[&disk], &[])?;
                    fs::remove_file(&disk).map_err(internal("disk"))?;
                }
                None => {
                    let base = base_name(&self.name);
                    let to = self.cfg.disks.join(&base);
                    if to.exists() { return Err(Problem::new(Code::Internal, format!("{} is in the way", to.display()))); }
                    // The settings first: a disk that is missing is made again from its base.
                    self.edit_settings(|d| d["base"] = toml_edit::value(&base))?;
                    fs::rename(&disk, to).map_err(internal("disk"))?;
                }
            }
            Guest::open(&self.cfg, &self.name, false)?.prepare_disk()
        })
    }

    /// Throws away everything since then.
    pub fn reset(&self) -> Result<()> {
        self.while_off(|| {
            if !self.conf.base.as_ref().is_some_and(|b| self.cfg.disks.join(b).exists()) {
                return Err(invalid(format!("{} has no saved state to go back to", self.name)));
            }
            let disk = self.cfg.disks.join(&self.conf.disk);
            if disk.exists() { fs::remove_file(disk).map_err(internal("disk"))?; }
            self.prepare_disk()
        })
    }

    pub fn delete(&self, keep_disk: bool) -> Result<()> {
        if !self.removable {
            return Err(invalid(format!("{} belongs to the repository; it can't be deleted here", self.name)));
        }
        let temporary = Guest::open(&self.cfg, &self.name, true);
        self.while_off(|| {
            // The settings first: without them it is gone, and what is left is only space.
            fs::remove_file(&self.file).map_err(internal("settings"))?;
            if !keep_disk {
                for d in [Some(&self.conf.disk), self.conf.base.as_ref()].into_iter().flatten() {
                    let _ = fs::remove_file(self.cfg.disks.join(d));
                }
            }
            for g in [Some(self), temporary.as_ref().ok()].into_iter().flatten() {
                for d in [&g.home, &g.run, &g.logs] { let _ = fs::remove_dir_all(d); }
            }
            Ok(())
        })
    }
}

pub fn other_running(other: &Guest) -> Problem {
    let how = if other.temporary { "runs on a temporary copy" } else { "is running" };
    Problem::new(Code::OtherVmRunning, format!("{} {how}; only one can run at a time", other.name))
}

fn rfc3339(t: f64) -> String {
    humantime::format_rfc3339_seconds(UNIX_EPOCH + Duration::from_secs_f64(t.max(0.0))).to_string()
}
