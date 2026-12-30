//! The desklab command: a client of the service, like the manager. What only the repository has
//! (its NixOS guest's desktops, the tests) is behind scripts there.
use clap::{Args, Parser, Subcommand};
use desklab_api::{client::Client, paths::Paths, session_env};
use desklab_api::{Change, Code, Create, Event, Host, Level, Problem, Start, State, Stop, Vm, Window};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "desklab", about = "Linux desktops in a VM, on the host's NVIDIA GPU.", disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show the VMs and what runs
    List,
    /// Start a VM and open its window
    Up {
        name: String,
        /// Without acceleration, in QEMU's own window: for repairs and installs
        #[arg(long)]
        safe: bool,
        /// Without the window; open it later with view
        #[arg(long, alias = "no-viewer")]
        no_window: bool,
        /// On a copy of the disk that is thrown away when it stops
        #[arg(long)]
        temporary: bool,
    },
    /// Shut a VM down cleanly
    Down {
        name: String,
        /// Cut its power instead; unsaved work is lost
        #[arg(long)]
        force: bool,
    },
    /// Open a running VM's window again
    View {
        name: String,
        /// Close it instead; the VM runs on
        #[arg(long)]
        close: bool,
        /// Name the file with the times of its frames, and print its path
        #[arg(long, value_name = "NAME")]
        frame_log: Option<String>,
    },
    /// Save a picture of a VM's screen
    Shot {
        name: String,
        /// PNG; default: <name>-<time>.png, here
        file: Option<PathBuf>,
    },
    /// Make a VM
    Create {
        name: String,
        #[command(flatten)]
        sizes: Sizes,
        /// The disk's size in GiB; it grows up to that
        #[arg(long, value_name = "GIB")]
        disk: Option<u32>,
        /// An installer, as an ISO file
        #[arg(long)]
        iso: Option<PathBuf>,
    },
    /// Change a VM's settings, for its next start
    Set {
        name: String,
        #[command(flatten)]
        sizes: Sizes,
        /// An installer, as an ISO file, or "none"
        #[arg(long)]
        iso: Option<PathBuf>,
        /// Where its SSH answers on this computer, or "none"
        #[arg(long, value_name = "PORT")]
        ssh_port: Option<String>,
        /// Its setup is finished
        #[arg(long)]
        ready: bool,
    },
    /// Make the disk's present state the one that reset goes back to
    Checkpoint { name: String },
    /// Go back to the saved state; what changed since then is lost
    Reset {
        name: String,
        /// Don't ask
        #[arg(long)]
        yes: bool,
    },
    /// Delete a VM and its disk
    Delete {
        name: String,
        /// Keep the disk
        #[arg(long)]
        keep_disk: bool,
        /// Don't ask
        #[arg(long)]
        yes: bool,
    },
    /// Print a log of a VM's last start
    Logs {
        name: String,
        #[arg(value_parser = ["backend", "qemu", "viewer", "serial", "supervisor"], default_value = "supervisor")]
        part: String,
    },
    /// Can this computer run VMs?
    Host,
    /// Open a shell in a VM, or run a command there (needs set --ssh-port)
    #[command(disable_help_flag = true)]
    Ssh {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// In the repository: rebuild a NixOS guest with another desktop
    Switch { name: String, desktop: String },
    /// In the repository: run the tests (desklab test --help)
    #[command(disable_help_flag = true)]
    Test {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Args)]
struct Sizes {
    /// Processors
    #[arg(long)]
    cpus: Option<u32>,
    /// Memory in GiB
    #[arg(long, value_name = "GIB")]
    memory: Option<u32>,
    /// Video memory in MiB
    #[arg(long, value_name = "MIB")]
    video_memory: Option<u32>,
}

type Result<T = ()> = std::result::Result<T, String>;

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli.cmd) {
        eprintln!("desklab: {e}");
        std::process::exit(1);
    }
}

/// A problem, with the commands for what it offers.
fn text(p: &Problem, name: &str) -> String {
    use desklab_api::Action::*;
    let mut t = p.message.clone();
    for a in &p.actions {
        t += &match a {
            StartSafe => format!("\n  Without acceleration it still starts: desklab up --safe {name}"),
            Stop => format!("\n  To shut it down: desklab down {name}"),
            StopForce => format!("\n  To cut its power: desklab down --force {name}"),
            Start | Unknown => continue,
        };
    }
    t
}

