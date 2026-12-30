//! The API of docs/api.md: HTTP and JSON on a Unix socket.
use crate::config::Config;
use crate::vm::{self, Guest};
use crate::sys;
use desklab_gpu::disk::{self, Progress};
use desklab_gpu::driver::{self, Reason};
use desklab_api::{Action, Change, Code, Create, ErrorBody, Event, Host, Level, Problem, Start, State, Stop, Vm, Window};
use http_body_util::{channel::Channel, combinators::BoxBody, BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{header, Method, Request, Response, StatusCode};
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::os::unix::fs::MetadataExt;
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
    starting: Mutex<BTreeMap<String, (Start, Progress)>>,
    /// VMs whose disk is being worked on.
    saving: Mutex<BTreeSet<String>>,
    /// Counts up when we changed something, so that clients hear at once.
    changed: watch::Sender<u64>,
    listeners: AtomicUsize,
    last_used: Mutex<Instant>,
    /// Calls being answered, and what goes on after their answer.
    busy: AtomicUsize,
    /// Our program's file as it was when we started.
    program: Option<FileId>,
}

type FileId = (u64, u64, i64);

fn file_id(p: &std::path::Path) -> Option<FileId> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.dev(), m.ino(), m.mtime()))
}

/// Why `serve` came to an end.
pub enum End {
    Idle,
    /// Another version of this program has taken its place on disk.
    Updated,
}

struct Busy(Arc<Service>);

impl Busy {
    fn new(s: &Arc<Service>) -> Busy {
        s.busy.fetch_add(1, Relaxed);
        Busy(s.clone())
    }
}

impl Drop for Busy { fn drop(&mut self) { self.0.busy.fetch_sub(1, Relaxed); } }

impl Service {
    pub fn new(cfg: Config) -> Arc<Service> {
        Arc::new(Service { program: file_id(&cfg.exe), busy: AtomicUsize::new(0), cfg, starting: Mutex::default(), saving: Mutex::default(), changed: watch::Sender::new(0),
                           listeners: AtomicUsize::new(0), last_used: Mutex::new(Instant::now()) })
    }

    fn touch(&self) { self.changed.send_modify(|n| *n += 1) }

    fn host(&self) -> (Host, Option<Problem>) {
        let driver = driver::host(&self.cfg.gpu);
        let problem = driver.reason.map(|r| Problem::new(match r {
            Reason::Missing => Code::DriverMissing,
            Reason::ClosedModules => Code::DriverClosedModules,
            Reason::Unsupported | Reason::Unknown => Code::DriverUnsupported,
        }, driver.message.clone()).offer(&[Action::StartSafe]));
        let kvm = std::fs::File::options().read(true).write(true).open("/dev/kvm").is_ok();
        let libraries = driver.version.as_ref().is_some_and(|v| disk::libraries(&self.cfg.gpu, v).exists());
        let host = Host { ready: kvm && driver.level != Level::Stop, max_running: 1, driver, kvm, cpus: sys::cpus(), memory_mib: sys::memory_mib(),
                          disk_free_gib: sys::free_gib(&self.cfg.disks),
                          libraries };
        (host, problem)
    }

