//! The window's size and edges. The frame is scaled to the window by the host's
//! compositor (wp_viewporter), always in its own shape.
//!
//! GNOME draws no border around the window, so there is an invisible one just outside
//! the picture to resize it by. DLP_RIGHT_HALF (tests on the user's desktop): a Wayland
//! client can't choose its position and GNOME centres new windows, so an invisible,
//! click-through strip as wide as the picture stands to its left: the pair is centred.

use wayland_client::globals::GlobalList;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_pointer, wl_region, wl_seat, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{delegate_noop, QueueHandle};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, Shape}, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1;
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel::{self, ResizeEdge}};

use crate::State;

/// How far outside the picture the window can be grabbed.
const GRAB: i32 = 10;
const CORNER: i32 = 24;
const MIN: (i32, i32) = (320, 180);

/// A see-through surface of any size, below the picture.
struct Layer {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
}

impl Layer {
    fn place(&self, x: i32, y: i32, w: i32, h: i32) {
        self.sub.set_position(x, y);
        self.viewport.set_destination(w.max(1), h.max(1));
        self.surface.commit(); // takes effect with the picture's next commit
    }
}

pub struct Window {
    pub surface: wl_surface::WlSurface,
    xs: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    viewport: Option<wp_viewport::WpViewport>,
    border: Option<Layer>,
    strip: Option<Layer>,
    cursors: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    /// What the compositor asked for: 0 means the size is ours to choose.
    want: (i32, i32),
    bounds: (i32, i32),
    /// The user or the desktop sizes the window now, by this edge if we started it.
    taken: bool,
    edge: Option<ResizeEdge>,
    buf: (i32, i32),
    /// The picture's size on the desktop; pointer positions are relative to it.
    pub size: (i32, i32),
    pub dirty: bool,
}

/// The largest size of `buf`'s shape inside `lim`.
fn fit(buf: (i32, i32), lim: (i32, i32)) -> (i32, i32) {
    let (bw, bh, lw, lh) = (buf.0 as i64, buf.1 as i64, lim.0.max(1) as i64, lim.1.max(1) as i64);
    if lw * bh <= lh * bw {
        (lw as i32, ((lw * bh + bw / 2) / bw).max(1) as i32)
    } else {
        (((lh * bw + bh / 2) / bh).max(1) as i32, lh as i32)
    }
}

/// Which edge of a `w` x `h` picture the point is at (relative to the picture).
fn edge_at(x: f64, y: f64, (w, h): (i32, i32)) -> ResizeEdge {
    let near = |v: f64, len: i32| if v < CORNER as f64 { -1 } else if v >= (len - CORNER) as f64 { 1 } else { 0 };
    let (cx, cy) = (near(x, w), near(y, h));
    let side = x < 0.0 || x >= w as f64;
    match (cx, cy) {
        (-1, -1) => ResizeEdge::TopLeft,
        (1, -1) => ResizeEdge::TopRight,
        (-1, 1) => ResizeEdge::BottomLeft,
        (1, 1) => ResizeEdge::BottomRight,
        (-1, _) if side => ResizeEdge::Left,
        (1, _) if side => ResizeEdge::Right,
        (_, -1) => ResizeEdge::Top,
        _ => ResizeEdge::Bottom,
    }
}