fn run(cmd: Cmd) -> Result {
    let paths = Paths::find()?;
    let c = Client::at(&paths);
    let vm = |name: &str| c.get::<Vm>(&format!("vms/{name}")).map_err(|p| match p.code {
        Code::NotFound => {
            let all = c.get::<Vec<Vm>>("vms").unwrap_or_default();
            let names: Vec<_> = all.iter().map(|v| v.name.as_str()).collect();
            format!("{}; there are: {}", p.message, if names.is_empty() { "none yet (desklab create)".into() } else { names.join(", ") })
        }
        _ => p.message,
    });
    let post = |name: &str, what: &str, body: &body::Any| {
        let r: std::result::Result<Vm, Problem> = body.post(&c, &format!("vms/{name}/{what}"));
        r.map_err(|p| text(&p, name))
    };
    match cmd {
        Cmd::List => {
            let all: Vec<Vm> = c.get("vms").map_err(|p| p.message)?;
            if all.is_empty() { println!("no VMs yet: desklab create <name> --iso <installer>"); }
            for v in all {
                let disk = v.disk.as_ref().map_or("not made yet".into(), |d| format!("{:.1} GiB", d.used_gib));
                let ssh = v.settings.ssh_port.map_or(String::new(), |p| format!("  ssh port {p}"));
                let back = v.disk.as_ref().and_then(|d| d.checkpoint.as_ref()).map_or("", |_| "  resettable");
                println!("{:16} {:18} disk {disk:13}{ssh}{back}", v.name, state(&v));
                if let Some(p) = &v.problem { println!("{:16} {}", "", p.message.lines().next().unwrap_or("")); }
            }
        }
        Cmd::Host => {
            let h: Host = c.get("host").map_err(|p| p.message)?;
            println!("driver       {}", h.driver.message);
            println!("/dev/kvm     {}", if h.kvm { "ok" } else { "no access; is virtualization on, and are you in the group kvm?" });
            println!("libraries    {}", if h.libraries { "here" } else { "downloaded at the next start (about 500 MB)" });
            println!("processors   {}\nmemory       {} GiB\ndisk         {} GiB free", h.cpus, h.memory_mib / 1024, h.disk_free_gib);
            if !h.ready { return Err("VMs with acceleration can't start here".into()); }
        }
        Cmd::Up { name, safe, no_window, temporary } => {
            let v = vm(&name)?;
            if v.state == State::Running {
                println!("{name} is already running{}", if v.safe { " in safe mode" } else { "" });
                return Ok(());
            }
            let h: Host = c.get("host").map_err(|p| p.message)?;
            if !safe && h.driver.level == Level::Note { println!("note: {}", h.driver.message); }
            up(&c, &name, Start { safe, window: !no_window, temporary, env: session_env() })?;
        }
        Cmd::Down { name, force } => {
            if vm(&name)?.state == State::Off { println!("{name}: was not running"); return Ok(()); }
            post(&name, "stop", &body::Any::Stop(Stop { force }))?;
            // The service gives up after a minute, and says so.
            let v = wait(&c, &name, Duration::from_secs(100), |v| v.state == State::Off || v.state == State::Running && v.problem.is_some())?
                .ok_or(format!("{name} is still shutting down"))?;
            match v.problem.filter(|_| v.state != State::Off) {
                Some(p) => return Err(text(&p, &name)),
                None => println!("{name}: off"),
            }
        }
        Cmd::View { name, close, frame_log } => {
            if close {
                return c.delete(&format!("vms/{name}/window")).map_err(|p| text(&p, &name));
            }
            if vm(&name)?.window && frame_log.is_none() { println!("its window is already open"); return Ok(()); }
            // A log of its own needs a window of its own.
            if frame_log.is_some() { c.delete(&format!("vms/{name}/window")).map_err(|p| text(&p, &name))?; }
            post(&name, "window", &body::Any::Window(Window { env: session_env(), frame_log: frame_log.clone() }))?;
            if let Some(l) = frame_log { println!("{}", newest_log(&paths, &name, &l)?.display()); }
        }
        Cmd::Shot { name, file } => {
            vm(&name)?;
            let png = c.raw(&format!("vms/{name}/screenshot")).map_err(|p| text(&p, &name))?;
            let file = file.unwrap_or_else(|| format!("{name}-{}.png", std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()).into());
            std::fs::write(&file, png).map_err(|e| format!("{}: {e}", file.display()))?;
            println!("{}", file.display());
        }
        Cmd::Create { name, sizes, disk, iso } => {
            let mut new = Create::new(&name);
            // What a smaller computer has.
            let h: Host = c.get("host").map_err(|p| p.message)?;
            new.cpus = sizes.cpus.unwrap_or(new.cpus.min(h.cpus));
            new.memory_mib = sizes.memory.map_or(new.memory_mib, |g| g * 1024);
            new.video_memory_mib = sizes.video_memory.unwrap_or(new.video_memory_mib);
            new.disk_gib = disk.unwrap_or(new.disk_gib);
            new.iso = iso.map(|i| absolute(&i)).transpose()?;
            let has_iso = new.iso.is_some();
            c.post::<Vm>("vms", &new).map_err(|p| p.message)?;
            println!("{name}: made. To install a system in it:");
            if !has_iso { println!("  desklab set {name} --iso <installer.iso>"); }
            println!("  desklab up --safe {name}     install the system, then shut it down\n  \
                      desklab up --safe {name}     in it, open the disk DESKLAB and run: sudo bash install\n  \
                      desklab up {name}            with acceleration, from now on\n  \
                      desklab set {name} --ready --iso none");
        }
        Cmd::Set { name, sizes, iso, ssh_port, ready } => {
            let none = |s: &str| s == "none";
            let change = Change {
                cpus: sizes.cpus,
                memory_mib: sizes.memory.map(|g| g * 1024),
                video_memory_mib: sizes.video_memory,
                iso: iso.map(|i| if none(&i.to_string_lossy()) { Ok(None) } else { absolute(&i).map(Some) }).transpose()?,
                ssh_port: ssh_port.map(|p| if none(&p) { Ok(None) } else { p.parse().map(Some).map_err(|_| format!("{p} is not a port")) }).transpose()?,
                setup: ready.then_some(None),
            };
            if change == Change::default() { return Err("nothing to change; see desklab set --help".into()); }
            let v: Vm = c.patch(&format!("vms/{name}"), &change).map_err(|p| p.message)?;
            let s = v.settings;
            println!("{name}: {} processors, {} GiB of memory, {} MiB of video memory, installer {}, SSH {}{}", s.cpus, s.memory_mib / 1024,
                     s.video_memory_mib, s.iso.as_deref().unwrap_or("none"), s.ssh_port.map_or("off".into(), |p| format!("on port {p}")),
                     if v.state == State::Off { "" } else { " (from its next start)" });
        }
        Cmd::Checkpoint { name } => {
            post(&name, "checkpoint", &body::Any::None)?;
            saved(&c, &name)?;
            println!("{name}: saved; desklab reset {name} goes back to this");
        }
        Cmd::Reset { name, yes } => {
            let v = vm(&name)?;
            let Some(when) = v.disk.and_then(|d| d.checkpoint) else { return Err(format!("{name} has no saved state to go back to (desklab checkpoint)")) };
            if !yes { ask(&format!("This throws away everything changed in {name} since {when}."), &name)?; }
            post(&name, "reset", &body::Any::None)?;
            saved(&c, &name)?;
            println!("{name}: back to {when}");
        }
        Cmd::Delete { name, keep_disk, yes } => {
            if !vm(&name)?.removable { return Err(format!("{name} belongs to the repository; it can't be deleted here")); }
            if !yes { ask(&format!("This deletes {name}{}.", if keep_disk { " but keeps its disk" } else { " and everything on its disk" }), &name)?; }
            c.delete(&format!("vms/{name}?keep_disk={keep_disk}")).map_err(|p| p.message)?;
            println!("{name}: deleted");
        }
        Cmd::Logs { name, part } => {
            let log = c.raw(&format!("vms/{name}/logs/{part}")).map_err(|p| p.message)?;
            let _ = std::io::stdout().write_all(&log);
        }
        Cmd::Ssh { name, command } => return Err(ssh(&paths, &vm(&name)?, &command)),
        Cmd::Switch { name, desktop } => {
            let root = repository(&paths, "switch")?;
            let conf = std::fs::read_to_string(root.join(format!("guests/{name}.toml"))).unwrap_or_default();
            if !conf.lines().any(|l| l.trim() == "nixos = true") { return Err(format!("{name} has one desktop; only the repository's NixOS guests can switch")); }
            let mut all: Vec<_> = std::fs::read_dir(root.join("nix/desktops")).into_iter().flatten().flatten()
                .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".nix")?.to_owned())).collect();
            all.sort();
            if !all.contains(&desktop) { return Err(format!("desktops: {}", all.join(", "))); }
            if vm(&name)?.state != State::Running { return Err(format!("{name} is not running (desklab up {name})")); }
            return Err(exec(Command::new(root.join("scripts/nixos-deploy.sh")).arg(desktop).env("VM", name)));
        }
        Cmd::Test { args } => {
            let root = repository(&paths, "test")?;
            return Err(exec(Command::new("python3").arg("-I").arg(root.join("cli/checks.py")).args(args)));
        }
    }
    Ok(())
}

