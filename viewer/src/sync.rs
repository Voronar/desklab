//! Explicit sync with the host compositor (wp_linux_drm_syncobj_v1).
//!
//! Without it, wl_buffer.release can arrive while the compositor's GPU is
//! still reading the buffer (it relies on implicit fences in the dma-buf),
//! and the guest's rendering doesn't take part in those: the guest could draw
//! the next frame into a buffer the host is still compositing from. With it,
//! every commit carries
//!   - an acquire point, signalled at once (a guest frame is finished when it
//!     is presented: the guest compositor CPU-waits its own rendering), and
//!   - a release point on that buffer's own timeline (one per buffer, as the
//!     protocol recommends), which the compositor signals when it is really
//!     done; only then does the guest get RELEASE.
//! Release points are watched through DRM_IOCTL_SYNCOBJ_EVENTFD.

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};

use wayland_client::protocol::wl_surface;
use wayland_client::QueueHandle;
use wayland_protocols::wp::linux_drm_syncobj::v1::client::{
    wp_linux_drm_syncobj_manager_v1 as mgr_v1, wp_linux_drm_syncobj_surface_v1 as surf_v1,
    wp_linux_drm_syncobj_timeline_v1 as tl_v1,
};

use crate::State;

const fn iowr(nr: u64, size: u64) -> u64 {
    (3 << 30) | (size << 16) | ((b'd' as u64) << 8) | nr
}
#[repr(C)] #[derive(Default)] struct Create { handle: u32, flags: u32 }
#[repr(C)] #[derive(Default)] struct Destroy { handle: u32, pad: u32 }
#[repr(C)] #[derive(Default)] struct Handle { handle: u32, flags: u32, fd: i32, pad: u32, point: u64 }
#[repr(C)] #[derive(Default)] struct TlArray { handles: u64, points: u64, count: u32, flags: u32 }
#[repr(C)] #[derive(Default)] struct EventFd { handle: u32, flags: u32, point: u64, fd: i32, pad: u32 }
const CREATE: u64 = iowr(0xBF, 8);
const DESTROY: u64 = iowr(0xC0, 8);
const HANDLE_TO_FD: u64 = iowr(0xC1, 24);
const QUERY: u64 = iowr(0xCB, 24);
const TL_SIGNAL: u64 = iowr(0xCD, 24);
const EVENTFD: u64 = iowr(0xCF, 24);

