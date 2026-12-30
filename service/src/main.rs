//! desklab-service            serve the API until idle
//! desklab-service _run ...   one VM's supervisor; started by the service
//! desklab-service tools iso|module    for scripts: make the guest tools disk and print its
//!                                     path, or print the name of the module's source
use service::{config::Config, http::{End, Service}, supervisor, vm::Guest};
use desklab_gpu::disk;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |m: String| -> ! {
        eprintln!("desklab-service: {m}");
        std::process::exit(1)
    };
    let cfg = Config::from_env().unwrap_or_else(|e| fail(e));
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {}
        ["_run", name, flags @ ..] => {
            let g = Guest::open(&cfg, name, flags.contains(&"--temporary")).unwrap_or_else(|p| fail(p.message));
            std::process::exit(supervisor::run(&g, flags.contains(&"--safe"), !flags.contains(&"--no-window")));
        }
        ["tools", what @ ("iso" | "module")] => {
            let r = if *what == "iso" { disk::iso(&cfg.gpu, &Default::default()).map(|d| d.path.display().to_string()) } else { disk::module_id(&cfg.gpu) };
            return println!("{}", r.unwrap_or_else(|e| fail(format!("guest tools disk: {e}"))));
        }
        _ => fail("it takes no arguments; the desklab command is for people".into()),
    }
    // Held until the end: a second service must not take the first one's socket.
    let dir = cfg.socket.parent().unwrap_or(Path::new("."));
    let _lock = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)))
        .and_then(|()| service::sys::try_lock(&cfg.socket.with_extension("lock")))
        .unwrap_or_else(|e| fail(match e.kind() {
            std::io::ErrorKind::WouldBlock => "it is running already".into(),
            _ => format!("{}: {e}", dir.display()),
        }));
    let listener = given_socket().unwrap_or_else(|| {
        let _ = std::fs::remove_file(&cfg.socket);
        let l = UnixListener::bind(&cfg.socket).unwrap_or_else(|e| fail(format!("{}: {e}", cfg.socket.display())));
        let _ = std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o600));
        l
    });
    let (exe, socket) = (cfg.exe.clone(), listener.as_raw_fd());
    let result = tokio::runtime::Runtime::new().and_then(|rt| {
        let r = rt.block_on(async {
            listener.set_nonblocking(true)?;
            // A copy, so that the socket is still there for `renew`.
            Service::new(cfg).serve(tokio::net::UnixListener::from_std(listener.try_clone()?)?).await
        });
        rt.shutdown_background(); // a stop that waits for its guest doesn't hold us up
        r
    });
    match result {
        Ok(End::Idle) => {}
        Ok(End::Updated) => fail(format!("could not start the new version: {}", renew(&exe, socket))),
        Err(e) => fail(e.to_string()),
    }
}

/// Becomes the program that has replaced this one on disk. Clients that connect meanwhile wait
/// in the socket's queue. The lock goes with us, and the new one takes it first thing.
fn renew(exe: &Path, socket: i32) -> std::io::Error {
    let mut c = std::process::Command::new(exe);
    c.env("LISTEN_FDS", "1").env("LISTEN_PID", std::process::id().to_string());
    // To the same number dup2 does nothing, and the flag has to go by hand.
    unsafe { if socket == 3 { libc::fcntl(3, libc::F_SETFD, 0); } else { libc::dup2(socket, 3); } }
    c.exec()
}

/// The socket that systemd, or the version before us, listens on for us.
fn given_socket() -> Option<UnixListener> {
    let var = |n| std::env::var(n).ok()?.parse::<u32>().ok();
    if var("LISTEN_PID") != Some(std::process::id()) || var("LISTEN_FDS") != Some(1) { return None; }
    // Not for the programs we start.
    unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) };
    Some(unsafe { UnixListener::from_raw_fd(3) })
}