/// The requests' bodies, for one function that sends any of them.
mod body {
    use super::*;
    pub enum Any { None, Stop(Stop), Window(Window) }
    impl Any {
        pub fn post(&self, c: &Client, path: &str) -> std::result::Result<Vm, Problem> {
            match self {
                Any::None => c.post(path, &()),
                Any::Stop(b) => c.post(path, b),
                Any::Window(b) => c.post(path, b),
            }
        }
    }
}

fn state(v: &Vm) -> String {
    let s = match v.state {
        State::Off => "off",
        State::Starting => "starting",
        State::Running if v.safe => "safe mode",
        State::Running if v.temporary => "running (copy)",
        State::Running => "running",
        State::Stopping => "shutting down",
        State::Saving => "saving",
    };
    s.into()
}

/// Every change of one VM, from now on. The sender's thread ends with the program.
fn changes(c: &Client, name: &str) -> mpsc::Receiver<std::result::Result<Vm, Problem>> {
    let (tx, rx) = mpsc::channel();
    let (c, name) = (c.clone(), name.to_owned());
    std::thread::spawn(move || {
        // The service ends the connection when it is updated.
        for _ in 0..3 {
            let r = c.events(|e| match e {
                Event::Snapshot { vms, .. } => vms.into_iter().filter(|v| v.name == name).all(|v| tx.send(Ok(v)).is_ok()),
                Event::Vm(v) if v.name == name => tx.send(Ok(*v)).is_ok(),
                _ => true,
            });
            let Err(p) = r else { return };
            std::thread::sleep(Duration::from_millis(500));
            if tx.send(Err(p)).is_err() { return; }
        }
    });
    rx
}

