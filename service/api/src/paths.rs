//! Where everything is: the programs, and what belongs to the user's VMs. Two layouts:
//! - **the repository**: programs where scripts/build.sh puts them, all else in build/;
//! - **installed**: programs in <prefix>/lib/desklab, data in <prefix>/share/desklab, and the
//!   user's files in the usual folders (docs/api.md, Files).
//! The GPU part has folders of its own (gpu/src/files.rs).
//!
//! DESKLAB_HOME=<folder> puts the user's files in one folder in either.
use desklab_gpu::files::{build_of, repository_of, var, Files};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    /// The repository, when we run from it.
    pub root: Option<PathBuf>,
    service: PathBuf,
    ovmf: PathBuf,
    /// QEMU, the backend, the viewer, the guest tools and where they are kept.
    pub gpu: Files,
    /// Settings, one file per VM.
    pub vms: PathBuf,
    pub disks: PathBuf,
    /// Sockets and state while a VM runs, a folder per VM.
    pub run: PathBuf,
    /// What a VM keeps beside its disk (UEFI settings), a folder per VM.
    homes: PathBuf,
    /// A folder per VM; none when they are in its run folder.
    logs: Option<PathBuf>,
    pub socket: PathBuf,
}

impl Paths {
    /// By the environment, and by where this program is.
    pub fn find() -> Result<Paths, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let root = var("DESKLAB_ROOT")
            .or_else(|| repository_of(&exe));
        let mut p = match root {
            Some(r) => Paths::repository(&r, &build_of(&r)),
            None => {
                let dir = exe.parent().unwrap_or(Path::new("/"));
                let lib = var("DESKLAB_LIB")
                    .or_else(|| [dir.to_owned(), dir.join("../lib/desklab")].into_iter().find(|d| d.join("desklab-service").exists()))
                    .ok_or("desklab's programs are not beside this one; set DESKLAB_LIB, or DESKLAB_ROOT to its repository")?;
                let share = var("DESKLAB_SHARE").unwrap_or_else(|| lib.join("../../share/desklab"));
                Paths::installed(&lib, &share)?
            }
        };
        if let Some(h) = var("DESKLAB_HOME") { p.keep_in(&h); }
        if let Some(s) = var("DESKLAB_SOCKET") { p.socket = s; }
        Ok(p)
    }

    /// `build` is where the programs were built; the guests stay in build/.
    pub fn repository(root: &Path, build: &Path) -> Paths {
        let home = root.join("build");
        let mut p = Paths {
            root: Some(root.into()),
            service: build.join("target-service/release/desklab-service"),
            ovmf: var("DESKLAB_OVMF").unwrap_or_else(|| "/usr/share/OVMF".into()),
            gpu: Files::repository(root, build),
            vms: PathBuf::new(), disks: PathBuf::new(), run: PathBuf::new(), homes: PathBuf::new(), logs: None,
            socket: PathBuf::new(),
        };
        p.keep_in(&home);
        p
    }

    fn installed(lib: &Path, share: &Path) -> Result<Paths, String> {
        let home = var("HOME").ok_or("HOME is not set")?;
        let xdg = |name, rel: &str| var(name).unwrap_or_else(|| home.join(rel)).join("desklab");
        let run = var("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set; it comes with a login session")?.join("desklab");
        let data = xdg("XDG_DATA_HOME", ".local/share");
        Ok(Paths {
            root: None,
            service: lib.join("desklab-service"),
            ovmf: share.join("ovmf"),
            gpu: Files::installed(&[lib.join("../desklab-gpu")], xdg("XDG_CACHE_HOME", ".cache"))?,
            vms: xdg("XDG_CONFIG_HOME", ".config").join("vms"),
            disks: data.join("disks"),
            homes: data.join("vms"),
            logs: Some(xdg("XDG_STATE_HOME", ".local/state")),
            socket: run.join("api.sock"),
            run,
        })
    }

    fn keep_in(&mut self, home: &Path) {
        (self.vms, self.disks, self.run) = (home.join("vms"), home.join("disks"), home.join("run"));
        (self.homes, self.logs, self.gpu.cache) = (self.run.clone(), None, home.into());
        self.socket = self.run.join("api.sock");
    }

    /// The repository's own test guests.
    pub fn guests(&self) -> Option<PathBuf> { Some(self.root.as_ref()?.join("guests")) }
    pub fn home(&self, vm: &str) -> PathBuf { self.homes.join(vm) }
    pub fn logs(&self, vm: &str, run: &Path) -> PathBuf { self.logs.as_ref().map_or_else(|| run.join("logs"), |l| l.join(vm)) }
    /// The key that the test guests are made with; other VMs know the user's own.
    pub fn key(&self) -> Option<PathBuf> { Some(self.root.as_ref()?.join("build/ssh/desklab_ed25519")) }

    pub fn service(&self) -> &Path { &self.service }
    pub fn ovmf(&self, file: &str) -> PathBuf { self.ovmf.join(file) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_keeps_all_in_its_build_folder() {
        let p = Paths::repository(Path::new("/r"), Path::new("/r/build/nix"));
        assert_eq!(p.gpu.qemu, Path::new("/r/build/nix/qemu/qemu-system-x86_64"));
        for d in [&p.vms, &p.disks, &p.run, &p.gpu.cache, &p.socket, &p.home("a"), &p.logs("a", &p.run.join("a"))] {
            assert!(d.starts_with("/r/build") && !d.starts_with("/r/build/nix"), "{d:?}");
        }
    }
}