fn ioctl<T>(fd: RawFd, req: u64, arg: &mut T) -> std::io::Result<()> {
    loop {
        let r = unsafe { libc::ioctl(fd, req as _, arg as *mut T) };
        if r == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

struct Timeline {
    handle: u32,
    tl: tl_v1::WpLinuxDrmSyncobjTimelineV1,
}

struct BufSync {
    timeline: Timeline,
    point: u64,     // latest release point handed to the compositor
    pending: bool,  // committed, release point not signalled yet
    efd: OwnedFd,
}

pub struct Sync {
    drm: OwnedFd,
    mgr: mgr_v1::WpLinuxDrmSyncobjManagerV1,
    surf: surf_v1::WpLinuxDrmSyncobjSurfaceV1,
    acquire: Timeline,
    acquire_point: u64,
    bufs: HashMap<u32, BufSync>,
}

impl Sync {
    pub fn new(mgr: mgr_v1::WpLinuxDrmSyncobjManagerV1, surface: &wl_surface::WlSurface,
               qh: &QueueHandle<State>, node: &str) -> std::io::Result<Sync> {
        let fd = unsafe { libc::open(std::ffi::CString::new(node).unwrap().as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let drm = unsafe { OwnedFd::from_raw_fd(fd) };
        let surf = mgr.get_surface(surface, qh, ());
        let acquire = timeline(&drm, &mgr, qh)?;
        Ok(Sync { drm, mgr, surf, acquire, acquire_point: 0, bufs: HashMap::new() })
    }

    /// Before wl_surface.commit of `buffer`: acquire point (already signalled)
    /// and a new release point on the buffer's timeline.
    pub fn before_commit(&mut self, buffer: u32, qh: &QueueHandle<State>) -> std::io::Result<()> {
        if !self.bufs.contains_key(&buffer) {
            let timeline = timeline(&self.drm, &self.mgr, qh)?;
            let efd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if efd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let efd = unsafe { OwnedFd::from_raw_fd(efd) };
            self.bufs.insert(buffer, BufSync { timeline, point: 0, pending: false, efd });
        }
        self.acquire_point += 1;
        let (h, p) = ([self.acquire.handle], [self.acquire_point]);
        let mut a = TlArray { handles: h.as_ptr() as u64, points: p.as_ptr() as u64, count: 1, flags: 0 };
        ioctl(self.drm.as_raw_fd(), TL_SIGNAL, &mut a)?;
        self.surf.set_acquire_point(&self.acquire.tl, (self.acquire_point >> 32) as u32, self.acquire_point as u32);
        let b = self.bufs.get_mut(&buffer).unwrap();
        b.point += 1;
        b.pending = true;
        self.surf.set_release_point(&b.timeline.tl, (b.point >> 32) as u32, b.point as u32);
        let mut e = EventFd { handle: b.timeline.handle, flags: 0, point: b.point,
                              fd: b.efd.as_raw_fd(), pad: 0 };
        ioctl(self.drm.as_raw_fd(), EVENTFD, &mut e)
    }

    /// (eventfd, buffer id) for every buffer waiting on its release point.
    pub fn watch(&self) -> Vec<(RawFd, u32)> {
        self.bufs.iter().filter(|(_, b)| b.pending).map(|(&id, b)| (b.efd.as_raw_fd(), id)).collect()
    }

    /// Called when a watched eventfd fired: true if the buffer's newest release
    /// point is signalled (an older registration can fire first).
    pub fn released(&mut self, buffer: u32) -> bool {
        let Some(b) = self.bufs.get_mut(&buffer) else { return false };
        let mut v = 0u64;
        unsafe { libc::read(b.efd.as_raw_fd(), &mut v as *mut u64 as *mut _, 8) };
        let (h, mut val) = ([b.timeline.handle], [0u64]);
        let mut q = TlArray { handles: h.as_ptr() as u64, points: val.as_mut_ptr() as u64, count: 1, flags: 0 };
        if ioctl(self.drm.as_raw_fd(), QUERY, &mut q).is_err() || val[0] < b.point || !b.pending {
            return false;
        }
        b.pending = false;
        true
    }

    pub fn forget(&mut self, buffer: u32) {
        if let Some(b) = self.bufs.remove(&buffer) {
            b.timeline.tl.destroy();
            let mut d = Destroy { handle: b.timeline.handle, pad: 0 };
            let _ = ioctl(self.drm.as_raw_fd(), DESTROY, &mut d);
        }
    }
}

fn timeline(drm: &OwnedFd, mgr: &mgr_v1::WpLinuxDrmSyncobjManagerV1, qh: &QueueHandle<State>)
            -> std::io::Result<Timeline> {
    let mut c = Create::default();
    ioctl(drm.as_raw_fd(), CREATE, &mut c)?;
    let mut h = Handle { handle: c.handle, ..Default::default() };
    ioctl(drm.as_raw_fd(), HANDLE_TO_FD, &mut h)?;
    let fd = unsafe { OwnedFd::from_raw_fd(h.fd) };
    let tl = mgr.import_timeline(fd.as_fd(), qh, ());
    Ok(Timeline { handle: c.handle, tl })
}

wayland_client::delegate_noop!(State: ignore mgr_v1::WpLinuxDrmSyncobjManagerV1);
wayland_client::delegate_noop!(State: ignore surf_v1::WpLinuxDrmSyncobjSurfaceV1);
wayland_client::delegate_noop!(State: ignore tl_v1::WpLinuxDrmSyncobjTimelineV1);
