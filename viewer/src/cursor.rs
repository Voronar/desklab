//! The guest's pointer, drawn by the host's compositor: the guest says what it looks
//! like, and it moves with the host's own pointer, without waiting for a frame.
//!
//! The guest doesn't say where in the image the tip is (the hotspot), only where it
//! put the image. We know where we sent the pointer, so once both have been still for
//! a moment the difference is the hotspot. It is remembered per image.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write as _;
use std::os::fd::{AsFd, FromRawFd};

use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_pointer, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{delegate_noop, QueueHandle};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};

use crate::{now_ns, proto, State};

/// The pointer and the guest's image have been still this long: the guest has caught up.
const STILL_NS: u64 = 60_000_000;

pub struct Cursor {
    shm: Option<wl_shm::WlShm>,
    surface: wl_surface::WlSurface,
    viewport: Option<wp_viewport::WpViewport>,
    pointer: Option<(wl_pointer::WlPointer, u32)>, // over the picture, since this serial
    buffers: [Option<wl_buffer::WlBuffer>; 2],     // the one shown and the one before
    size: (i32, i32),
    key: u64,
    visible: bool,
    hotspots: HashMap<u64, (i32, i32)>,
    hot: (i32, i32),
    plane: (i32, i32),
    screen: (u32, u32),
    /// Where we last sent the pointer, as fractions of the picture.
    sent: Option<(f64, f64)>,
    changed_ns: u64, // when either last moved; 0 once the hotspot is settled
    win: (i32, i32),
    told: bool,
}

/// The hotspot, if the pointer's position is inside the image.
fn hotspot(sent: (f64, f64), screen: (u32, u32), plane: (i32, i32), size: (i32, i32)) -> Option<(i32, i32)> {
    let h = ((sent.0 * screen.0 as f64) as i32 - plane.0, (sent.1 * screen.1 as f64) as i32 - plane.1);
    // One pixel of rounding on the way through the guest's input stack.
    let ok = |v: i32, n: i32| (-1..=n).contains(&v);
    (ok(h.0, size.0) && ok(h.1, size.1)).then(|| (h.0.clamp(0, size.0 - 1), h.1.clamp(0, size.1 - 1)))
}

impl Cursor {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<State>, compositor: &wl_compositor::WlCompositor) -> Cursor {
        let surface = compositor.create_surface(qh, ());
        let vp: Option<wp_viewporter::WpViewporter> = globals.bind(qh, 1..=1, ()).ok();
        Cursor {
            shm: globals.bind(qh, 1..=1, ()).ok(), viewport: vp.map(|v| v.get_viewport(&surface, qh, ())), surface,
            pointer: None, buffers: [None, None], size: (0, 0), key: 0, visible: false, hotspots: HashMap::new(),
            hot: (0, 0), plane: (0, 0), screen: (0, 0), sent: None, changed_ns: 0, win: (0, 0), told: false,
        }
    }

    pub fn enter(&mut self, ptr: &wl_pointer::WlPointer, serial: u32) {
        self.pointer = Some((ptr.clone(), serial));
        self.show();
    }

    pub fn leave(&mut self) {
        self.pointer = None;
    }

    pub fn moved(&mut self, at: (f64, f64)) {
        self.sent = Some(at);
        self.changed_ns = now_ns();
    }

    /// The guest's news.
    pub fn update(&mut self, c: &proto::Cursor, qh: &QueueHandle<State>) {
        self.plane = (c.x, c.y);
        self.screen = (c.screen_width, c.screen_height);
        self.changed_ns = now_ns();
        let was = std::mem::replace(&mut self.visible, c.visible);
        let image = c.image.as_ref().is_some_and(|px| self.set_image(c.width, c.height, px, qh));
        if image {
            let mut h = DefaultHasher::new();
            (c.width, c.height, &c.image).hash(&mut h);
            self.key = h.finish();
            // Not seen before: a guess until everything is still.
            self.hot = self.hotspots.get(&self.key).copied()
                .or_else(|| hotspot(self.sent?, self.screen, self.plane, self.size))
                .unwrap_or((0, 0));
        }
        if image || was != self.visible {
            self.show();
        }
    }

    /// When `settle` has something to do.
    pub fn wake(&self) -> Option<u64> {
        (self.changed_ns != 0 && self.visible && self.pointer.is_some()).then_some(self.changed_ns + STILL_NS)
    }

    pub fn settle(&mut self) {
        if self.wake().is_none_or(|t| now_ns() < t) {
            return;
        }
        self.changed_ns = 0;
        let Some(h) = self.sent.and_then(|s| hotspot(s, self.screen, self.plane, self.size)) else { return };
        let off = (h.0 - self.hot.0).abs().max((h.1 - self.hot.1).abs());
        // Off by one is rounding, not news.
        if off > 1 || !self.hotspots.contains_key(&self.key) {
            self.hotspots.insert(self.key, h);
            self.hot = h;
            self.show();
        }
    }

    /// The picture's size on the desktop: the pointer is scaled like it.
    pub fn window(&mut self, win: (i32, i32)) {
        if win != self.win {
            self.win = win;
            self.show();
        }
    }

    fn set_image(&mut self, w: u32, h: u32, px: &[u8], qh: &QueueHandle<State>) -> bool {
        let Some(shm) = &self.shm else { return false };
        let fd = unsafe { libc::memfd_create(c"desklab-cursor".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        if f.write_all(px).is_err() {
            return false;
        }
        let pool = shm.create_pool(f.as_fd(), px.len() as i32, qh, ());
        let b = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        self.size = (w as i32, h as i32);
        if !self.told {
            self.told = true;
            println!("viewer: pointer image {w}x{h}, drawn by the host");
        }
        self.surface.attach(Some(&b), 0, 0);
        self.surface.damage_buffer(0, 0, w as i32, h as i32);
        self.buffers.swap(0, 1);
        if let Some(old) = self.buffers[0].replace(b) {
            old.destroy();
        }
        true
    }

    fn show(&mut self) {
        let Some((ptr, serial)) = &self.pointer else { return };
        if !self.visible || self.buffers[0].is_none() {
            ptr.set_cursor(*serial, None, 0, 0);
            return;
        }
        let scale = if self.screen.0 > 0 && self.win.0 > 0 && self.viewport.is_some() {
            self.win.0 as f64 / self.screen.0 as f64
        } else { 1.0 };
        let s = |v: i32| (v as f64 * scale).round() as i32;
        if let Some(v) = &self.viewport {
            v.set_destination(s(self.size.0).max(1), s(self.size.1).max(1));
        }
        self.surface.commit();
        ptr.set_cursor(*serial, Some(&self.surface), s(self.hot.0), s(self.hot.1));
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: wl_shm_pool::WlShmPool);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tip_is_where_the_pointer_was_sent() {
        let s = (1920, 1080);
        assert_eq!(hotspot((0.5, 0.5), s, (956, 536), (24, 24)), Some((4, 4)));
        assert_eq!(hotspot((0.5, 0.5), s, (961, 540), (24, 24)), Some((0, 0))); // rounding
        assert_eq!(hotspot((0.5, 0.5), s, (700, 540), (24, 24)), None); // still catching up
        assert_eq!(hotspot((0.0, 0.0), s, (-8, -8), (16, 16)), Some((8, 8)));
    }
}