/// The VM once `done`; none when that takes longer than `patience`.
fn wait(c: &Client, name: &str, patience: Duration, mut done: impl FnMut(&Vm) -> bool) -> Result<Option<Vm>> {
    let (rx, t0, mut lost) = (changes(c, name), Instant::now(), 0);
    while let Some(left) = patience.checked_sub(t0.elapsed()) {
        match rx.recv_timeout(left) {
            Ok(Ok(v)) => if done(&v) { return Ok(Some(v)); },
            Ok(Err(p)) => { lost += 1; if lost == 3 { return Err(p.message); } }
            Err(_) => break,
        }
    }
    Ok(None)
}

fn saved(c: &Client, name: &str) -> Result {
    match wait(c, name, Duration::from_secs(3600), |v| v.state == State::Off)?.and_then(|v| v.problem) {
        Some(p) => Err(text(&p, name)),
        None => Ok(()),
    }
}

/// Starts it, and says how far it comes: to the guest's first picture, or in safe mode to a
/// VM that runs.
fn up(c: &Client, name: &str, how: Start) -> Result {
    let safe = how.safe;
    c.post::<Vm>(&format!("vms/{name}/start"), &how).map_err(|p| text(&p, name))?;
    println!("{name}: starting");
    let (mut said, mut since, mut last) = (None, None, None);
    let t0 = Instant::now();
    // A download may come first; the guest's own time begins when it runs.
    let ended = wait(c, name, Duration::from_secs(3600), |v| {
        if v.progress != said {
            if let Some(p) = &v.progress { println!("{name}: {p}"); }
            said = v.progress.clone();
        }
        if v.state == State::Running { since.get_or_insert_with(Instant::now); }
        last = Some(v.clone());
        v.state == State::Off || v.problem.is_some() || v.state == State::Running && (safe || v.guest.as_ref().is_some_and(|g| g.first_frame == Some(true)))
            || since.is_some_and(|t| t.elapsed() > Duration::from_secs(90))
    })?;
    let v = ended.or(last).ok_or(format!("{name}: no news from the service"))?;
    if let Some(p) = &v.problem { return Err(text(p, name)); }
    if v.state == State::Off { return Err(format!("{name} was stopped during its start")); }
    if safe {
        println!("{name}: starts in QEMU's own window, without acceleration. Shut it down inside, or with desklab down {name}");
        return Ok(());
    }
    match v.guest {
        Some(g) if g.first_frame == Some(true) => println!("{name}: up in {:.0} s", t0.elapsed().as_secs_f64()),
        Some(g) if g.module => return Err(format!("{name} runs and its guest tools have connected, but there is no picture after 90 s.\n  \
            Its logs: desklab logs {name} serial")),
        _ => return Err(format!("{name} runs, but its guest tools have not connected after 90 s, so there is no picture.\n  \
            To install them: desklab down {name}, desklab up --safe {name}, and in the guest\n  \
            open the disk DESKLAB and run in a terminal there: sudo bash install")),
    }
    Ok(())
}