    fn vm(&self, name: &str) -> Result<Vm, Problem> {
        let mut v = Guest::current(&self.cfg, name)?.view();
        if let Some((s, p)) = self.starting.lock().unwrap().get(name) {
            if v.state == State::Off {
                (v.state, v.safe, v.temporary, v.problem) = (State::Starting, s.safe, s.temporary, None);
                v.progress = p.text.lock().unwrap().clone();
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
        vm::check_env(&req.env).map_err(status)?;
        let progress = Progress::default();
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
            starting.insert(name.into(), (req.clone(), progress.clone()));
        }
        if let Ok(real) = Guest::open(&self.cfg, name, false) { real.clear_problem(); }
        self.touch();
        let (me, name) = (self.clone(), name.to_owned());
        let answer = self.vm(&name).map_err(status)?;
        tokio::task::spawn_blocking(move || {
            // Clients look at the real one when nothing runs, so that is where a problem goes.
            if let Err(p) = g.start(&req, &progress) {
                if progress.cancelled() {} // as asked
                else if let Ok(real) = Guest::open(&me.cfg, &name, false) { real.set_problem(p); }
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
        // Before its processes run there is only a download to give up.
        let begun = self.starting.lock().unwrap().get(name).map(|(_, p)| p.clone());
        if let Some(p) = begun.filter(|_| !g.busy()) {
            p.cancel.store(true, Relaxed);
            return self.vm(name).map_err(status);
        }
        if state == State::Starting && !req.force {
            return Err((StatusCode::CONFLICT, Problem::new(Code::Invalid, format!("{name} is still starting"))
                .offer(&[Action::StopForce])));
        }
        if state == State::Stopping && !req.force {
            return self.vm(name).map_err(status); // as asked already
        }
        g.mark_stopping();
        self.touch();
        let busy = Busy::new(self);
        let me = self.clone();
        let answer = self.vm(name).map_err(status)?;
        tokio::task::spawn_blocking(move || {
            let _busy = busy;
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
                let cfg = self.cfg.clone();
                let g = blocking(move || vm::create(&cfg, &body)).await.map_err(status)?;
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
                let g = Guest::open(&self.cfg, name, false).map_err(status)?;
                blocking(move || g.delete(keep)).await.map_err(status)?;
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
            ["v1", "vms", name, "window" | "screenshot"] if self.vm(name).map_err(status)?.state != State::Running =>
                Err((StatusCode::CONFLICT, Problem::new(Code::VmOff, format!("{name} is not running")))),
            ["v1", "vms", name, "window"] if post || method == Method::DELETE => {
                let g = Guest::current(&self.cfg, name).map_err(status)?;
                if post {
                    let body: Window = read(req).await?;
                    vm::check_env(&body.env).and_then(|()| g.open_window(&body)).map_err(status)?;
                } else {
                    blocking(move || g.close_window()).await.map_err(status)?;
                }
                self.touch();
                Ok(json(StatusCode::OK, &self.vm(name).map_err(status)?))
            }
            ["v1", "vms", name, "screenshot"] if get => {
                let g = Guest::current(&self.cfg, name).map_err(status)?;
                Ok(answer(StatusCode::OK, "image/png", blocking(move || g.screenshot()).await.map_err(status)?))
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

    /// Only between two calls and while nothing is started, stopped or saved. Those who listen
    /// to events connect again.
    fn updated(&self) -> bool {
        // Not one that is still being written.
        let complete = |m: std::fs::Metadata| m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(2)));
        self.busy.load(Relaxed) == 0 && file_id(&self.cfg.exe).is_some_and(|f| self.program.is_some_and(|p| p != f))
            && std::fs::metadata(&self.cfg.exe).is_ok_and(complete)
            && self.starting.lock().unwrap().is_empty() && self.saving.lock().unwrap().is_empty()
    }

    /// Serves until it has been idle for a while, is replaced, or is told to end. VMs go on without it.
    pub async fn serve(self: Arc<Self>, listener: UnixListener) -> std::io::Result<End> {
        let me = unsafe { libc::geteuid() };
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            let stream = tokio::select! {
                s = listener.accept() => s?.0,
                _ = tick.tick() => {
                    if self.updated() { return Ok(End::Updated); }
                    if self.idle() { return Ok(End::Idle); }
                    continue
                }
                _ = term.recv() => return Ok(End::Idle),
                _ = tokio::signal::ctrl_c() => return Ok(End::Idle),
            };
            // The socket's mode keeps others out already.
            if stream.peer_cred().map(|c| c.uid()).ok() != Some(me) { continue; }
            let service = self.clone();
            tokio::spawn(async move {
                let handler = hyper::service::service_fn(|req| {
                    let s = service.clone();
                    async move {
                        *s.last_used.lock().unwrap() = Instant::now();
                        let _busy = Busy::new(&s);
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

/// Work that waits for other processes, away from the threads that serve everyone.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Problem> + Send + 'static) -> Result<T, Problem> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|e| Err(Problem::new(Code::Internal, e.to_string())))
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
