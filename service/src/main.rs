//! desklab-service            serve the API until idle
//! desklab-service _run ...   one VM's supervisor; started by the service
use service::{config::Config, http::Service, supervisor, vm::Guest};
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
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
        _ => fail("it takes no arguments; the desklab command is for people".into()),
    }
    // Held until the end: a second service must not take the first one's socket.
    let _lock;
    let listener = match from_systemd() {
        Some(l) => l,
        None => {
            let dir = cfg.socket.parent().unwrap_or(Path::new("."));
            let locked = std::fs::create_dir_all(dir)
                .and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)))
                .and_then(|()| service::sys::try_lock(&cfg.socket.with_extension("lock")));
            _lock = locked.unwrap_or_else(|e| fail(match e.kind() {
                std::io::ErrorKind::WouldBlock => "it is running already".into(),
                _ => format!("{}: {e}", dir.display()),
            }));
            let _ = std::fs::remove_file(&cfg.socket);
            let l = UnixListener::bind(&cfg.socket).unwrap_or_else(|e| fail(format!("{}: {e}", cfg.socket.display())));
            let _ = std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o600));
            l
        }
    };
    let result = tokio::runtime::Runtime::new().and_then(|rt| {
        let r = rt.block_on(async {
            listener.set_nonblocking(true)?;
            Service::new(cfg).serve(tokio::net::UnixListener::from_std(listener)?).await
        });
        rt.shutdown_background(); // a stop that waits for its guest doesn't hold us up
        r
    });
    if let Err(e) = result { fail(e.to_string()) }
}

/// The socket systemd listens on for us, if it started us.
fn from_systemd() -> Option<UnixListener> {
    let var = |n| std::env::var(n).ok()?.parse::<u32>().ok();
    if var("LISTEN_PID") != Some(std::process::id()) || var("LISTEN_FDS") != Some(1) { return None; }
    Some(unsafe { UnixListener::from_raw_fd(3) })
}
