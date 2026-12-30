//! Where things are (desklab_api::paths), and what tests change.
use desklab_api::paths::Paths;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub paths: Paths,
    /// This program: it is also the supervisor.
    pub exe: PathBuf,
    /// The kernel's word on the NVIDIA driver; elsewhere in tests.
    pub driver_version: PathBuf,
    pub driver_info: PathBuf,
    /// A shutdown that takes longer than this has failed.
    pub stop_patience: Duration,
    /// NVIDIA's libraries have this long to show up after a wrong release did.
    pub libraries_patience: Duration,
}

impl Deref for Config {
    type Target = Paths;
    fn deref(&self) -> &Paths { &self.paths }
}

impl Config {
    pub fn new(paths: Paths, exe: &Path) -> Config {
        let file = |var: &str, or: &str| std::env::var_os(var).map_or_else(|| or.into(), PathBuf::from);
        Config {
            paths,
            exe: exe.into(),
            // Also for trying what an update of the driver does, without one.
            driver_version: file("DESKLAB_DRIVER_VERSION", "/sys/module/nvidia/version"),
            driver_info: file("DESKLAB_DRIVER_INFO", "/proc/driver/nvidia/version"),
            stop_patience: Duration::from_secs(60),
            libraries_patience: Duration::from_millis(
                std::env::var("DESKLAB_LIBRARIES_PATIENCE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000)),
        }
    }

    pub fn from_env() -> Result<Config, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(Config::new(Paths::find()?, &exe))
    }

    /// The release of the driver that runs now.
    pub fn driver(&self) -> Option<String> {
        std::fs::read_to_string(&self.driver_version).ok().map(|v| v.trim().to_owned())
    }
}
