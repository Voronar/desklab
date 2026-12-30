//! `desklab-service _run <name>`: owns one VM's processes until QEMU exits, whatever happens to
//! the service. It starts them, notices when one fails, and stops the rest.
use crate::sys;
use crate::vm::{Guest, SOCKETS};
use desklab_api::{Action, Code, Problem};
use desklab_gpu::qemu::{self as gpu, option};
use desklab_gpu::status::{Mismatch, Watch};
use std::fs;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: i32) { STOP.store(true, Relaxed) }

pub fn run(g: &Guest, safe: bool, window: bool) -> i32 {
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(s, on_signal as extern "C" fn(i32) as libc::sighandler_t) };
    }
    let mut children = vec![];
    let result = supervise(g, safe, window, &mut children);
    // The viewer first: it writes its frame log on SIGINT.
    for (role, child) in children.iter_mut().rev() {
        stop(child, if *role == "viewer" { libc::SIGINT } else { libc::SIGTERM });
    }
    // One that the service opened later isn't our child.
    if let Some(p) = g.pid("viewer") {
        sys::end(p, libc::SIGINT, Duration::from_secs(5));
    }
    if g.temporary {
        let _ = fs::remove_file(&g.disk);
    }
    match result {
        Ok(()) => 0,
        Err(p) => {
            println!("{}", p.message);
            if !STOP.load(Relaxed) {
                // Clients see the real VM again once the temporary one is gone.
                if let (true, Ok(real)) = (g.temporary, Guest::open(&g.cfg, &g.name, false)) { real.set_problem(p.clone()); }
                g.set_problem(p);
            }
            1
        }
    }
}

