//! The API of docs/api.md: HTTP and JSON on a Unix socket.
use crate::config::Config;
use crate::vm::{self, Guest};
use crate::{driver, sys};
use desklab_api::{Change, Code, Create, ErrorBody, Event, Host, Level, Problem, Start, State, Stop, Vm};
use http_body_util::{channel::Channel, combinators::BoxBody, BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{header, Method, Request, Response, StatusCode};
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UnixListener;
use tokio::sync::watch;

type Body = BoxBody<Bytes, Infallible>;
type Answer = Result<Response<Body>, (StatusCode, Problem)>;

/// Without VMs and clients the service ends after this long; systemd starts it again.
const IDLE: Duration = Duration::from_secs(600);
/// How often a client's view is compared with what is there. VMs also change without us.
const TICK: Duration = Duration::from_millis(500);

pub struct Service {
    cfg: Config,
    /// VMs that are being started, before there is a process to see.
    starting: Mutex<BTreeMap<String, Start>>,
    /// VMs whose disk is being worked on.
    saving: Mutex<BTreeSet<String>>,
    /// Counts up when we changed something, so that clients hear at once.
    changed: watch::Sender<u64>,
    listeners: AtomicUsize,
    last_used: Mutex<Instant>,
}

impl Service {
    pub fn new(cfg: Config) -> Arc<Service> {
        Arc::new(Service { cfg, starting: Mutex::default(), saving: Mutex::default(), changed: watch::Sender::new(0),
                           listeners: AtomicUsize::new(0), last_used: Mutex::new(Instant::now()) })
    }

    fn touch(&self) { self.changed.send_modify(|n| *n += 1) }

    fn host(&self) -> (Host, Option<Problem>) {
        let version = std::fs::read_to_string(&self.cfg.driver_version).ok().map(|v| v.trim().to_owned());
        let open = std::fs::read_to_string(&self.cfg.driver_info).is_ok_and(|t| t.contains("Open Kernel Module"));
        let (driver, problem) = driver::judge(version.as_deref(), open);
        let kvm = std::fs::File::options().read(true).write(true).open("/dev/kvm").is_ok();
        let host = Host { ready: kvm && driver.level != Level::Stop, max_running: 1, driver, kvm, cpus: sys::cpus(), memory_mib: sys::memory_mib(),
                          disk_free_gib: free_gib(&self.cfg.disks()) };
        (host, problem)
    }

    fn vm(&self, name: &str) -> Result<Vm, Problem> {
        let mut v = Guest::current(&self.cfg, name)?.view();
        if let Some(s) = self.starting.lock().unwrap().get(name) {
            if v.state == State::Off {
                (v.state, v.safe, v.temporary, v.problem) = (State::Starting, s.safe, s.temporary, None);
            }
        }
        if v.state == State::Off && self.saving.lock().unwrap().contains(name) { v.state = State::Saving; }
        Ok(v)
    }

    fn vms(&self) -> Vec<Vm> {
        vm::names(&self.cfg).iter().filter_map(|n| self.vm(n).ok()).collect()
    }

    fn start(self: &Arc<Self>, name: &str, req: Start) -> Result<Vm, (StatusCode, Problem)> {
        let conflict = |p| (StatusCode::CONFLICT, p);
        let g = Guest::open(&self.cfg, name, req.temporary).map_err(status)?;
        if !req.safe {
            if let Some(p) = self.host().1 { return Err(conflict(p)); }
        }
        if self.saving.lock().unwrap().contains(name) {
            return Err(conflict(Problem::new(Code::Invalid, format!("{name} is saving its state"))));
        }
        {
            let mut starting = self.starting.lock().unwrap();
            if let Some(other) = starting.keys().next() {
                return Err(conflict(if other == name { running(name) } else {
                    Problem::new(Code::OtherVmRunning, format!("{other} is starting; only one can run at a time"))
                }));
            }
            if let Some(other) = vm::active(&self.cfg) {
                return Err(conflict(if other.name == name { running(name) } else { vm::other_running(&other) }));
            }
            starting.insert(name.into(), req.clone());
        }
        if let Ok(real) = Guest::open(&self.cfg, name, false) { real.clear_problem(); }
        self.touch();
        let (me, name) = (self.clone(), name.to_owned());
        let answer = self.vm(&name).map_err(status)?;
        tokio::task::spawn_blocking(move || {
            // Clients look at the real one when nothing runs, so that is where a problem goes.
            if let Err(p) = g.start(req.safe, req.window) {
                if let Ok(real) = Guest::open(&me.cfg, &name, false) { real.set_problem(p); }
            }
            me.starting.lock().unwrap().remove(&name);
            me.touch();
        });
        Ok(answer)
    }

    fn stop(self: &Arc<Self>, name: &str, req: Stop) -> Result<Vm, (StatusCode, Problem)> {
        let g = Guest::current(&self.cfg, name).map_err(status)?;
        let state = self.vm(name).map_err(status)?.state;
        if matches!(state, State::Off | State::Saving) && !g.busy() {
            return Err((StatusCode::CONFLICT, Problem::new(Code::VmOff, format!("{name} is not running"))));
        }
        if state == State::Starting && !req.force {
            return Err((StatusCode::CONFLICT, Problem::new(Code::Invalid, format!("{name} is still starting"))
                .offer(&[desklab_api::Action::StopForce])));
        }
        if state == State::Stopping && !req.force {
            return self.vm(name).map_err(status); // as asked already
        }
        g.mark_stopping();
        self.touch();
        let me = self.clone();
        let answer = self.vm(name).map_err(status)?;
        tokio::task::spawn_blocking(move || {
            if req.force { g.kill() } else if let Err(p) = g.stop() { g.set_problem(p) }
            me.touch();
        });
        Ok(answer)
    }

    /// Work on a VM's disk that takes a while. The VM is off, or it is refused.
    fn on_disk(self: &Arc<Self>, name: &str, work: impl FnOnce(&Guest) -> Result<(), Problem> + Send + 'static) -> Result<Vm, (StatusCode, Problem)> {
        let g = Guest::open(&self.cfg, name, false).map_err(status)?;
        let state = self.vm(name).map_err(status)?.state;
        if state != State::Off || !self.saving.lock().unwrap().insert(name.into()) {
            return Err((StatusCode::CONFLICT, Problem::new(Code::VmRunning, format!("{name} is not off"))));
        }
        g.clear_problem();
        self.touch();
        let (me, name) = (self.clone(), name.to_owned());
        let answer = self.vm(&name).map_err(status)?;
        tokio::task::spawn_blocking(move || {
            if let Err(p) = work(&g) { g.set_problem(p); }
            me.saving.lock().unwrap().remove(&name);
            me.touch();
        });
        Ok(answer)
    }

    async fn route(self: &Arc<Self>, req: Request<Incoming>) -> Answer {
        let path = req.uri().path().to_owned();
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let method = req.method().clone();
        let (get, post) = (method == Method::GET, method == Method::POST);
        match parts.as_slice() {
            ["v1", "host"] if get => Ok(json(StatusCode::OK, &self.host().0)),
            ["v1", "vms"] if get => Ok(json(StatusCode::OK, &self.vms())),
            ["v1", "vms"] if post => {
                let body: Create = parse(req).await?;
                let g = vm::create(&self.cfg, &body).map_err(status)?;
                self.touch();
                Ok(json(StatusCode::CREATED, &g.view()))
            }
            ["v1", "vms", name] if method == Method::PATCH => {
                let body: Change = read(req).await?;
                Guest::open(&self.cfg, name, false).and_then(|g| g.change(&body)).map_err(status)?;
                self.touch();
                Ok(json(StatusCode::OK, &self.vm(name).map_err(status)?))
            }
            ["v1", "vms", name] if method == Method::DELETE => {
                let keep = match req.uri().query() {
                    None | Some("keep_disk=false") => false,
                    Some("keep_disk=true") => true,
                    Some(q) => return Err((StatusCode::BAD_REQUEST, Problem::new(Code::Invalid, format!("not known: {q}")))),
                };
                let state = self.vm(name).map_err(status)?.state;
                if state != State::Off {
                    return Err((StatusCode::CONFLICT, Problem::new(Code::VmRunning, format!("{name} is not off"))));
                }
                Guest::open(&self.cfg, name, false).and_then(|g| g.delete(keep)).map_err(status)?;
                self.touch();
                Ok(json(StatusCode::OK, &serde_json::json!({})))
            }
            ["v1", "vms", name, "checkpoint"] if post => self.on_disk(name, Guest::checkpoint).map(|v| json(StatusCode::ACCEPTED, &v)),
            ["v1", "vms", name, "reset"] if post && self.vm(name).map_err(status)?.disk.is_none_or(|d| d.checkpoint.is_none()) =>
                Err((StatusCode::CONFLICT, Problem::new(Code::Invalid, format!("{name} has no saved state to go back to")))),
            ["v1", "vms", name, "reset"] if post => self.on_disk(name, Guest::reset).map(|v| json(StatusCode::ACCEPTED, &v)),
            ["v1", "vms", name] if get => self.vm(name).map(|v| json(StatusCode::OK, &v)).map_err(status),
            ["v1", "vms", name, "start"] if post => {
                let body = read(req).await?;
                self.start(name, body).map(|v| json(StatusCode::ACCEPTED, &v))
            }
            ["v1", "vms", name, "stop"] if post => {
                let body = read(req).await?;
                self.stop(name, body).map(|v| json(StatusCode::ACCEPTED, &v))
            }
            ["v1", "vms", name, "window"] if post => {
                let g = Guest::current(&self.cfg, name).map_err(status)?;
                if self.vm(name).map_err(status)?.state != State::Running {
                    return Err((StatusCode::CONFLICT, Problem::new(Code::VmOff, format!("{name} is not running"))));
                }
                g.open_window().map_err(status)?;
                self.touch();
                Ok(json(StatusCode::OK, &self.vm(name).map_err(status)?))
            }
            ["v1", "vms", name, "logs", part] if get => {
                if !["backend", "qemu", "viewer", "serial", "supervisor"].contains(part) {
                    return Err(not_found());
                }
                let g = Guest::current(&self.cfg, name).map_err(status)?;
                let text = sys::tail(&g.log(&g.record().tag, &format!("{part}.log")), 1 << 20);
                Ok(answer(StatusCode::OK, "text/plain; charset=utf-8", text))
            }
            ["v1", "events"] if get => Ok(self.events()),
            _ => Err(not_found()),
        }
    }

    fn events(self: &Arc<Self>) -> Response<Body> {
        let (mut tx, body) = Channel::<Bytes, Infallible>::new(16);
        let me = self.clone();
        tokio::spawn(async move {
            me.listeners.fetch_add(1, Relaxed);
            let mut changed = me.changed.subscribe();
            let (mut host, mut vms) = (me.host().0, me.vms());
            let mut out = event(&Event::Snapshot { host: host.clone(), vms: vms.clone() });
            let mut quiet = Instant::now();
            loop {
                if !out.is_empty() {
                    if tx.send_data(std::mem::take(&mut out).into()).await.is_err() { break; }
                    quiet = Instant::now();
                }
                let _ = tokio::time::timeout(TICK, changed.changed()).await;
                let now = me.vms();
                for v in now.iter().filter(|v| !vms.contains(v)) {
                    out += &event(&Event::Vm(Box::new(v.clone())));
                }
                for v in vms.iter().filter(|v| !now.iter().any(|n| n.name == v.name)) {
                    out += &event(&Event::VmDeleted { name: v.name.clone() });
                }
                vms = now;
                let h = me.host().0;
                if h != host {
                    out += &event(&Event::Host(h.clone()));
                    host = h;
                }
                // A client that went away is only noticed by writing to it.
                if out.is_empty() && quiet.elapsed() > Duration::from_secs(15) { out += ":\n\n"; }
            }
            *me.last_used.lock().unwrap() = Instant::now();
            me.listeners.fetch_sub(1, Relaxed);
        });
        Response::builder().header(header::CONTENT_TYPE, "text/event-stream").header(header::CACHE_CONTROL, "no-store")
            .body(body.boxed()).unwrap()
    }

    fn idle(&self) -> bool {
        self.last_used.lock().unwrap().elapsed() > IDLE && self.listeners.load(Relaxed) == 0
            && self.starting.lock().unwrap().is_empty() && self.saving.lock().unwrap().is_empty() && vm::active(&self.cfg).is_none()
    }

    /// Serves until it has been idle for a while, or is told to end. VMs go on without it.
    pub async fn serve(self: Arc<Self>, listener: UnixListener) -> std::io::Result<()> {
        let me = unsafe { libc::geteuid() };
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            let stream = tokio::select! {
                s = listener.accept() => s?.0,
                _ = tick.tick() => { if self.idle() { return Ok(()); } continue }
                _ = term.recv() => return Ok(()),
                _ = tokio::signal::ctrl_c() => return Ok(()),
            };
            // The socket's mode keeps others out already.
            if stream.peer_cred().map(|c| c.uid()).ok() != Some(me) { continue; }
            let service = self.clone();
            tokio::spawn(async move {
                let handler = hyper::service::service_fn(|req| {
                    let s = service.clone();
                    async move {
                        *s.last_used.lock().unwrap() = Instant::now();
                        let r = s.route(req).await.unwrap_or_else(|(code, error)| json(code, &ErrorBody { error }));
                        Ok::<_, Infallible>(r)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(stream), handler).await;
            });
        }
    }
}

fn running(name: &str) -> Problem { Problem::new(Code::VmRunning, format!("{name} is running already")) }

fn not_found() -> (StatusCode, Problem) {
    (StatusCode::NOT_FOUND, Problem::new(Code::NotFound, "there is no such call; see docs/api.md"))
}

fn status(p: Problem) -> (StatusCode, Problem) {
    let s = match p.code {
        Code::NotFound => StatusCode::NOT_FOUND,
        Code::Invalid => StatusCode::BAD_REQUEST,
        Code::NameTaken | Code::VmRunning => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (s, p)
}

fn answer(code: StatusCode, kind: &str, body: Vec<u8>) -> Response<Body> {
    Response::builder().status(code).header(header::CONTENT_TYPE, kind).body(Full::from(body).boxed()).unwrap()
}

fn json(code: StatusCode, value: &impl Serialize) -> Response<Body> {
    answer(code, "application/json", serde_json::to_vec(value).unwrap())
}

/// A request's body; an empty one means the defaults.
async fn read<T: DeserializeOwned + Default>(req: Request<Incoming>) -> Result<T, (StatusCode, Problem)> {
    let body = body(req).await?;
    if body.is_empty() { return Ok(T::default()); }
    serde_json::from_slice(&body).map_err(|e| bad(e.to_string()))
}

async fn parse<T: DeserializeOwned>(req: Request<Incoming>) -> Result<T, (StatusCode, Problem)> {
    serde_json::from_slice(&body(req).await?).map_err(|e| bad(e.to_string()))
}

async fn body(req: Request<Incoming>) -> Result<Bytes, (StatusCode, Problem)> {
    Ok(Limited::new(req.into_body(), 64 << 10).collect().await.map_err(|e| bad(e.to_string()))?.to_bytes())
}

fn bad(m: String) -> (StatusCode, Problem) { (StatusCode::BAD_REQUEST, Problem::new(Code::Invalid, m)) }

/// As server-sent events have it: the name, and the rest as one line of JSON.
fn event(e: &Event) -> String {
    let v = serde_json::to_value(e).unwrap();
    format!("event: {}\ndata: {}\n\n", v["event"].as_str().unwrap(), v["data"])
}

fn free_gib(dir: &std::path::Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return 0 };
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut s) != 0 { return 0; }
        (s.f_bavail as u64 * s.f_frsize as u64) >> 30
    }
}
