//! The service and its supervisor against stand-ins for QEMU, the backend and the viewer.
use desklab_api::{Action, Change, Code, Create, ErrorBody, Host, State, Vm};
use service::{config::Config, http::Service};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Answers on its control sockets like QEMU. A file in its run folder changes what it does:
/// `agent` has a guest agent, `deaf` ignores the power button, `broken` ends at once, `crash` ends it with an error later.
const QEMU: &str = r#"#!/usr/bin/python3 -I
import json, os, socket, sys, threading, time
socks = [a[5:].split(",")[0] for a in sys.argv if a.startswith("unix:")]
agent = [a.split("path=")[1].split(",")[0] for a in sys.argv if a.startswith("socket,id=agent")][0]
run = os.path.dirname(socks[0])
if os.path.exists(run + "/broken"): sys.exit("no such machine")
open(run + "/args", "w").write("\n".join(sys.argv))
def serve(path):
    s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen()
    while True:
        c, _ = s.accept(); f = c.makefile("rw")
        f.write('{"QMP": {}}\n'); f.flush()
        for line in f:
            f.write('{"event": "NOISE"}\n{"return": {}}\n'); f.flush()
            if json.loads(line)["execute"] == "system_powerdown" and not os.path.exists(run + "/deaf"): os._exit(0)
def guest(path):
    s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen()
    while True:
        c, _ = s.accept(); f = c.makefile("rw")
        for line in f:
            m = json.loads(line)
            if not os.path.exists(run + "/agent"): continue
            if m["execute"] == "guest-shutdown": print("asked the agent", flush=True); os._exit(0)
            f.write('{"return": 1}\n' + json.dumps({"return": m["arguments"]["id"]}) + "\n"); f.flush()
threading.Thread(target=guest, args=(agent,), daemon=True).start()
for p in socks: threading.Thread(target=serve, args=(p,), daemon=True).start()
while not os.path.exists(run + "/crash"): time.sleep(0.05)
sys.exit("it broke")
"#;
const BACKEND: &str = r#"#!/usr/bin/python3 -I
import os, socket, sys, time
keep, status = [], int(sys.argv[sys.argv.index("--status-fd") + 1])
for a in sys.argv:
    if a.endswith(".sock"): s = socket.socket(socket.AF_UNIX); s.bind(a); keep.append(s); run = os.path.dirname(a)
said = 0
while True:
    time.sleep(0.02)
    # What a test wants it to report.
    if os.path.exists(run + "/say"):
        t = open(run + "/say").read(); os.write(status, t[said:].encode()); said = len(t)
"#;

/// Takes as long as the file `slow` is there, and fails with `offline`.
const USERSPACE: &str = r#"
import os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
print("downloading 10%", flush=True)
while os.path.exists(here + "/slow"): time.sleep(0.02)
if os.path.exists(here + "/offline"): sys.exit("no network")
os.makedirs(sys.argv[3] + "/lib"); open(sys.argv[3] + "/lib/libGLX_nvidia.so.0", "w").write(sys.argv[2])
"#;

