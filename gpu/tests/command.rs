//! The desklab-gpu command, with stand-ins for the backend and for NVIDIA's libraries.
use desklab_gpu::{disk, driver, files::Files};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Reports what a test puts in the file `say`; ends with the file `end`, as when QEMU does.
const BACKEND: &str = r#"#!/usr/bin/python3 -I
import os, socket, sys, time
arg = lambda n: sys.argv[sys.argv.index(n) + 1]
if arg("--caps") == "broken": sys.exit("no such capability")
status, run, keep = int(arg("--status-fd")), os.path.dirname(arg("--socket")), []
open(run + "/pid", "w").write(str(os.getpid()))
for n in ("--socket", "--present-socket"):
    s = socket.socket(socket.AF_UNIX); s.bind(arg(n)); keep.append(s)
said = 0
while not os.path.exists(run + "/end"):
    time.sleep(0.02)
    if os.path.exists(run + "/say"):
        t = open(run + "/say").read(); os.write(status, t[said:].encode()); said = len(t)
sys.exit(open(run + "/end").read() or None)
"#;
const USERSPACE: &str = r#"
import os, sys
print("downloading 10%", flush=True)
os.makedirs(sys.argv[3] + "/lib"); open(sys.argv[3] + "/lib/libGLX_nvidia.so.0", "w").write(sys.argv[2])
"#;

struct Setup { top: PathBuf }

impl Setup {
    /// The installed layout.
    fn new(name: &str) -> Setup {
        let top = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&top);
        for d in ["lib", "share/guest-tools", "share/module"] { fs::create_dir_all(top.join(d)).unwrap(); }
        for (f, text) in [("lib/vhost-user-nvgpu", BACKEND), ("lib/qemu-system-x86_64", ""), ("lib/desklab-viewer", ""),
                          ("share/guest-tools/install", ""), ("share/module/a.c", ""), ("share/guest-tools.nix", ""),
                          ("share/nvidia-userspace.py", USERSPACE), ("driver", "595.112.07\n"), ("info", "NVIDIA UNIX Open Kernel Module")] {
            // By another process: a file that we have open for writing can't be run by one that another test forks.
            let mut c = Command::new("install").args(["-m", "755", "/dev/stdin"]).arg(top.join(f)).stdin(Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
            assert!(c.wait().unwrap().success());
        }
        Setup { top }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_desklab-gpu"));
        c.args(args).arg("--cache").arg(self.top.join("cache")).current_dir(&self.top)
            .env("DESKLAB_GPU_LIB", self.top.join("lib")).env("DESKLAB_GPU_SHARE", self.top.join("share"))
            .env("DESKLAB_DRIVER_VERSION", self.top.join("driver")).env("DESKLAB_DRIVER_INFO", self.top.join("info"));
        c
    }

    fn says(&self, args: &[&str]) -> (bool, Vec<Value>) {
        let o = self.command(args).output().unwrap();
        (o.status.success(), String::from_utf8(o.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect())
    }

    fn files(&self) -> Files {
        let mut f = Files::repository(&self.top, &self.top);
        (f.installer, f.module, f.nixos) = (self.top.join("share/guest-tools"), self.top.join("share/module"), self.top.join("share/guest-tools.nix"));
        (f.userspace, f.cache, f.keep_all) = (self.top.join("share/nvidia-userspace.py"), self.top.join("cache"), false);
        (f.driver_version, f.driver_info) = (self.top.join("driver"), self.top.join("info"));
        f
    }
}

struct Run { child: Child, lines: std::io::Lines<BufReader<std::process::ChildStdout>> }

impl Run {
    fn new(s: &Setup, dir: &str) -> Run {
        let mut child = s.command(&["run", "--dir", dir, "--memory-mib", "2048"]).stdout(Stdio::piped()).spawn().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Run { child, lines }
    }
    /// The next event of a kind; the test's own time limit is the runner's.
    fn next(&mut self, kind: &str) -> Value {
        loop {
            let v: Value = serde_json::from_str(&self.lines.next().unwrap_or_else(|| panic!("it ended before {kind}")).unwrap()).unwrap();
            if v["event"] == kind { return v; }
            assert_ne!(v["event"], "error", "{v}");
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) }; // it ends its backend
        let _ = self.child.wait();
    }
}

#[test]
fn whether_it_can() {
    let s = Setup::new("check");
    let check = || s.says(&["check"]).1.remove(0);
    let v = check();
    assert_eq!((&v["driver"]["version"], &v["driver"]["level"]), (&"595.112.07".into(), &"ok".into()));
    // Where tests run without KVM, that is what it says.
    let kvm = fs::File::options().read(true).write(true).open("/dev/kvm").is_ok();
    assert_eq!((v["ready"].as_bool(), v["problem"]["code"].as_str()), (Some(kvm), (!kvm).then_some("no_kvm")));
    fs::write(s.top.join("driver"), "470.256.02").unwrap();
    assert_eq!(check()["problem"]["code"], "driver_unsupported");
    let (ok, v) = s.says(&["run", "--dir", "a", "--memory-mib", "2048"]);
    assert_eq!((ok, &v[0]["event"], &v[0]["code"]), (false, &"error".into(), &"driver_unsupported".into()));
    assert!(!s.top.join("a").exists());
}