fn ask(what: &str, name: &str) -> Result {
    print!("{what}\nType its name to go on: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if line.trim() == name { Ok(()) } else { Err("nothing was changed".into()) }
}

fn absolute(p: &Path) -> Result<String> {
    let full = p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))?;
    full.into_os_string().into_string().map_err(|_| "the installer's path has characters that can't be passed on".into())
}

fn repository<'a>(p: &'a Paths, what: &str) -> Result<&'a Path> {
    p.root.as_deref().ok_or(format!("'desklab {what}' works only in desklab's repository"))
}

fn newest_log(p: &Paths, vm: &str, log: &str) -> Result<PathBuf> {
    [vm.to_owned(), format!("{vm}.test")].iter().filter_map(|n| std::fs::read_dir(p.logs(n, &p.run.join(n))).ok()).flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(&format!(".{log}.csv")))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok()).map(|e| e.path()).ok_or("its frame log is missing".into())
}

fn exec(c: &mut Command) -> String {
    let e = c.exec();
    format!("{}: {e}", c.get_program().to_string_lossy())
}

/// Only comes back when it fails.
fn ssh(paths: &Paths, v: &Vm, command: &[String]) -> String {
    let Some(port) = v.settings.ssh_port else {
        return format!("{0} has no SSH port: desklab set {0} --ssh-port 2210, and install an SSH server in it", v.name);
    };
    if v.state != State::Running { return format!("{} is not running (desklab up {0})", v.name); }
    let known = paths.home(&v.name).join("known_hosts");
    let mut c = Command::new("ssh");
    c.arg("-p").arg(port.to_string()).args(["-o", "StrictHostKeyChecking=accept-new", "-o", "ConnectTimeout=5", "-o", "LogLevel=ERROR"])
        .arg("-o").arg(format!("UserKnownHostsFile={}", known.display()));
    let user = std::env::var("GUSER").ok();
    if v.removable {
        if let Some(u) = user { c.args(["-l", &u]); }
    } else if let Some(k) = paths.key() { // the repository's own guests
        c.args(["-F", "/dev/null", "-o", "IdentitiesOnly=yes", "-l", user.as_deref().unwrap_or("user"), "-i"]).arg(k);
    }
    if !command.is_empty() { c.args(["-o", "BatchMode=yes"]); }
    exec(c.arg("127.0.0.1").args(command))
}
