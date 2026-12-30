//! The guest tools disk (desklab_gpu::disk), for a start.
use crate::config::Config;
use desklab_api::{Action, Code, Problem};
use desklab_gpu::disk::{self, Disk, Progress};

/// Safe mode is for when things are broken: the last disk made will do, or none.
pub fn for_start(cfg: &Config, safe: bool, progress: &Progress) -> Result<Option<Disk>, Problem> {
    match disk::iso(&cfg.gpu, progress) {
        Ok(d) => Ok(Some(d)),
        Err(_) if safe && !progress.cancelled() => Ok(disk::last(&cfg.gpu)),
        Err(e) => Err(Problem::new(Code::ToolsDiskFailed, format!("guest tools disk: {e}")).offer(&[Action::Start, Action::StartSafe])),
    }
}
