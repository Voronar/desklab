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
        Config {
            paths,
            exe: exe.into(),
            stop_patience: Duration::from_secs(60),
            libraries_patience: std::env::var("DESKLAB_LIBRARIES_PATIENCE_MS").ok().and_then(|v| v.parse().ok())
                .map_or(desklab_gpu::status::PATIENCE, Duration::from_millis),
        }
    }

    pub fn from_env() -> Result<Config, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(Config::new(Paths::find()?, &exe))
    }

    /// The release of the driver that runs now.
    pub fn driver(&self) -> Option<String> {
        desklab_gpu::driver::version(&self.gpu)
    }
}
