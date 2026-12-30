//! What the service and its clients say to each other; described in docs/api.md.
//! Requests refuse fields they don't know, so a typo is an error. Answers may get new fields and
//! codes at any time, and clients ignore those they don't know.
pub mod client;
pub mod paths;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Off,
    Starting,
    Running,
    Stopping,
    /// Its disk is being saved as the state to go back to.
    Saving,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vm {
    pub name: String,
    pub state: State,
    /// What a long start is busy with, for people.
    #[serde(default)]
    pub progress: Option<String>,
    /// Without the NVIDIA driver and acceleration.
    pub safe: bool,
    /// Runs on a copy that is thrown away when it stops.
    pub temporary: bool,
    /// When it was started, RFC 3339; none while it is off.
    pub since: Option<String>,
    pub settings: Settings,
    pub disk: Option<Disk>,
    /// What the backend knows about the guest; none while it is off or in safe mode.
    pub guest: Option<Guest>,
    pub window: bool,
    /// Made through the API, so it can be deleted; the repository's test guests can't.
    pub removable: bool,
    /// What is left to do before a new VM is ready to use; none when it is.
    #[serde(default)]
    pub setup: Option<Setup>,
    pub problem: Option<Problem>,
}

/// The next step for a new VM. Clients lead people through them; the service only remembers
/// which one it is, and starts a VM in any way it is asked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setup {
    /// Install a system from the installer, in safe mode.
    Install,
    /// Install the guest tools from their disk, in safe mode.
    Tools,
    /// See that it works with acceleration.
    Accelerate,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub cpus: u32,
    pub memory_mib: u32,
    pub video_memory_mib: u32,
    pub ssh_port: Option<u16>,
    /// An installer in the virtual CD drive. The disk comes first when both can start.
    pub iso: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    pub size_gib: f64,
    /// On the host, with the state to go back to.
    pub used_gib: f64,
    /// When the state to go back to was made.
    pub checkpoint: Option<String>,
}

/// Since the VM was started; a restart inside the guest doesn't clear it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    /// The guest tools' kernel module has connected.
    #[serde(default)]
    pub module: bool,
    /// The version of the messages between that module and the backend.
    #[serde(default)]
    pub protocol: Option<u32>,
    /// The release of NVIDIA's libraries that programs there use: the host's as soon as one does.
    pub libraries: Option<String>,
    pub first_frame: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    DriverMissing,
    DriverUnsupported,
    DriverClosedModules,
    ToolsDiskFailed,
    OtherVmRunning,
    VmRunning,
    VmOff,
    Invalid,
    NameTaken,
    NotFound,
    StartFailed,
    StopTimeout,
    /// QEMU ended by itself with an error.
    Crashed,
    /// The GPU backend ended while the VM runs: the picture stands still.
    GpuLost,
    /// The guest's NVIDIA libraries are of another release than the host's driver.
    LibrariesMismatch,
    /// The guest's module and the backend don't speak the same version.
    ProtocolMismatch,
    NotEnoughDisk,
    Internal,
    /// Newer than this client.
    #[serde(other)]
    Unknown,
}

/// Something a client can offer as a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Start,
    StartSafe,
    Stop,
    StopForce,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub code: Code,
    /// For people.
    pub message: String,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl Problem {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Problem { code, message: message.into(), actions: vec![] }
    }
    pub fn offer(mut self, actions: &[Action]) -> Self {
        self.actions = actions.to_vec();
        self
    }
}

/// The body of every answer with a 4xx or 5xx status.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: Problem,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    /// Accelerated VMs can start.
    pub ready: bool,
    /// VMs that can run at the same time.
    pub max_running: u32,
    pub driver: Driver,
    pub kvm: bool,
    #[serde(default)]
    pub cpus: u32,
    pub memory_mib: u64,
    pub disk_free_gib: u64,
    /// NVIDIA's libraries for this driver are here. If not, the next start downloads them.
    #[serde(default)]
    pub libraries: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub version: Option<String>,
    pub level: Level,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    /// Untested; it may work.
    Note,
    /// Only safe mode works.
    Stop,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Start {
    pub safe: bool,
    pub window: bool,
    pub temporary: bool,
    /// See `session_env`.
    pub env: BTreeMap<String, String>,
}