/// Writes a script through another process. If we had it open for writing ourselves, a process
/// that another test starts at that moment would inherit it, and running it would fail (ETXTBSY).
fn program(path: &Path, text: &str) {
    let mut c = std::process::Command::new("install").args(["-D", "-m", "755", "/dev/stdin"]).arg(path)
        .stdin(std::process::Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
}

struct Setup {
    cfg: Config,
}

impl Setup {
    fn new(name: &str) -> Setup {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&root);
        for d in ["guests", "cli", "build/disks", "build/run/a", "build/run/b", "guest-tools", "nix", "scripts", "ovmf", "upstream/virtio-nvgpu/driver"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let paths = desklab_api::paths::Paths::repository(&root, &root.join("build"));
        let mut cfg = Config::new(paths, Path::new(env!("CARGO_BIN_EXE_desklab-service")));
        (cfg.paths.gpu.driver_version, cfg.paths.gpu.driver_info) = (root.join("driver"), root.join("info"));
        cfg.stop_patience = Duration::from_secs(1);
        cfg.libraries_patience = Duration::from_millis(500); // two looks at the log
        fs::write(&cfg.gpu.driver_version, "595.112.07\n").unwrap();
        fs::write(&cfg.gpu.driver_info, "NVIDIA UNIX Open Kernel Module").unwrap();
        fs::write(root.join("nix/guest-tools.nix"), "").unwrap();
        fs::write(root.join("guest-tools/install"), "").unwrap();
        fs::write(root.join("upstream/virtio-nvgpu/driver/a.c"), "").unwrap();
        fs::write(root.join("scripts/nvidia-userspace.py"), USERSPACE).unwrap();
        for g in ["a", "b"] {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            fs::write(root.join(format!("guests/{g}.toml")), format!("disk = \"{g}.qcow2\"\nbase = \"base\"\nport = {port}\n")).unwrap();
            fs::write(root.join(format!("build/run/{g}/OVMF_VARS.fd")), "").unwrap();
        }
        program(&cfg.gpu.qemu, QEMU);
        program(&cfg.gpu.backend, BACKEND);
        // The real one (package qemu-utils), as what it does to disks matters.
        program(&cfg.gpu.qemu_img, "#!/bin/sh\nexec qemu-img \"$@\"\n");
        program(&cfg.gpu.viewer, "#!/bin/sh\nenv > \"$(dirname \"$1\")/viewer-env\"\nexec sleep 1000\n");
        program(&cfg.gpu.frame, "#!/bin/sh\n[ \"$2\" = glance ] && printf 'P6\\n1 1\\n255\\nabc' > \"$3\"\n");
        let s = Setup { cfg };
        s.qemu_img(&["create", "-q", "-f", "qcow2", "base", "1G"]);
        s.serve();
        s
    }

    /// Starts a service; a second call is as after a crash of the first.
    fn serve(&self) {
        let _ = fs::remove_file(&self.cfg.socket);
        let l = std::os::unix::net::UnixListener::bind(&self.cfg.socket).unwrap();
        l.set_nonblocking(true).unwrap();
        let cfg = self.cfg.clone();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                Service::new(cfg).serve(tokio::net::UnixListener::from_std(l).unwrap()).await
            })
        });
    }

    fn send(&self, method: &str, path: &str, body: &str) -> UnixStream {
        let mut s = UnixStream::connect(&self.cfg.socket).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "{method} /v1/{path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        s
    }

    fn call(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut text = String::new();
        self.send(method, path, body).read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().parse().unwrap(), body.into())
    }

    fn vm(&self, name: &str) -> Vm {
        let (code, body) = self.call("GET", &format!("vms/{name}"), "");
        assert_eq!(code, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    fn refused(&self, path: &str, body: &str) -> (u16, Code) {
        let (code, text) = self.call("POST", path, body);
        (code, serde_json::from_str::<ErrorBody>(&text).unwrap_or_else(|e| panic!("{e}: {code} {text}")).error.code)
    }

    fn until(&self, name: &str, state: State) -> Vm {
        let t0 = Instant::now();
        loop {
            let v = self.vm(name);
            if v.state == state { return v; }
            assert!(t0.elapsed() < Duration::from_secs(10), "{name} is {:?}, not {state:?}: {:?}", v.state, v.problem);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn start(&self, name: &str, body: &str) -> Vm {
        let (code, text) = self.call("POST", &format!("vms/{name}/start"), body);
        assert_eq!(code, 202, "{text}");
        assert_eq!(serde_json::from_str::<Vm>(&text).unwrap().state, State::Starting);
        self.until(name, State::Running)
    }

    fn qemu_img(&self, args: &[&str]) -> String {
        let out = std::process::Command::new(&self.cfg.gpu.qemu_img).args(args).current_dir(&self.cfg.disks).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into()
    }

    /// Fills the first 64 KiB of a VM's disk, as a guest would.
    fn write_disk(&self, disk: &str, byte: u8) {
        let raw = self.cfg.root.as_ref().unwrap().join("raw");
        fs::write(&raw, vec![byte; 65536]).unwrap();
        self.qemu_img(&["convert", "-n", "-f", "raw", "-O", "qcow2", raw.to_str().unwrap(), disk]);
    }

    fn read_disk(&self, disk: &str) -> u8 {
        let raw = self.cfg.root.as_ref().unwrap().join("raw");
        self.qemu_img(&["dd", "-f", "qcow2", "-O", "raw", "bs=65536", "count=1", &format!("if={disk}"), &format!("of={}", raw.display())]);
        fs::read(raw).unwrap()[100]
    }

    fn root(&self) -> &Path { self.cfg.root.as_ref().unwrap() }

    fn file(&self, path: &str) -> PathBuf { self.cfg.run.join(path) }

    fn procs(&self, dir: &str) -> std::collections::BTreeMap<String, (i32, u64)> {
        let v: serde_json::Value = serde_json::from_slice(&fs::read(self.file(dir).join("state.json")).unwrap()).unwrap();
        serde_json::from_value(v["procs"].clone()).unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        for dir in ["a", "a.test", "b", "new"] { // also after a failed test
            if self.file(dir).join("state.json").exists() {
                for p in self.procs(dir).values() { service::sys::signal(*p, libc::SIGKILL); }
            }
        }
    }
}

#[test]
fn a_life() {
    let s = Setup::new("life");
    let v = s.vm("a");
    assert_eq!((v.state, v.since, v.window, v.settings.memory_mib), (State::Off, None, false, 8192));
    let v = s.start("a", "");
    assert!(v.since.is_some() && !v.safe && !v.temporary && v.problem.is_none());
    let args = fs::read_to_string(s.file("a/args")).unwrap();
    assert!(args.contains("vhost-user-test-device-pci") && args.contains("build/tools/guest-tools-595.112.07-"), "{args}");
    // One at a time, and not twice.
    assert_eq!(s.refused("vms/a/start", ""), (409, Code::VmRunning));
    assert_eq!(s.refused("vms/b/start", ""), (409, Code::OtherVmRunning));
    // Its window can be closed and opened again.
    let t0 = Instant::now();
    while !s.vm("a").window { assert!(t0.elapsed() < Duration::from_secs(5)); }
    let viewer = s.procs("a")["viewer"];
    service::sys::end(viewer, libc::SIGTERM, Duration::from_secs(5));
    assert!(!s.vm("a").window);
    assert_eq!(s.call("POST", "vms/a/window", "").0, 200);
    assert!(s.vm("a").window);

    let procs = s.procs("a");
    assert_eq!(procs.len(), 4);
    assert_eq!(s.call("POST", "vms/a/stop", "").0, 202);
    let v = s.until("a", State::Off);
    assert_eq!(v.problem, None);
    for (role, p) in procs { assert!(!service::sys::alive(p), "{role} is left"); }
    assert_eq!(s.refused("vms/a/stop", ""), (409, Code::VmOff));
    assert_eq!(s.refused("vms/a/window", ""), (409, Code::VmOff));
    assert!(s.call("GET", "vms/a/logs/supervisor", "").1.contains("qemu: exit status: 0"));
}

#[test]
fn its_window_opens_where_the_client_is() {
    let s = Setup::new("window");
    assert_eq!(s.refused("vms/a/start", r#"{"env": {"LD_PRELOAD": "x"}}"#), (400, Code::Invalid));
    s.start("a", r#"{"env": {"WAYLAND_DISPLAY": "mine-1"}}"#);
    let shows = |want: &str| {
        let t0 = Instant::now();
        while !fs::read_to_string(s.file("a/viewer-env")).unwrap_or_default().lines().any(|l| l == want) {
            assert!(t0.elapsed() < Duration::from_secs(5), "no {want}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    shows("WAYLAND_DISPLAY=mine-1");
    assert_eq!(s.call("DELETE", "vms/a/window", "").0, 200);
    assert!(!s.vm("a").window);
    assert_eq!(s.refused("vms/a/window", r#"{"frame_log": "../x"}"#), (400, Code::Invalid));
    assert_eq!(s.call("POST", "vms/a/window", r#"{"env": {"WAYLAND_DISPLAY": "mine-2"}, "frame_log": "one"}"#).0, 200);
    shows("WAYLAND_DISPLAY=mine-2");
    let c = desklab_api::client::Client { socket: s.cfg.socket.clone(), service: None };
    assert!(c.raw("vms/a/screenshot").unwrap().starts_with(b"\x89PNG"));
    assert_eq!(c.raw("vms/b/screenshot").unwrap_err().code, Code::VmOff);
}

#[test]
fn a_long_download() {
    let s = Setup::new("download");
    let slow = s.root().join("scripts/slow");
    fs::write(&slow, "").unwrap();
    let progress = || {
        assert_eq!(s.call("POST", "vms/a/start", "").0, 202);
        let t0 = Instant::now();
        while s.vm("a").progress.as_deref() != Some("downloading 10%") { assert!(t0.elapsed() < Duration::from_secs(5)); }
    };
    // Given up: no problem to report, and nothing left in the way.
    progress();
    assert_eq!(s.refused("vms/b/start", ""), (409, Code::OtherVmRunning));
    assert_eq!(s.call("POST", "vms/a/stop", "").0, 202);
    assert_eq!(s.until("a", State::Off).problem, None);
    progress();
    fs::remove_file(slow).unwrap();
    s.until("a", State::Running);
    s.call("POST", "vms/a/stop", "");
    s.until("a", State::Off);
    // Without a network: the next release can't start, and says why.
    fs::write(s.root().join("scripts/offline"), "").unwrap();
    fs::write(&s.cfg.gpu.driver_version, "595.120.01").unwrap();
    s.call("POST", "vms/a/start", "");
    let p = s.until("a", State::Off).problem.expect("a problem");
    assert!(p.code == Code::ToolsDiskFailed && p.message.contains("no network") && p.actions.contains(&Action::StartSafe), "{p:?}");
}

/// Replaced on disk, as by an update: the same process becomes the new version, and a client
/// that calls meanwhile only waits.
#[test]
fn an_updated_service_takes_over() {
    let s = Setup::new("update");
    let c = desklab_api::client::Client { socket: s.root().join("own.sock"), service: None };
    let exe = s.root().join("service");
    // By another process, for the reason `program` gives.
    let copy = |to: &Path| assert!(std::process::Command::new("cp").arg(&s.cfg.exe).arg(to).status().unwrap().success());
    copy(&exe);
    let mut child = std::process::Command::new(&exe).env("DESKLAB_ROOT", s.root()).env("DESKLAB_SOCKET", &c.socket).spawn().unwrap();
    let t0 = Instant::now();
    while c.get::<Vec<Vm>>("vms").is_err() { assert!(t0.elapsed() < Duration::from_secs(5)); }
    program(&s.root().join("next"), "#!/bin/sh\necho $LISTEN_PID $$ $LISTEN_FDS > \"$DESKLAB_ROOT/took-over\"\nexec \"$DESKLAB_ROOT/again\"\n");
    copy(&s.root().join("again"));
    fs::rename(s.root().join("next"), &exe).unwrap();
    while !s.root().join("took-over").exists() { assert!(t0.elapsed() < Duration::from_secs(10)); std::thread::sleep(Duration::from_millis(20)); }
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 2);
    std::thread::sleep(Duration::from_millis(100));
    let pid = child.id();
    assert_eq!(fs::read_to_string(s.root().join("took-over")).unwrap().trim(), format!("{pid} {pid} 1"));
    assert!(child.try_wait().unwrap().is_none());
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn it_goes_on_without_the_service() {
    let s = Setup::new("alone");
    s.start("a", "");
    let t0 = Instant::now();
    while !s.vm("a").window { assert!(t0.elapsed() < Duration::from_secs(5)); } // the last to start
    let before = s.procs("a");
    s.serve();
    assert_eq!(s.vm("a").state, State::Running);
    assert_eq!(s.procs("a"), before);
    assert_eq!(s.call("POST", "vms/a/stop", "").0, 202);
    s.until("a", State::Off);
}

#[test]
fn a_guest_that_ignores_the_power_button() {
    let s = Setup::new("deaf");
    fs::write(s.file("a/deaf"), "").unwrap();
    s.start("a", "");
    s.call("POST", "vms/a/stop", "");
    assert_eq!(s.vm("a").state, State::Stopping);
    let v = s.until("a", State::Running);
    let p = v.problem.expect("a problem");
    assert_eq!((p.code, p.actions), (Code::StopTimeout, vec![Action::Stop, Action::StopForce]));
    assert_eq!(s.call("POST", "vms/a/stop", r#"{"force": true}"#).0, 202);
    assert_eq!(s.until("a", State::Off).problem, None);
}

/// Desktops that ask their user when the power button is pressed.
#[test]
fn the_agent_comes_before_the_power_button() {
    let s = Setup::new("agent");
    for f in ["a/deaf", "a/agent"] { fs::write(s.file(f), "").unwrap(); }
    s.start("a", "");
    s.call("POST", "vms/a/stop", "");
    assert_eq!(s.until("a", State::Off).problem, None);
    assert!(s.call("GET", "vms/a/logs/qemu", "").1.contains("asked the agent"));
}

#[test]
fn starts_that_fail() {
    let s = Setup::new("fail");
    // QEMU says why.
    fs::write(s.file("a/broken"), "").unwrap();
    assert_eq!(s.call("POST", "vms/a/start", "").0, 202);
    let p = s.until("a", State::Off).problem.expect("a problem");
    assert!(p.code == Code::StartFailed && p.message.contains("no such machine"), "{p:?}");
    let backend = s.procs("a")["backend"];
    assert!(!service::sys::alive(backend));
    // The next start forgets it.
    fs::remove_file(s.file("a/broken")).unwrap();
    assert_eq!(s.start("a", "").problem, None);
    // It ends by itself, later. Within the first seconds it counts as not started.
    std::thread::sleep(Duration::from_secs(3));
    fs::write(s.file("a/crash"), "").unwrap();
    let p = s.until("a", State::Off).problem.expect("a problem");
    assert!(p.code == Code::Crashed && p.message.contains("it broke"), "{p:?}");
}

#[test]
fn a_lost_backend_is_told() {
    let s = Setup::new("lost");
    s.start("a", "");
    service::sys::signal(s.procs("a")["backend"], libc::SIGKILL);
    let t0 = Instant::now();
    while s.vm("a").problem.is_none() {
        assert!(t0.elapsed() < Duration::from_secs(6));
        std::thread::sleep(Duration::from_millis(50));
    }
    let v = s.vm("a");
    assert_eq!((v.state, v.problem.unwrap().code), (State::Running, Code::GpuLost));
}

#[test]
fn an_unsupported_driver_leaves_safe_mode() {
    let s = Setup::new("safe");
    fs::write(&s.cfg.gpu.driver_version, "470.256.02").unwrap();
    let host: Host = serde_json::from_str(&s.call("GET", "host", "").1).unwrap();
    assert!(!host.ready);
    let (code, text) = s.call("POST", "vms/a/start", "");
    let e = serde_json::from_str::<ErrorBody>(&text).unwrap().error;
    assert_eq!((code, e.code, e.actions), (409, Code::DriverUnsupported, vec![Action::StartSafe]));
    fs::write(s.root().join("scripts/offline"), "").unwrap();
    let v = s.start("a", r#"{"safe": true}"#);
    assert!(v.safe && v.window && !s.procs("a").contains_key("backend"));
    assert!(fs::read_to_string(s.file("a/args")).unwrap().contains("virtio-vga"));
}

#[test]
fn a_temporary_one_leaves_nothing() {
    let s = Setup::new("temp");
    let v = s.start("a", r#"{"temporary": true, "window": false}"#);
    assert!(v.temporary && !v.window);
    let copy = s.cfg.disks.join("a.test.qcow2");
    assert!(copy.exists());
    s.call("POST", "vms/a/stop", "");
    assert!(!s.until("a", State::Off).temporary);
    assert!(!copy.exists());
}

#[test]
fn bad_requests() {
    let s = Setup::new("bad");
    assert_eq!(s.refused("vms/nobody/start", ""), (404, Code::NotFound));
    assert_eq!(s.refused("vms/..%2fa/start", ""), (404, Code::NotFound));
    assert_eq!(s.refused("vms/a/start", r#"{"save": true}"#), (400, Code::Invalid));
    assert_eq!(s.refused("vms/a/start", "{"), (400, Code::Invalid));
    assert_eq!(s.refused("nothing", ""), (404, Code::NotFound));
    assert_eq!(s.call("GET", "vms/a/logs/..", "").0, 404);
}

#[test]
fn events_tell_everything() {
    let s = Setup::new("events");
    let (tx, rx) = std::sync::mpsc::channel();
    let stream = s.send("GET", "events", "");
    std::thread::spawn(move || {
        let mut name = String::new();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            if let Some(n) = line.strip_prefix("event: ") { name = n.into(); }
            if let Some(d) = line.strip_prefix("data: ") {
                let _ = tx.send((name.clone(), serde_json::from_str::<serde_json::Value>(d).unwrap()));
            }
        }
    });
    let next = || rx.recv_timeout(Duration::from_secs(8)).expect("an event");
    let (name, data) = next();
    assert_eq!((name.as_str(), data["vms"].as_array().unwrap().len()), ("snapshot", 2));
    let state = |want: &str| while { let (n, d) = next(); n != "vm" || d["state"] != want } {};
    s.start("a", "");
    state("running");
    s.call("POST", "vms/a/stop", "");
    state("off");
    fs::remove_file(s.cfg.guests().unwrap().join("b.toml")).unwrap();
    while next() != ("vm_deleted".into(), serde_json::json!({"name": "b"})) {}
}

#[test]
fn the_shared_client() {
    let s = Setup::new("client");
    let c = desklab_api::client::Client { socket: s.cfg.socket.clone(), service: None };
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 2);
    assert_eq!(c.get::<Vm>("vms/nobody").unwrap_err().code, Code::NotFound);
    let mut seen = vec![];
    c.events(|e| {
        match e {
            desklab_api::Event::Snapshot { vms, .. } => {
                assert_eq!(vms.len(), 2);
                c.post::<Vm>("vms/a/start", &desklab_api::Start::default()).unwrap();
            }
            desklab_api::Event::Vm(v) if v.name == "a" => {
                seen.push(v.state);
                return v.state != State::Running && v.problem.is_none();
            }
            _ => {}
        }
        true
    }).unwrap();
    seen.dedup(); // what a start is doing also makes events
    assert_eq!(seen, [State::Starting, State::Running]);
}

/// The client starts the real program, which finds everything through DESKLAB_ROOT.
#[test]
fn the_client_starts_the_service() {
    let s = Setup::new("ondemand");
    let c = desklab_api::client::Client { socket: s.root().join("own.sock"), service: Some(s.root().join("svc")) };
    program(c.service.as_ref().unwrap(), &format!("#!/bin/sh\nexport DESKLAB_ROOT={} DESKLAB_SOCKET={}\necho $$ > {0}/pid\nexec {}\n",
        s.root().display(), c.socket.display(), s.cfg.exe.display()));
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 2);
    assert_eq!(fs::metadata(&c.socket).unwrap().permissions().mode() & 0o777, 0o600);
    let pid: i32 = fs::read_to_string(s.root().join("pid")).unwrap().trim().parse().unwrap();
    // A second one leaves the first alone.
    let again = std::process::Command::new(c.service.as_ref().unwrap()).output().unwrap();
    assert!(!again.status.success() && String::from_utf8_lossy(&again.stderr).contains("running already"));
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 2);
    unsafe { libc::kill(pid, libc::SIGTERM) };
}

#[test]
fn a_new_one() {
    let s = Setup::new("new");
    let c = desklab_api::client::Client { socket: s.cfg.socket.clone(), service: None };
    let iso = s.root().join("an, installer.iso");
    fs::write(&iso, "").unwrap();
    let iso = iso.to_str().unwrap().to_owned();
    let want = Create { cpus: 1, memory_mib: 2048, disk_gib: 10, iso: Some(iso.clone()), ..Create::new("new") };
    let v: Vm = c.post("vms", &want).unwrap();
    assert!(v.removable && v.state == State::Off && v.settings.iso == Some(iso.clone()) && v.settings.ssh_port.is_none());
    assert_eq!(v.disk.unwrap().size_gib, 10.0);
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 3);
    s.start("new", r#"{"safe": true}"#);
    let args = fs::read_to_string(s.file("new/args")).unwrap();
    assert!(args.contains("an,, installer.iso") && args.contains("drive=disk,bootindex=1") && args.contains("bus=ide.1,drive=iso") && !args.contains("hostfwd"), "{args}");
    // While it runs: its settings can change, for the next start; its disk can't.
    let v: Vm = c.patch("vms/new", &Change { memory_mib: Some(3072), iso: Some(None), ..Change::default() }).unwrap();
    assert_eq!((v.settings.memory_mib, v.settings.iso, v.settings.cpus), (3072, None, 1));
    for path in ["vms/new/checkpoint", "vms/a/checkpoint"] {
        let r = c.post::<Vm>(path, &());
        assert_eq!(r.is_ok(), path.contains("/a/"), "{r:?}");
    }
    // How far its setup is stays with it, whoever asks.
    assert_eq!(v.setup, Some(desklab_api::Setup::Install));
    let step = |setup| c.patch::<Vm>("vms/new", &Change { setup: Some(setup), ..Change::default() });
    assert_eq!(step(Some(desklab_api::Setup::Tools)).unwrap().setup, Some(desklab_api::Setup::Tools));
    assert_eq!(c.patch::<Vm>("vms/new", &Change { cpus: Some(1), ..Change::default() }).unwrap().setup, Some(desklab_api::Setup::Tools));
    assert_eq!(step(Some(desklab_api::Setup::Unknown)).unwrap_err().code, Code::Invalid);
    assert_eq!(step(None).unwrap().setup, None);
    assert!(!fs::read_to_string(s.cfg.vms.join("new.toml")).unwrap().contains("setup"));
    assert_eq!(s.vm("a").setup, None);
    assert_eq!(c.delete("vms/new").unwrap_err().code, Code::VmRunning);
    s.call("POST", "vms/new/stop", "");
    s.until("new", State::Off);
    c.delete("vms/new").unwrap();
    assert_eq!(c.get::<Vm>("vms/new").unwrap_err().code, Code::NotFound);
    assert!(!s.cfg.disks.join("new.qcow2").exists() && !s.file("new").exists());
}

#[test]
fn what_the_guest_has() {
    let s = Setup::new("guest");
    let saw = |want: (bool, bool)| {
        let t0 = Instant::now();
        loop {
            let g = s.vm("a").guest.expect("no report");
            let got = (g.module, g.first_frame == Some(true));
            if got == want { return; }
            assert!(t0.elapsed() < Duration::from_secs(5), "{got:?}, not {want:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert_eq!(s.start("a", "{}").guest.map(|g| g.module), Some(false));
    let say = |t: &str| write!(fs::File::options().create(true).append(true).open(s.file("a/say")).unwrap(), "{t}").unwrap();
    say(r#"{"event":"module","proto"#);
    std::thread::sleep(Duration::from_millis(400));
    saw((false, false)); // half a line
    say("col\":1,\"ours\":1}\n{\"event\":\"news\"}\nnonsense\n");
    saw((true, false));
    say("{\"event\":\"first_frame\"}\n");
    saw((true, true));
    s.call("POST", "vms/a/stop", "");
    assert_eq!(s.until("a", State::Off).guest, None);
    // The versions: one that fits says nothing, and one that doesn't is a problem.
    fs::remove_file(s.file("a/say")).unwrap();
    let problem = |lines: &str| {
        s.start("a", "{}");
        say(lines);
        let t0 = Instant::now();
        while s.vm("a").problem.is_none() && t0.elapsed() < Duration::from_millis(1500) { std::thread::sleep(Duration::from_millis(20)); }
        let v = s.vm("a");
        s.call("POST", "vms/a/stop", "");
        s.until("a", State::Off);
        fs::remove_file(s.file("a/say")).unwrap();
        let g = v.guest.unwrap();
        (v.problem.map(|p| p.code), g.protocol, g.libraries.unwrap_or_default())
    };
    let p = |theirs, ours| format!("{{\"event\":\"module\",\"protocol\":{theirs},\"ours\":{ours}}}\n");
    let l = |v: &str| format!("{{\"event\":\"libraries\",\"version\":\"{v}\"}}\n");
    let (host, older) = (l("595.112.07"), l("595.104.02"));
    assert_eq!(problem(&(p(1, 1) + &host)), (None, Some(1), "595.112.07".into()));
    assert_eq!(problem(&p(1, 2)), (Some(Code::ProtocolMismatch), Some(1), "".into()));
    assert_eq!(problem(&older), (Some(Code::LibrariesMismatch), None, "595.104.02".into()));
    assert_eq!(problem(&(older.clone() + &host)), (None, None, "595.112.07".into()));
    assert_eq!(problem(&(host + &l("580.178.04"))), (None, None, "595.112.07".into()));
    // From the start again, and nothing in safe mode.
    s.start("a", "{}");
    saw((false, false));
    s.call("POST", "vms/a/stop", "");
    s.until("a", State::Off);
    assert_eq!(s.start("a", r#"{"safe": true}"#).guest, None);
}

#[test]
fn what_cannot_be_made() {
    let s = Setup::new("invalid");
    let c = desklab_api::client::Client { socket: s.cfg.socket.clone(), service: None };
    let code = |c2: Create| c.post::<Vm>("vms", &c2).unwrap_err().code;
    for name in ["", "A", "../a", "a b", &"x".repeat(33)] { assert_eq!(code(Create::new(name)), Code::Invalid, "{name}"); }
    assert_eq!(code(Create { cpus: 0, ..Create::new("x") }), Code::Invalid);
    assert_eq!(code(Create { memory_mib: 2500, cpus: 1, ..Create::new("x") }), Code::Invalid);
    assert_eq!(code(Create { iso: Some("/nothing.iso".into()), cpus: 1, ..Create::new("x") }), Code::Invalid);
    let small = |n: &str| Create { cpus: 1, memory_mib: 2048, ..Create::new(n) };
    assert_eq!(code(small("a")), Code::NameTaken);
    // A disk that was kept, and a folder that isn't a VM's, stay as they are.
    fs::write(s.cfg.disks.join("kept.qcow2"), "precious").unwrap();
    assert_eq!(code(small("kept")), Code::NameTaken);
    assert_eq!(fs::read_to_string(s.cfg.disks.join("kept.qcow2")).unwrap(), "precious");
    fs::create_dir(s.file("screen")).unwrap();
    assert_eq!(code(small("screen")), Code::NameTaken);
    assert_eq!(c.get::<Vec<Vm>>("vms").unwrap().len(), 2);
    // Those of the repository can be changed, but not deleted.
    assert_eq!(c.delete("vms/a").unwrap_err().code, Code::Invalid);
    fs::write(s.cfg.guests().unwrap().join("a.toml"), "# mine\ndisk = \"a.qcow2\"\n").unwrap();
    c.patch::<Vm>("vms/a", &Change { cpus: Some(1), ..Change::default() }).unwrap();
    assert_eq!(fs::read_to_string(s.cfg.guests().unwrap().join("a.toml")).unwrap(), "# mine\ndisk = \"a.qcow2\"\ncpus = 1\n");
}

#[test]
fn going_back() {
    let s = Setup::new("back");
    let c = desklab_api::client::Client { socket: s.cfg.socket.clone(), service: None };
    let act = |what: &str| {
        assert_eq!(c.post::<Vm>(&format!("vms/new/{what}"), &()).unwrap().state, State::Saving);
        assert_eq!(s.until("new", State::Off).problem, None);
    };
    let made = c.post::<Vm>("vms", &Create { cpus: 1, memory_mib: 2048, ..Create::new("new") }).unwrap();
    assert_eq!(made.disk.unwrap().checkpoint, None);
    assert_eq!(c.post::<Vm>("vms/new/reset", &()).unwrap_err().code, Code::Invalid);
    s.write_disk("new.qcow2", 1);
    act("checkpoint");
    assert!(s.vm("new").disk.unwrap().checkpoint.is_some());
    s.write_disk("new.qcow2", 2);
    act("reset");
    assert_eq!(s.read_disk("new.qcow2"), 1);
    // Saved again, over the first.
    s.write_disk("new.qcow2", 3);
    act("checkpoint");
    s.write_disk("new.qcow2", 4);
    assert_eq!(s.read_disk("new.qcow2"), 4);
    act("reset");
    assert_eq!(s.read_disk("new.qcow2"), 3);
    // Deleted, but the disk is kept, with the part it builds on.
    assert_eq!(s.call("DELETE", "vms/new?keep_disk=maybe", "").0, 400);
    c.delete("vms/new?keep_disk=true").unwrap();
    assert_eq!(s.read_disk("new.qcow2"), 3);
}