#[test]
fn a_life() {
    if !Path::new("/dev/kvm").exists() { return; }
    let s = Setup::new("life");
    let mut r = Run::new(&s, "a");
    let ready = r.next("ready");
    let dir = s.top.join("a");
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    let args: Vec<&str> = ready["qemu"]["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    for want in ["size=2048M,share=on", "nvgpu.sock", "vhost-user-test-device-pci", "serial=desklab-tools"] {
        assert!(args.iter().any(|a| a.contains(want)), "no {want} in {args:?}");
    }
    assert!(Path::new(ready["viewer"]["args"][0].as_str().unwrap()).is_absolute());
    assert!(Path::new(ready["disk"].as_str().unwrap()).exists());
    // One VM per folder.
    let (_, v) = s.says(&["run", "--dir", "a", "--memory-mib", "2048"]);
    assert_eq!(v[0]["code"], "in_use");
    fs::write(dir.join("say"), "{\"event\":\"module\",\"protocol\":1,\"ours\":2}\n").unwrap();
    assert_eq!(r.next("guest")["module"], true);
    assert_eq!(r.next("problem")["code"], "protocol_mismatch");
    fs::write(dir.join("end"), "").unwrap();
    assert_eq!(r.next("ended")["reason"], "disconnected");
    assert!(r.child.wait().unwrap().success());
}

/// The caller must not take this for the end of its VM: here there never was one.
#[test]
fn stopped_by_a_signal() {
    if !Path::new("/dev/kvm").exists() { return; }
    let s = Setup::new("stopped");
    let mut r = Run::new(&s, "a");
    r.next("ready");
    unsafe { libc::kill(r.child.id() as i32, libc::SIGTERM) };
    assert_eq!(r.next("ended")["reason"], "stopped");
    assert!(r.child.wait().unwrap().success());
    assert!(!s.top.join("a/nvgpu.sock").exists());
    // Also while it still downloads.
    let slow = USERSPACE.replace("os.makedirs", "import time; time.sleep(60); os.makedirs");
    fs::write(s.top.join("share/nvidia-userspace.py"), slow).unwrap();
    fs::remove_dir_all(s.top.join("cache")).unwrap();
    let mut r = Run::new(&s, "b");
    while r.next("progress")["message"] != "downloading 10%" {}
    unsafe { libc::kill(r.child.id() as i32, libc::SIGTERM) };
    assert_eq!(r.next("ended")["reason"], "stopped");
}

/// The disk that `disk` writes is the caller's: newer ones leave it alone.
#[test]
fn an_exported_disk_stays() {
    let s = Setup::new("export");
    let export = |source: &str, to: &str| {
        fs::write(s.top.join("share/module/a.c"), source).unwrap();
        let (ok, v) = s.says(&["disk", "--output", to]);
        (ok, v.last().unwrap().clone())
    };
    let mine = s.top.join("mine.iso");
    let (ok, v) = export("1", "mine.iso");
    assert!(ok && v["event"] == "disk" && v["path"] == mine.to_str().unwrap(), "{v}");
    let first = fs::read(&mine).unwrap();
    assert!(first.len() > 2048);
    // Twice, as a disk in the cache goes when the next one is made.
    for n in ["2", "3"] { assert!(export(n, "other.iso").0); }
    assert!(fs::read(&mine).unwrap() == first && fs::read(s.top.join("other.iso")).unwrap() != first);
    // A VM that has the old one open keeps it.
    let mut open = fs::File::open(&mine).unwrap();
    assert!(export("4", "mine.iso").0);
    let mut old = vec![];
    std::io::Read::read_to_end(&mut open, &mut old).unwrap();
    assert!(old == first && fs::read(&mine).unwrap() != first);
    let (ok, v) = export("4", "nowhere/mine.iso");
    assert!(!ok && v["code"] == "tools_disk_failed", "{v}");
    let left = fs::read_dir(&s.top).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "new")).count();
    assert_eq!(left, 0);
    assert_eq!(s.command(&["disk"]).output().unwrap().status.code(), Some(2));
}

#[test]
fn a_backend_that_fails() {
    if !Path::new("/dev/kvm").exists() { return; }
    let s = Setup::new("fail");
    let (ok, v) = s.says(&["run", "--dir", "a", "--memory-mib", "2048", "--caps", "broken", "--no-disk"]);
    let v = v.last().unwrap();
    assert!(!ok && v["code"] == "start_failed" && v["message"].as_str().unwrap().contains("no such capability"), "{v}");
}

/// A manager may kill us outright; the backend goes too.
#[test]
fn nothing_stays_behind() {
    if !Path::new("/dev/kvm").exists() { return; }
    let s = Setup::new("killed");
    let mut r = Run::new(&s, "a");
    r.next("ready");
    let backend = Path::new("/proc").join(fs::read_to_string(s.top.join("a/pid")).unwrap());
    assert!(backend.exists());
    r.child.kill().unwrap();
    let t0 = std::time::Instant::now();
    while backend.exists() {
        assert!(t0.elapsed() < std::time::Duration::from_secs(5), "the backend is still there");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A newer disk doesn't take away the one that another VM uses.
#[test]
fn disks_in_use_stay() {
    let s = Setup::new("disks");
    let f = s.files();
    assert_eq!(driver::version(&f).as_deref(), Some("595.112.07"));
    let make = |source: &str| {
        fs::write(s.top.join("share/module/a.c"), source).unwrap();
        disk::iso(&f, &Default::default()).unwrap()
    };
    let (one, same) = (make("1"), make("1"));
    assert_eq!(one.path, same.path);
    let two = make("2");
    assert!(one.path.exists() && one.path != two.path);
    let first = one.path.clone();
    drop(one);
    drop(make("3"));
    assert!(first.exists(), "still held once");
    drop(same);
    let four = make("4");
    assert!(!first.exists() && two.path.exists() && four.path.exists());
    assert_eq!(fs::read_dir(f.cache.join("tools")).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "iso")).count(), 2);
}
