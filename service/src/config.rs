//! Where things are. For now only the repository's own layout, shared with cli/vm.py.
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub root: PathBuf,
    /// This program: it is also the supervisor.
    pub exe: PathBuf,
    pub socket: PathBuf,
    /// The kernel's word on the NVIDIA driver; elsewhere in tests.
    pub driver_version: PathBuf,
    pub driver_info: PathBuf,
    /// A shutdown that takes longer than this has failed.
    pub stop_patience: Duration,
}

impl Config {
    pub fn repository(root: &Path, exe: &Path) -> Config {
        Config {
            root: root.into(),
            exe: exe.into(),
            socket: root.join("build/run/api.sock"),
            driver_version: "/sys/module/nvidia/version".into(),
            driver_info: "/proc/driver/nvidia/version".into(),
            stop_patience: Duration::from_secs(60),
        }
    }

    /// DESKLAB_ROOT, or the repository this program was built in.
    pub fn from_env() -> Result<Config, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let root = match std::env::var_os("DESKLAB_ROOT") {
            Some(r) => PathBuf::from(r),
            None => exe.ancestors().find(|p| p.join("guests").is_dir() && p.join("cli").is_dir())
                .ok_or("set DESKLAB_ROOT to desklab's repository")?.into(),
        };
        let mut c = Config::repository(&root, &exe);
        if let Some(s) = std::env::var_os("DESKLAB_SOCKET") {
            c.socket = s.into();
        }
        Ok(c)
    }

    pub fn guests(&self) -> PathBuf { self.root.join("guests") }
    /// Settings of the VMs made through the API.
    pub fn vms(&self) -> PathBuf { self.root.join("build/vms") }
    pub fn disks(&self) -> PathBuf { self.root.join("build/disks") }
    pub fn run(&self) -> PathBuf { self.root.join("build/run") }
    pub fn qemu(&self) -> PathBuf { self.root.join("build/qemu/qemu-system-x86_64") }
    pub fn qemu_img(&self) -> PathBuf { self.root.join("build/qemu/qemu-img") }
    pub fn backend(&self) -> PathBuf { self.root.join("build/target/release/vhost-user-nvgpu") }
    pub fn viewer(&self) -> PathBuf { self.root.join("build/target-viewer/release/desklab-viewer") }
    pub fn ovmf(&self, file: &str) -> PathBuf { Path::new("/usr/share/OVMF").join(file) }
}