impl Window {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<State>, compositor: &wl_compositor::WlCompositor,
               surface: &wl_surface::WlSurface, xs: xdg_surface::XdgSurface, top: xdg_toplevel::XdgToplevel,
               grab: bool) -> Window {
        let vp: Option<wp_viewporter::WpViewporter> = globals.bind(qh, 1..=1, ()).ok();
        let subs: Option<wl_subcompositor::WlSubcompositor> = globals.bind(qh, 1..=1, ()).ok();
        let px: Option<wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1> = globals.bind(qh, 1..=1, ()).ok();
        let layer = |takes_input: bool| {
            let (vp, subs, px) = (vp.as_ref()?, subs.as_ref()?, px.as_ref()?);
            let s = compositor.create_surface(qh, ());
            let sub = subs.get_subsurface(&s, surface, qh, ());
            sub.place_below(surface);
            s.attach(Some(&px.create_u32_rgba_buffer(0, 0, 0, 0, qh, ())), 0, 0);
            if !takes_input {
                let none = compositor.create_region(qh, ());
                s.set_input_region(Some(&none));
                none.destroy();
            }
            Some(Layer { viewport: vp.get_viewport(&s, qh, ()), surface: s, sub })
        };
        let strip = if std::env::var_os("DLP_RIGHT_HALF").is_some() { layer(false) } else { None };
        let border = if grab { layer(true) } else { None };
        top.set_min_size(MIN.0, MIN.1);
        Window {
            surface: surface.clone(), xs, top, viewport: vp.as_ref().map(|v| v.get_viewport(surface, qh, ())),
            border, strip, cursors: globals.bind(qh, 1..=1, ()).ok(), cursor: None,
            want: (0, 0), bounds: (0, 0), taken: false, edge: None, buf: (0, 0), size: (0, 0), dirty: false,
        }
    }

    pub fn configure(&mut self, w: i32, h: i32, states: &[u8]) {
        use xdg_toplevel::State as S;
        let has = |s: S| states.chunks_exact(4).any(|c| u32::from_ne_bytes(c.try_into().unwrap()) == s as u32);
        let resizing = has(S::Resizing);
        if resizing || [S::Maximized, S::Fullscreen, S::TiledLeft, S::TiledRight].into_iter().any(has) {
            self.taken = true;
        }
        if !resizing {
            self.edge = None;
        }
        self.want = (w, h);
    }

    pub fn configure_bounds(&mut self, w: i32, h: i32) {
        self.bounds = (w, h);
    }

    fn choose(&self) -> (i32, i32) {
        let b = self.buf;
        let bounds = if self.bounds.0 > 0 && self.bounds.1 > 0 { self.bounds } else { b };
        if self.strip.is_some() && !self.taken {
            return if self.size.0 > 0 { fit(b, self.size) } else { fit(b, (bounds.0 / 2, bounds.1)) };
        }
        match (self.want, self.edge) {
            // Pulled by one side: the other one follows.
            ((w, _), Some(ResizeEdge::Left | ResizeEdge::Right)) if w > 0 => fit(b, (w, i32::MAX)),
            ((_, h), Some(ResizeEdge::Top | ResizeEdge::Bottom)) if h > 0 => fit(b, (i32::MAX, h)),
            ((w, h), _) if w > 0 && h > 0 => fit(b, (w, h)),
            _ if self.size.0 > 0 && self.taken => fit(b, self.size),
            _ => fit(b, (b.0.min(bounds.0), b.1.min(bounds.1))),
        }
    }

    /// Sizes everything for a `w` x `h` buffer; the caller commits the surface.
    pub fn layout(&mut self, w: u32, h: u32) {
        let buf = (w as i32, h as i32);
        if !self.dirty && buf == self.buf {
            return;
        }
        self.dirty = false;
        self.buf = buf;
        if self.taken {
            if let Some(s) = self.strip.take() {
                s.sub.destroy();
                s.surface.destroy();
            }
        }
        let size = if self.viewport.is_some() { self.choose() } else { buf };
        let changed = size != std::mem::replace(&mut self.size, size);
        if let Some(v) = &self.viewport {
            if size == buf { v.set_destination(-1, -1) } else { v.set_destination(size.0, size.1) }
        }
        if let Some(l) = &self.border {
            l.place(-GRAB, -GRAB, size.0 + 2 * GRAB, size.1 + 2 * GRAB);
        }
        let mut left = 0;
        if let Some(l) = &self.strip {
            left = size.0;
            l.place(-left, 0, left, size.1);
        }
        self.xs.set_window_geometry(-left, 0, size.0 + left, size.1);
        if changed && self.edge.is_none() {
            println!("viewer: window {}x{} for a {}x{} frame", size.0, size.1, buf.0, buf.1);
        }
    }

    /// After a configure with no new frame at hand.
    pub fn relayout(&mut self) {
        if self.dirty && self.buf.0 > 0 {
            self.layout(self.buf.0 as u32, self.buf.1 as u32);
            self.surface.commit();
        }
    }

    pub fn is_border(&self, s: &wl_surface::WlSurface) -> bool {
        self.border.as_ref().is_some_and(|b| b.surface == *s)
    }

    /// The pointer is on the border, at these coordinates of it.
    pub fn hover(&mut self, ptr: &wl_pointer::WlPointer, serial: u32, x: f64, y: f64, qh: &QueueHandle<State>) -> ResizeEdge {
        let edge = edge_at(x - GRAB as f64, y - GRAB as f64, self.size);
        if self.cursor.is_none() {
            self.cursor = self.cursors.as_ref().map(|m| m.get_pointer(ptr, qh, ()));
        }
        if let Some(c) = &self.cursor {
            c.set_shape(serial, match edge {
                ResizeEdge::Left | ResizeEdge::Right => Shape::EwResize,
                ResizeEdge::Top | ResizeEdge::Bottom => Shape::NsResize,
                ResizeEdge::TopLeft | ResizeEdge::BottomRight => Shape::NwseResize,
                _ => Shape::NeswResize,
            });
        }
        edge
    }

    pub fn start_resize(&mut self, seat: &wl_seat::WlSeat, serial: u32, edge: ResizeEdge) {
        self.edge = Some(edge);
        self.top.resize(seat, serial, edge);
    }
}

delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: wl_subcompositor::WlSubcompositor);
delegate_noop!(State: wl_subsurface::WlSubsurface);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1);
delegate_noop!(State: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_shape() {
        assert_eq!(fit((1920, 1080), (1280, 1400)), (1280, 720));
        assert_eq!(fit((1920, 1080), (1920, 1080)), (1920, 1080));
        assert_eq!(fit((1920, 1080), (3000, 540)), (960, 540));
        assert_eq!(fit((1920, 1080), (1000, i32::MAX)), (1000, 563));
        assert_eq!(fit((1920, 1080), (i32::MAX, 720)), (1280, 720));
    }

    #[test]
    fn edges() {
        let s = (1280, 720);
        assert_eq!(edge_at(-5.0, 300.0, s), ResizeEdge::Left);
        assert_eq!(edge_at(1285.0, 300.0, s), ResizeEdge::Right);
        assert_eq!(edge_at(600.0, -3.0, s), ResizeEdge::Top);
        assert_eq!(edge_at(600.0, 725.0, s), ResizeEdge::Bottom);
        assert_eq!(edge_at(-5.0, 10.0, s), ResizeEdge::TopLeft);
        assert_eq!(edge_at(1275.0, 725.0, s), ResizeEdge::BottomRight);
    }
}