/// What the window needs to know about the desktop it opens on. The service may have been
/// started from elsewhere, so clients send theirs along; what isn't listed here is refused.
/// DLP_* are the viewer's own switches, for tests.
pub const SESSION_ENV: [&str; 9] = ["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE", "XDG_ACTIVATION_TOKEN", "DBUS_SESSION_BUS_ADDRESS", "XCURSOR_THEME"];

pub fn is_session_env(name: &str) -> bool { SESSION_ENV.contains(&name) || name.starts_with("DLP_") }

pub fn session_env() -> BTreeMap<String, String> { std::env::vars().filter(|(k, _)| is_session_env(k)).collect() }

/// `POST /v1/vms/{name}/window`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Window {
    pub env: BTreeMap<String, String>,
    /// Names the file with the times of its frames; "viewer" if not given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_log: Option<String>,
}

impl Default for Start {
    fn default() -> Self {
        Start { safe: false, window: true, temporary: false, env: BTreeMap::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stop {
    /// Cut the power; unsaved work is lost.
    pub force: bool,
}

/// `POST /v1/vms`
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub name: String,
    #[serde(default = "Create::cpus")]
    pub cpus: u32,
    #[serde(default = "Create::memory_mib")]
    pub memory_mib: u32,
    #[serde(default = "Create::video_memory_mib")]
    pub video_memory_mib: u32,
    #[serde(default = "Create::disk_gib")]
    pub disk_gib: u32,
    #[serde(default)]
    pub iso: Option<String>,
}

impl Create {
    fn cpus() -> u32 { 8 }
    fn memory_mib() -> u32 { 8192 }
    fn video_memory_mib() -> u32 { 6144 }
    fn disk_gib() -> u32 { 64 }

    pub fn new(name: impl Into<String>) -> Self {
        Create { name: name.into(), cpus: Self::cpus(), memory_mib: Self::memory_mib(),
                 video_memory_mib: Self::video_memory_mib(), disk_gib: Self::disk_gib(), iso: None }
    }
}

/// `PATCH /v1/vms/{name}`: what is missing stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_memory_mib: Option<u32>,
    /// `null` takes the installer out.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "given")]
    pub iso: Option<Option<String>>,
    /// Where the guest's SSH answers on this computer; `null` for nowhere.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "given")]
    pub ssh_port: Option<Option<u16>>,
    /// `null` when it is ready to use.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "given")]
    pub setup: Option<Option<Setup>>,
}

/// Tells `null` from a missing field.
fn given<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// One of `GET /v1/events`. On the wire the name is the event's type and the rest its data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// Everything as it is now; always the first.
    Snapshot { host: Host, vms: Vec<Vm> },
    Vm(Box<Vm>),
    VmDeleted { name: String },
    Host(Host),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_have_defaults_and_refuse_typos() {
        assert_eq!(serde_json::from_str::<Start>("{}").unwrap(), Start::default());
        assert!(serde_json::from_str::<Start>(r#"{"save": true}"#).is_err());
        assert!(serde_json::from_str::<Stop>(r#"{"force": true}"#).unwrap().force);
        assert_eq!(serde_json::from_str::<Create>(r#"{"name": "a"}"#).unwrap(), Create::new("a"));
        let iso = |t| serde_json::from_str::<Change>(t).unwrap().iso;
        assert_eq!((iso("{}"), iso(r#"{"iso": null}"#)), (None, Some(None)));
        let setup = |t| serde_json::from_str::<Change>(t).unwrap().setup;
        assert_eq!((setup("{}"), setup(r#"{"setup": null}"#)), (None, Some(None)));
        assert_eq!(setup(r#"{"setup": "tools"}"#), Some(Some(Setup::Tools)));
    }

    #[test]
    fn an_older_client_reads_newer_answers() {
        let p: Problem =
            serde_json::from_str(r#"{"code": "moon_phase", "message": "m", "actions": ["dance"], "extra": 1}"#).unwrap();
        assert_eq!((p.code, p.actions), (Code::Unknown, vec![Action::Unknown]));
    }
}