fn stop(child: &mut Child, sig: i32) {
    if !matches!(child.try_wait(), Ok(None)) { return; }
    unsafe { libc::kill(child.id() as i32, sig) };
    let t0 = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if t0.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What keeps the guest from using the GPU, and what to do about it here.
fn mismatch(name: &str, m: Mismatch) -> Problem {
    match m {
        Mismatch::Protocol { guest, host } => Problem::new(Code::ProtocolMismatch, format!("{name}'s guest tools are {} than desklab (protocol {guest}, not {host}). \
            The guest builds the new ones by itself: wait two minutes, then shut it down and start it again. If this comes back, \
            start it in safe mode and run the installer on the disk DESKLAB", if guest < host { "older" } else { "newer" })),
        Mismatch::Libraries { guest, host } => Problem::new(Code::LibrariesMismatch, format!("{name} has the libraries of NVIDIA {guest}, but this computer runs \
            {host}, so its desktop can't use the GPU and the window may stay black. Shut it down, start it in safe mode and run the \
            installer on the disk DESKLAB there")),
    }.offer(&[Action::Stop])
}

fn supervise(g: &Guest, safe: bool, window: bool, children: &mut Vec<(&'static str, Child)>) -> Result<(), Problem> {
    for s in SOCKETS {
        let _ = fs::remove_file(g.run.join(s));
    }
    let rec = g.record();
    let qemu_log = g.log(&rec.tag, "qemu.log");
    // While the VM runs, no newer one may replace it.
    let _tools = rec.tools.as_ref().and_then(|t| sys::hold(t.as_ref()).ok());
    let sockets = g.sockets();
    for s in [&sockets.gpu, &sockets.present] { let _ = fs::remove_file(s); }
    let mut watch = None;
    if !safe {
        let (mut c, lines) = desklab_gpu::backend::command(&g.cfg.gpu, &sockets, &g.conf.caps, g.conf.vram_mib)
            .map_err(|e| Problem::new(Code::StartFailed, format!("backend: {e}")))?;
        start(g, "backend", &mut c, &["nvgpu.sock", "present.sock"], children)?;
        // Before QEMU: a client that sees the VM run sees this too.
        let w = Watch::new(lines, g.cfg.driver());
        let _ = g.edit(|rec| rec.guest = Some(w.guest.clone()));
        watch = Some(w);
    }
    start(g, "qemu", &mut qemu(g, safe, window, &rec), &["qmp.sock", "control.sock"], children)?;
    if window && !safe {
        match g.spawn("viewer", &mut g.viewer_command(&rec.tag, "viewer"), "viewer.log") {
            Ok(c) => children.push(("viewer", c)),
            Err(e) => println!("viewer: {e}"), // the VM runs; the window can be opened again
        }
    }
    let started = Instant::now();
    let mut lost: Option<Instant> = None;
    loop {
        let mut status = None;
        for (role, c) in children.iter_mut() {
            if let Ok(Some(s)) = c.try_wait() { // the others are reaped here too
                match *role {
                    "qemu" => status = Some(s),
                    "backend" => { lost.get_or_insert_with(Instant::now); }
                    _ => {}
                }
            }
        }
        if let Some(s) = status {
            println!("qemu: {s}");
            if s.success() || STOP.load(Relaxed) { return Ok(()); }
            let log = String::from_utf8_lossy(&sys::tail(&qemu_log, 600)).trim().to_owned();
            // It opens its sockets before it has looked at everything it was asked for.
            let (code, what) = if started.elapsed() < Duration::from_secs(3) { (Code::StartFailed, "did not start") } else { (Code::Crashed, "stopped unexpectedly") };
            return Err(Problem::new(code, format!("{} {what} ({s}). {log}", g.name)).offer(&[Action::Start, Action::StartSafe]));
        }
        if STOP.load(Relaxed) { return Ok(()); }
        if let Some(w) = watch.as_mut() {
            if w.read() { let _ = g.edit(|rec| rec.guest = Some(w.guest.clone())); }
            if let Some(m) = w.mismatch(g.cfg.libraries_patience) { g.set_problem(mismatch(&g.name, m)); }
        }
        // At a normal end the backend goes a moment before QEMU.
        if lost.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            lost = None;
            children.retain(|(role, _)| *role != "backend");
            g.set_problem(Problem::new(Code::GpuLost, format!("{} lost its GPU: the backend ended, and the picture stands still", g.name))
                .offer(&[Action::Stop, Action::StopForce]));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Starts a program and waits for the sockets that say it is ready.
fn start(g: &Guest, role: &'static str, cmd: &mut Command, sockets: &[&str], children: &mut Vec<(&'static str, Child)>) -> Result<(), Problem> {
    let fail = |m: String| Problem::new(Code::StartFailed, m).offer(&[Action::StartSafe]);
    let log = format!("{role}.log");
    let child = g.spawn(role, cmd, &log).map_err(|e| fail(format!("{role}: {e}")))?;
    children.push((role, child));
    let child = &mut children.last_mut().unwrap().1;
    let t0 = Instant::now();
    while !sockets.iter().all(|s| g.run.join(s).exists()) {
        if STOP.load(Relaxed) { return Err(fail("stopped during its start".into())); }
        let ended = !matches!(child.try_wait(), Ok(None));
        if ended || t0.elapsed() > Duration::from_secs(10) {
            let text = String::from_utf8_lossy(&sys::tail(&g.log(&g.record().tag, &log), 600)).trim().to_owned();
            return Err(fail(format!("{role} {}. {text}", if ended { "ended at once" } else { "is not ready after 10 s" })));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn qemu(g: &Guest, safe: bool, window: bool, rec: &crate::vm::Record) -> Command {
    let run = g.run.display();
    let mut c = Command::new(&g.cfg.gpu.qemu);
    if let Some(d) = &g.cfg.gpu.qemu_data { c.arg("-L").arg(d); }
    let mem = format!("{}G", g.conf.mem_gib);
    c.arg("-name").arg(format!("desklab-{}", g.name))
        .args(["-machine", &format!("q35,{}", gpu::MACHINE), "-accel", &format!("kvm,{}", gpu::ACCEL), "-cpu", "host"])
        .args(["-smp", &g.conf.cpus.to_string(), "-m", &mem])
        .args(gpu::memory(g.conf.mem_gib * 1024))
        .arg("-drive").arg(format!("if=pflash,format=raw,readonly=on,file={}", option(&g.cfg.ovmf("OVMF_CODE_4M.fd").display().to_string())))
        .arg("-drive").arg(format!("if=pflash,format=raw,file={}", option(&g.uefi_settings().display().to_string())))
        .args(["-vga", "none"]);
    if safe {
        // Closing the window would cut the guest's power, so it does nothing. Zooming would keep
        // the window at its first 640x480, and the guest takes its size from it.
        c.args(["-device", "virtio-vga", "-display",
                if window { "gtk,gl=off,zoom-to-fit=off,show-cursor=on,window-close=off" } else { "none" }]);
        // GTK would otherwise read and write the user's desktop settings.
        c.env("GSETTINGS_BACKEND", "memory");
    } else {
        c.args(gpu::gpu(&g.sockets())).args(["-display", "none"]);
    }
    c.args(["-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci"])
        .arg("-netdev").arg(match g.conf.port {
            0 => "user,id=n0".into(),
            port => format!("user,id=n0,hostfwd=tcp:127.0.0.1:{port}-:22"),
        })
        .args(["-device", "virtio-net-pci,netdev=n0"]);
    let disk = format!("file={},format=qcow2,discard=unmap", option(&g.disk.display().to_string()));
    if g.removable {
        // An empty disk can't start, so a new VM starts its installer, and afterwards the system.
        c.arg("-drive").arg(format!("{disk},if=none,id=disk")).args(["-device", "virtio-blk-pci,drive=disk,bootindex=1"]);
    } else {
        c.arg("-drive").arg(format!("{disk},if=virtio"));
    }
    if let Some(iso) = &g.conf.iso {
        c.arg("-drive").arg(format!("if=none,id=iso,file={},format=raw,media=cdrom,readonly=on", option(iso)))
            // One drive per connector; the guest tools disk gets the first.
            .args(["-device", "ide-cd,bus=ide.1,drive=iso,bootindex=2"]);
    }
    if let Some(iso) = &rec.tools {
        c.args(gpu::disk(iso.as_ref()));
    }
    // One client each: the viewer holds qmp.sock for input, control.sock is ours.
    for s in ["qmp.sock", "control.sock"] {
        c.arg("-qmp").arg(format!("unix:{run}/{s},server=on,wait=off"));
    }
    // For QEMU's agent in the guest, which shuts it down without asking the user there.
    c.args(["-device", "virtio-serial-pci"]).arg("-chardev").arg(format!("socket,id=agent,path={run}/agent.sock,server=on,wait=off"))
        .args(["-device", "virtserialport,chardev=agent,name=org.qemu.guest_agent.0"]);
    c.arg("-serial").arg(format!("file:{}", g.log(&rec.tag, "serial.log").display()));
    c
}
