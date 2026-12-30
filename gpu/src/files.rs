//! Where the programs and the guest tools are. Two layouts:
//! - **the repository**: programs where scripts/build.sh puts them;
//! - **installed**: programs in <prefix>/lib/desklab-gpu, data in <prefix>/share/desklab-gpu.
//!   DESKLAB_GPU_LIB and DESKLAB_GPU_SHARE name other folders.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Files {
    /// QEMU with our patches (patches/qemu), and its tool for disk images.
    pub qemu: PathBuf,
    pub qemu_img: PathBuf,
    /// Its firmware and keyboard tables.
    pub qemu_data: Option<PathBuf>,
    pub backend: PathBuf,
    pub viewer: PathBuf,
    /// Reads a frame from the backend (tools/present/dlp-check.c).
    pub frame: PathBuf,
    /// The guest tools: installer, the module's source, the NixOS module, NVIDIA's libraries.
    pub installer: PathBuf,
    pub module: PathBuf,
    pub nixos: PathBuf,
    pub userspace: PathBuf,
    /// NVIDIA's libraries and the guest tools disks: made again when missing.
    pub cache: PathBuf,
    /// Keep every release's libraries and their installers, about 1 GB each, for work on the
    /// tables; otherwise only what the last disk needed.
    pub keep_all: bool,
    /// The kernel's word on the NVIDIA driver; elsewhere in tests.
    pub driver_version: PathBuf,
    pub driver_info: PathBuf,
}

pub fn var(name: &str) -> Option<PathBuf> { std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from) }

/// The repository that a program was built in.
pub fn repository_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().find(|p| p.join("patches/sources").is_file() && p.join("gpu").is_dir()).map(Into::into)
}

/// Where scripts/build.sh builds.
pub fn build_of(root: &Path) -> PathBuf { root.join("build").join(var("DESKLAB_BUILD_TAG").unwrap_or_default()) }

impl Files {
    /// By the environment, and by where this program is.
    pub fn find() -> Result<Files, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if var("DESKLAB_GPU_LIB").is_none() {
            if let Some(r) = var("DESKLAB_ROOT").or_else(|| repository_of(&exe)) {
                return Ok(Files::repository(&r, &build_of(&r)));
            }
        }
        let cache = var("XDG_CACHE_HOME").or_else(|| Some(var("HOME")?.join(".cache"))).ok_or("HOME is not set")?.join("desklab-gpu");
        let dir = exe.parent().unwrap_or(Path::new("/"));
        Files::installed(&[dir.into(), dir.join("../lib/desklab-gpu")], cache)
    }

    /// `build` is where the programs were built; what is shared by all builds is in build/.
    pub fn repository(root: &Path, build: &Path) -> Files {
        Files {
            qemu: build.join("qemu/qemu-system-x86_64"),
            qemu_img: build.join("qemu/qemu-img"),
            // The build folder lacks VNC's keyboard tables.
            qemu_data: Some(root.join("upstream/qemu/pc-bios")),
            backend: build.join("target/release/vhost-user-nvgpu"),
            viewer: build.join("target-viewer/release/desklab-viewer"),
            frame: build.join("exp2/dlp-check"),
            installer: root.join("guest-tools"),
            module: root.join("upstream/virtio-nvgpu/driver"),
            nixos: root.join("nix/guest-tools.nix"),
            userspace: root.join("scripts/nvidia-userspace.py"),
            cache: root.join("build"),
            keep_all: true,
            ..Files::driver()
        }
    }

    /// The first of `places` that has the programs, unless the environment names one.
    pub fn installed(places: &[PathBuf], cache: PathBuf) -> Result<Files, String> {
        let lib = var("DESKLAB_GPU_LIB").or_else(|| places.iter().find(|d| d.join("vhost-user-nvgpu").exists()).cloned())
            .ok_or("desklab-gpu's programs are not where they belong; install it again, or set DESKLAB_GPU_LIB")?;
        let share = var("DESKLAB_GPU_SHARE").unwrap_or_else(|| lib.join("../../share/desklab-gpu"));
        Ok(Files {
            qemu: lib.join("qemu-system-x86_64"),
            qemu_img: lib.join("qemu-img"),
            qemu_data: Some(share.join("qemu")),
            backend: lib.join("vhost-user-nvgpu"),
            viewer: lib.join("desklab-viewer"),
            frame: lib.join("dlp-check"),
            installer: share.join("guest-tools"),
            module: share.join("module"),
            nixos: share.join("guest-tools.nix"),
            userspace: share.join("nvidia-userspace.py"),
            cache,
            keep_all: false,
            ..Files::driver()
        })
    }

    fn driver() -> Files {
        let none = PathBuf::new;
        Files {
            qemu: none(), qemu_img: none(), qemu_data: None, backend: none(), viewer: none(), frame: none(),
            installer: none(), module: none(), nixos: none(), userspace: none(), cache: none(), keep_all: false,
            // Also for trying what an update of the driver does, without one.
            driver_version: var("DESKLAB_DRIVER_VERSION").unwrap_or_else(|| "/sys/module/nvidia/version".into()),
            driver_info: var("DESKLAB_DRIVER_INFO").unwrap_or_else(|| "/proc/driver/nvidia/version".into()),
        }
    }
}
