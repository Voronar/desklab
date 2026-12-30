//! The window: the picture, the bar above it (src/bar.rs) and the edges. The frame is scaled
//! by the host's compositor (wp_viewporter), always in its own shape.
//!
//! The picture is the main surface and everything else is a surface beside, above or below
//! it, so a frame goes to the compositor as it is. Maximized, tiled and full screen the
//! window has the size the desktop says, with black where the picture doesn't reach. In full
//! screen the bar is hidden; it comes when the pointer rests at the middle of the top edge.
//!
//! GNOME draws no border around the window, so there is an invisible one just outside
//! it to resize it by. DLP_RIGHT_HALF (tests on the user's desktop): a Wayland
//! client can't choose its position and GNOME centres new windows, so an invisible,
//! click-through strip as wide as the window stands to its left: the pair is centred.

use std::io::Write as _;
use std::os::fd::{AsFd, FromRawFd};

use wayland_client::globals::GlobalList;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_pointer, wl_region, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface,
    wl_surface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, Shape}, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1;
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel::{self, ResizeEdge}};

use crate::bar::{self, Action, Bar, Target};
use crate::desktop::Setting;
use crate::draw::{Font, Image};
use crate::{now_ns, State};

/// How far outside the window it can be grabbed.
const GRAB: i32 = 10;
const CORNER: i32 = 24;
/// The smallest picture; every menu fits in it.
pub const MIN: (i32, i32) = (480, 270);
/// Two presses on the bar within this time are a double click.
const DOUBLE_MS: u32 = 400;
/// In full screen the pointer rests at the top edge this long before the bar comes.
const REVEAL_NS: u64 = 600_000_000;
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;

/// A buffer the compositor can read, with `px` (premultiplied ARGB) in it.
pub fn shm_buffer<U: Send + Sync + 'static>(shm: &wl_shm::WlShm, w: i32, h: i32, px: &[u8], qh: &QueueHandle<State>,
                                            data: U) -> Option<wl_buffer::WlBuffer>
where State: Dispatch<wl_buffer::WlBuffer, U> {
    let fd = unsafe { libc::memfd_create(c"desklab-viewer".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    f.write_all(px).ok()?;
    let pool = shm.create_pool(f.as_fd(), px.len() as i32, qh, ());
    let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, data);
    pool.destroy();
    Some(b)
}

/// A buffer that is used once: gone when the compositor is done with it.
struct Once;
impl Dispatch<wl_buffer::WlBuffer, Once> for State {
    fn event(_: &mut Self, b: &wl_buffer::WlBuffer, ev: wl_buffer::Event, _: &Once, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = ev {
            b.destroy();
        }
    }
}

/// A surface of one colour and any size, below the picture. What happens to it takes effect
/// with the picture's next commit.
struct Layer {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
    pixel: wl_buffer::WlBuffer,
}

impl Layer {
    fn place(&self, x: i32, y: i32, w: i32, h: i32) {
        self.sub.set_position(x, y);
        self.viewport.set_destination(w.max(1), h.max(1));
        self.surface.attach(Some(&self.pixel), 0, 0);
        self.surface.damage_buffer(0, 0, 1, 1);
        self.surface.commit();
    }

    fn hide(&self) {
        self.surface.attach(None, 0, 0);
        self.surface.commit();
    }
}

/// A surface that we draw.
struct Drawn {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
}

impl Drawn {
    fn show(&self, shm: &wl_shm::WlShm, im: Option<Image>, size: (i32, i32), qh: &QueueHandle<State>) {
        let buffer = im.and_then(|im| shm_buffer(shm, im.w, im.h, &im.px, qh, Once));
        if buffer.is_some() {
            self.viewport.set_destination(size.0, size.1);
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        }
        self.surface.attach(buffer.as_ref(), 0, 0);
        self.surface.commit();
    }
}

/// The bar and its menu on the screen. They don't wait for the picture's commits, except
/// while the window's size changes. The menu belongs to the bar's surface.
struct Panel {
    bar: Bar,
    shm: wl_shm::WlShm,
    strip: Drawn,
    menu: Drawn,
    drawn: Option<(bar::Key, bool)>,
    /// Shown in full screen for now.
    revealed: bool,
    reveal_at: Option<u64>,
    /// The bar waits for the picture's next commit.
    waits: bool,
}

/// What the pointer is on.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    Picture,
    Border(ResizeEdge),
    Bar,
    Menu,
    /// Beside the picture; true: the bar above it, at the window's top.
    Black(bool),
}

/// Where things are in the window.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Place {
    window: (i32, i32),
    picture: (i32, i32),
    /// The picture's top left corner in the window.
    at: (i32, i32),
}

impl Place {
    /// What is left of the window on two sides of the picture, below a bar of this height:
    /// left and right, or above and below.
    fn black(&self, bar: i32) -> [Option<(i32, i32, i32, i32)>; 2] {
        let ((ww, wh), (pw, ph), (x, y)) = (self.window, self.picture, self.at);
        let boxes = if pw < ww {
            [(0, bar, x, wh - bar), (x + pw, bar, ww - x - pw, wh - bar)]
        } else {
            [(0, bar, ww, y - bar), (0, y + ph, ww, wh - y - ph)]
        };
        boxes.map(|b| (b.2 > 0 && b.3 > 0).then_some(b))
    }
}

pub struct Window {
    pub surface: wl_surface::WlSurface,
    qh: QueueHandle<State>,
    xs: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    viewport: Option<wp_viewport::WpViewport>,
    border: Option<Layer>,
    /// Before and after the picture, where it doesn't fill the window. Not one behind it:
    /// Mutter centres a full-screen window by its largest surface, and would move the picture.
    black: Option<[Layer; 2]>,
    strip: Option<Layer>,
    panel: Option<Panel>,
    cursors: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    over: Over,
    serial: u32, // of the pointer's arrival there
    pointer: (f64, f64), // where on it
    pressed_ms: Option<u32>, // the last press on the title
    scale: f64,
    /// What the compositor asked for: 0 means the size is ours to choose.
    want: (i32, i32),
    bounds: (i32, i32),
    maximized: bool,
    fullscreen: bool,
    tiled: bool,
    active: bool,
    /// The user or the desktop sizes the window now, by this edge if we started it.
    taken: bool,
    edge: Option<ResizeEdge>,
    /// The user asked for the picture's own size, and nothing has changed it since.
    actual: bool,
    buf: (i32, i32),
    place: Place,
    /// The picture's size when the window was last not filled, to go back to.
    free: (i32, i32),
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

/// The picture in a window whose size is given, below a bar of this height.
fn within(buf: (i32, i32), window: (i32, i32), bar: i32) -> Place {
    let room = (window.0, (window.1 - bar).max(1));
    let picture = fit(buf, room);
    Place { window, picture, at: ((room.0 - picture.0) / 2, bar + (room.1 - picture.1) / 2) }
}

/// Which edge of a `w` x `h` window the point is at (relative to the window).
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
    /// `title`: the VM's name. `grab`: there is a pointer to move and resize the window with.
    pub fn new(globals: &GlobalList, qh: &QueueHandle<State>, compositor: &wl_compositor::WlCompositor,
               surface: &wl_surface::WlSurface, xs: xdg_surface::XdgSurface, top: xdg_toplevel::XdgToplevel,
               title: &str, grab: bool) -> Window {
        let vp: Option<wp_viewporter::WpViewporter> = globals.bind(qh, 1..=1, ()).ok();
        let subs: Option<wl_subcompositor::WlSubcompositor> = globals.bind(qh, 1..=1, ()).ok();
        let px: Option<wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1> = globals.bind(qh, 1..=1, ()).ok();
        let layer = |takes_input: bool, alpha: u32| {
            let (vp, subs, px) = (vp.as_ref()?, subs.as_ref()?, px.as_ref()?);
            let s = compositor.create_surface(qh, ());
            let sub = subs.get_subsurface(&s, surface, qh, ());
            sub.place_below(surface); // and above those made before it
            if !takes_input {
                let none = compositor.create_region(qh, ());
                s.set_input_region(Some(&none));
                none.destroy();
            }
            Some(Layer { viewport: vp.get_viewport(&s, qh, ()), surface: s, sub,
                         pixel: px.create_u32_rgba_buffer(0, 0, 0, alpha, qh, ()) })
        };
        let drawn = |parent: &wl_surface::WlSurface| {
            let (vp, subs) = (vp.as_ref()?, subs.as_ref()?);
            let s = compositor.create_surface(qh, ());
            let sub = subs.get_subsurface(&s, parent, qh, ());
            sub.set_desync();
            Some(Drawn { viewport: vp.get_viewport(&s, qh, ()), surface: s, sub })
        };
        let strip = if std::env::var_os("DLP_RIGHT_HALF").is_some() { layer(false, 0) } else { None };
        let border = if grab { layer(true, 0) } else { None };
        let black = layer(true, u32::MAX).zip(layer(true, u32::MAX)).map(|(a, b)| [a, b]);
        let panel = || {
            let shm = globals.bind(qh, 1..=1, ()).ok()?;
            let strip = drawn(surface)?;
            let menu = drawn(&strip.surface)?;
            Some(Panel { bar: Bar::new(Font::system(), title), shm, strip, menu, drawn: None, revealed: false,
                         reveal_at: None, waits: false })
        };
        let panel = if grab { panel() } else { None };
        if let (Some(p), Ok(m)) = (&panel, globals.bind::<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, _, _>(qh, 1..=1, ())) {
            m.get_fractional_scale(&p.strip.surface, qh, ());
        }
        top.set_min_size(MIN.0, MIN.1 + if panel.is_some() { bar::HEIGHT } else { 0 });
        Window {
            surface: surface.clone(), qh: qh.clone(), xs, top, viewport: vp.as_ref().map(|v| v.get_viewport(surface, qh, ())),
            border, black, strip, panel, cursors: globals.bind(qh, 1..=1, ()).ok(), cursor: None,
            over: Over::Picture, serial: 0, pointer: (0.0, 0.0), pressed_ms: None, scale: 1.0,
            want: (0, 0), bounds: (0, 0), maximized: false, fullscreen: false, tiled: false, active: false,
            taken: false, edge: None, actual: false, buf: (0, 0), place: Place::default(), free: (0, 0), size: (0, 0), dirty: false,
        }
    }

    pub fn configure(&mut self, w: i32, h: i32, states: &[u8]) {
        use xdg_toplevel::State as S;
        let has = |s: S| states.chunks_exact(4).any(|c| u32::from_ne_bytes(c.try_into().unwrap()) == s as u32);
        let resizing = has(S::Resizing);
        (self.maximized, self.fullscreen, self.active) = (has(S::Maximized), has(S::Fullscreen), has(S::Activated));
        self.tiled = [S::TiledLeft, S::TiledRight, S::TiledTop, S::TiledBottom].into_iter().any(has);
        if resizing || self.filled() {
            self.taken = true;
            self.actual = false;
        }
        if !resizing {
            self.edge = None;
        }
        if let (false, Some(p)) = (self.fullscreen, self.panel.as_mut()) {
            (p.revealed, p.reveal_at) = (false, None);
        }
        self.want = (w, h);
    }

    pub fn configure_bounds(&mut self, w: i32, h: i32) {
        self.bounds = (w, h);
    }

    /// The desktop decides the window's size.
    fn filled(&self) -> bool {
        self.maximized || self.fullscreen || self.tiled
    }

    /// How much of the window's height the bar takes.
    fn bar_height(&self) -> i32 {
        if self.panel.is_some() && !self.fullscreen { bar::HEIGHT } else { 0 }
    }

    /// The picture's size in a window that isn't filled.
    fn choose(&self) -> (i32, i32) {
        let (b, bar) = (self.buf, self.bar_height());
        let bounds = if self.bounds.0 > 0 && self.bounds.1 > 0 { (self.bounds.0, self.bounds.1 - bar) } else { b };
        let own = fit(b, (b.0.min(bounds.0), b.1.min(bounds.1)));
        if self.actual {
            return own;
        }
        if self.strip.is_some() && !self.taken {
            return if self.size.0 > 0 { fit(b, self.size) } else { fit(b, (bounds.0 / 2, bounds.1)) };
        }
        match ((self.want.0, self.want.1 - bar), self.edge) {
            // Pulled by one side: the other one follows.
            ((w, _), Some(ResizeEdge::Left | ResizeEdge::Right)) if w > 0 => fit(b, (w, i32::MAX)),
            ((_, h), Some(ResizeEdge::Top | ResizeEdge::Bottom)) if h > 0 => fit(b, (i32::MAX, h)),
            ((w, h), _) if w > 0 && h > 0 => fit(b, (w, h)),
            _ if self.free.0 > 0 && self.taken => fit(b, self.free),
            _ => own,
        }
    }

    fn arrange(&self) -> Place {
        let bar = self.bar_height();
        if self.viewport.is_some() && self.filled() && self.want.0 > 0 && self.want.1 > bar {
            return within(self.buf, self.want, bar);
        }
        let picture = if self.viewport.is_some() { self.choose() } else { self.buf };
        Place { window: (picture.0, picture.1 + bar), picture, at: (0, bar) }
    }

    /// Sizes everything for a `w` x `h` buffer; the caller commits the surface and then
    /// calls `committed`.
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
        let p = self.arrange();
        let size = p.picture;
        let changed = size != std::mem::replace(&mut self.size, size);
        if !self.filled() {
            self.free = size;
        }
        if let Some(v) = &self.viewport {
            if size == buf { v.set_destination(-1, -1) } else { v.set_destination(size.0, size.1) }
        }
        // The window's corner, seen from the picture.
        let (x, y, ww, wh) = (-p.at.0, -p.at.1, p.window.0, p.window.1);
        if let Some(l) = &self.border {
            if self.maximized || self.fullscreen { l.hide() } else { l.place(x - GRAB, y - GRAB, ww + 2 * GRAB, wh + 2 * GRAB) }
        }
        let bar = self.bar_height();
        if let Some(black) = &self.black {
            let mut boxes = p.black(bar);
            if let (true, Some(b)) = (self.fullscreen && p.at.1 > 0, &mut boxes[0]) {
                // One further than the screen: at its very edge Mutter would find nothing.
                (b.1, b.3) = (b.1 - 1, b.3 + 1);
            }
            for (l, r) in black.iter().zip(boxes) {
                match r {
                    Some((bx, by, bw, bh)) => l.place(x + bx, y + by, bw, bh),
                    None => l.hide(),
                }
            }
        }
        let mut left = 0;
        if let Some(l) = &self.strip {
            left = ww;
            l.place(x - left, y, left, wh);
        }
        let resized = p != std::mem::replace(&mut self.place, p);
        if let Some(panel) = self.panel.as_mut().filter(|_| resized) {
            panel.bar.close();
            panel.strip.sub.set_position(x, y);
            panel.strip.sub.set_sync(); // together with the picture, this once
            panel.waits = true;
            self.draw();
        }
        self.xs.set_window_geometry(x - left, y, ww + left, wh);
        if changed && self.edge.is_none() {
            println!("viewer: window {}x{} for a {}x{} frame", size.0, size.1, buf.0, buf.1);
        }
    }

    pub fn committed(&mut self) {
        if let Some(p) = self.panel.as_mut().filter(|p| p.waits) {
            p.strip.sub.set_desync();
            p.waits = false;
        }
    }

    /// After a configure with no new frame at hand.
    pub fn relayout(&mut self) {
        if self.dirty && self.buf.0 > 0 {
            self.layout(self.buf.0 as u32, self.buf.1 as u32);
            self.surface.commit();
            self.committed();
        }
    }

    // --- the bar

    /// Draws the bar and the menu if they would look different now.
    pub fn refresh(&mut self, shortcuts: bool, control: bool) {
        if let Some(p) = self.panel.as_mut() {
            (p.bar.look.shortcuts, p.bar.look.control) = (shortcuts, control);
            if p.reveal_at.is_some_and(|t| now_ns() >= t) {
                (p.reveal_at, p.revealed) = (None, true);
            }
        }
        if self.buf.0 > 0 {
            self.draw();
        }
    }

    /// The desktop has told a setting; `refresh` draws the bar.
    pub fn follow(&mut self, s: Setting) {
        let Some(p) = self.panel.as_mut() else { return };
        match s {
            Setting::Light(on) => p.bar.look.light = on,
            Setting::Buttons(b) if b != p.bar.look.buttons => {
                p.bar.look.buttons = b;
                // Everything has moved, but not the pointer.
                p.bar.close();
                let under = (self.over == Over::Bar).then(|| p.bar.bar_at(self.pointer.0));
                p.bar.hover(under);
            }
            Setting::Buttons(_) => {}
        }
    }

    fn draw(&mut self) {
        let Some(p) = self.panel.as_mut() else { return };
        let l = &mut p.bar.look;
        (l.width, l.scale) = (self.place.window.0, self.scale);
        (l.maximized, l.fullscreen, l.tiled, l.active) = (self.maximized, self.fullscreen, self.tiled, self.active);
        let shown = !self.fullscreen || p.revealed;
        let now = (p.bar.key(), shown);
        if p.drawn.replace(now) == Some(now) {
            return;
        }
        let menu = p.bar.menu_place().filter(|_| shown);
        if let Some((x, y, ..)) = menu {
            p.menu.sub.set_position(x, y); // takes effect with the bar's commit
        }
        p.menu.show(&p.shm, menu.and_then(|_| p.bar.draw_menu()), menu.map_or((1, 1), |m| (m.2, m.3)), &self.qh);
        p.strip.show(&p.shm, shown.then(|| p.bar.draw()), (self.place.window.0.max(1), bar::HEIGHT), &self.qh);
    }

    /// When `refresh` has something to do by itself.
    pub fn wake(&self) -> Option<u64> {
        self.panel.as_ref().and_then(|p| p.reveal_at)
    }

    pub fn menu_open(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.bar.is_open())
    }

    pub fn close_menu(&mut self) {
        if let Some(p) = self.panel.as_mut() {
            p.bar.close();
        }
    }

    /// A key went down while a menu is open.
    pub fn menu_key(&mut self, code: u32) -> Option<Action> {
        self.panel.as_mut()?.bar.press_key(code)
    }

    // --- pointer

    fn part(&self, s: &wl_surface::WlSurface) -> Over {
        let is = |l: &Option<Layer>| l.as_ref().is_some_and(|l| l.surface == *s);
        match &self.panel {
            Some(p) if p.strip.surface == *s => Over::Bar,
            Some(p) if p.menu.surface == *s => Over::Menu,
            _ if is(&self.border) => Over::Border(ResizeEdge::None), // until `hover`
            _ => match self.black.as_ref().and_then(|b| b.iter().position(|l| l.surface == *s)) {
                Some(i) => Over::Black(i == 0 && self.place.at.0 == 0 && self.place.at.1 > 0),
                None => Over::Picture,
            },
        }
    }

    fn shape(&mut self, ptr: &wl_pointer::WlPointer, shape: Shape) {
        if self.cursor.is_none() {
            self.cursor = self.cursors.as_ref().map(|m| m.get_pointer(ptr, &self.qh, ()));
        }
        if let Some(c) = &self.cursor {
            c.set_shape(self.serial, shape);
        }
    }

    /// The pointer is at this place of the part it is on, which isn't the picture.
    fn hover(&mut self, ptr: &wl_pointer::WlPointer, x: f64, y: f64) {
        self.pointer = (x, y);
        let mut target = None;
        match self.over {
            Over::Border(was) => {
                let edge = edge_at(x - GRAB as f64, y - GRAB as f64, self.place.window);
                self.over = Over::Border(edge);
                if edge != was {
                    self.shape(ptr, match edge {
                        ResizeEdge::Left | ResizeEdge::Right => Shape::EwResize,
                        ResizeEdge::Top | ResizeEdge::Bottom => Shape::NsResize,
                        ResizeEdge::TopLeft | ResizeEdge::BottomRight => Shape::NwseResize,
                        _ => Shape::NeswResize,
                    });
                }
            }
            Over::Bar => target = self.panel.as_ref().map(|p| p.bar.bar_at(x)),
            Over::Menu => target = self.panel.as_ref().and_then(|p| p.bar.menu_at(y)),
            Over::Black(_) => self.at_top(x, y),
            Over::Picture => {}
        }
        if let Some(p) = self.panel.as_mut() {
            p.bar.hover(target);
        }
    }

    /// In full screen: resting at the middle of the top edge brings the bar, going back to
    /// the picture hides it.
    fn at_top(&mut self, x: f64, y: f64) {
        let (width, top, edge) = match self.over {
            Over::Black(top) => (self.place.window.0, top, 2.0), // it starts one above the screen
            _ => (self.size.0, self.place.at.1 == 0, 1.0),
        };
        let third = width as f64 / 3.0;
        let there = self.fullscreen && top && y < edge && (third..2.0 * third).contains(&x);
        if let Some(p) = self.panel.as_mut() {
            if !there {
                p.reveal_at = None;
                p.revealed &= p.bar.is_open();
            } else if p.reveal_at.is_none() && !p.revealed {
                p.reveal_at = Some(now_ns() + REVEAL_NS);
            }
        }
    }

    fn toggle_maximized(&self) {
        if self.fullscreen {
            self.top.unset_fullscreen();
        } else if self.maximized {
            self.top.unset_maximized();
        } else {
            self.top.set_maximized();
        }
    }
}

impl State {
    /// What the pointer does on the window's own parts; false if it is the guest's.
    pub fn window_pointer(&mut self, ptr: &wl_pointer::WlPointer, ev: &wl_pointer::Event) -> bool {
        use wl_pointer::{ButtonState::Pressed, Event};
        let Some(w) = self.win.as_mut() else { return false };
        match *ev {
            Event::Enter { serial, ref surface, surface_x, surface_y } => {
                (w.over, w.serial) = (w.part(surface), serial);
                if w.over == Over::Picture {
                    w.at_top(surface_x, surface_y);
                    if !self.input.enabled() {
                        w.shape(ptr, Shape::Default); // no guest to say how it looks
                        return true;
                    }
                    return false;
                }
                w.shape(ptr, Shape::Default);
                w.hover(ptr, surface_x, surface_y);
            }
            Event::Motion { surface_x, surface_y, .. } => {
                if w.over == Over::Picture {
                    w.at_top(surface_x, surface_y);
                    return false;
                }
                w.hover(ptr, surface_x, surface_y);
            }
            Event::Leave { .. } => {
                if let Some(p) = w.panel.as_mut() {
                    p.reveal_at = None;
                    p.bar.hover(None);
                }
                return std::mem::replace(&mut w.over, Over::Picture) != Over::Picture;
            }
            Event::Button { serial, time, button, state } => {
                let down = state == WEnum::Value(Pressed);
                if matches!(w.over, Over::Picture | Over::Black(_)) {
                    // A click beside an open menu only closes it.
                    let closes = down && w.menu_open();
                    if closes {
                        w.close_menu();
                    }
                    return closes || w.over != Over::Picture;
                }
                self.window_button(serial, time, button, down);
            }
            Event::Axis { .. } | Event::AxisDiscrete { .. } => return w.over != Over::Picture,
            _ => return false,
        }
        true
    }

    fn window_button(&mut self, serial: u32, time: u32, button: u32, down: bool) {
        let (Some(w), Some(seat)) = (self.win.as_mut(), self.input.seat.as_ref()) else { return };
        if let Over::Border(edge) = w.over {
            if (button, down) == (LEFT, true) {
                w.edge = Some(edge);
                w.actual = false;
                w.top.resize(seat, serial, edge);
            }
            return;
        }
        let Some(p) = w.panel.as_mut() else { return };
        match (button, down) {
            (LEFT, true) => {
                if !p.bar.press() {
                    w.pressed_ms = None;
                } else if w.pressed_ms.take().is_some_and(|t| time.wrapping_sub(t) < DOUBLE_MS) {
                    w.toggle_maximized();
                } else {
                    w.pressed_ms = Some(time);
                    if !w.fullscreen {
                        w.top._move(seat, serial);
                    }
                }
            }
            (LEFT, false) => {
                if let Some(a) = p.bar.release() {
                    self.act(a);
                }
            }
            (RIGHT, true) if p.bar.key().2 == Some(Target::Title) => {
                p.bar.close();
                w.top.show_window_menu(seat, serial, w.pointer.0 as i32, w.pointer.1 as i32);
            }
            _ => {}
        }
    }

    pub fn act(&mut self, a: Action) {
        let Some(w) = self.win.as_mut() else { return };
        match a {
            Action::Minimize => w.top.set_minimized(),
            Action::Maximize => w.toggle_maximized(),
            Action::Close => self.running = false,
            Action::FullScreen if w.fullscreen => w.top.unset_fullscreen(),
            Action::FullScreen => w.top.set_fullscreen(None),
            Action::ActualSize => (w.actual, w.taken, w.dirty) = (true, true, true),
            Action::ShutDown => self.input.shut_down(),
            Action::Reset => self.input.command("system_reset"),
            Action::CutPower => self.input.command("quit"),
            Action::Shortcuts => self.input.toggle_shortcuts(),
            Action::Keys(codes) => self.input.tap(codes),
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for State {
    fn event(st: &mut Self, _: &wp_fractional_scale_v1::WpFractionalScaleV1, ev: wp_fractional_scale_v1::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let (wp_fractional_scale_v1::Event::PreferredScale { scale }, Some(w)) = (ev, st.win.as_mut()) {
            w.scale = scale as f64 / 120.0;
        }
    }
}

delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: wl_subcompositor::WlSubcompositor);
delegate_noop!(State: wl_subsurface::WlSubsurface);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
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
    fn a_given_window_is_filled() {
        // Maximized: the bar takes height, so black goes left and right.
        let p = within((1920, 1080), (1920, 1080), 40);
        assert_eq!(p, Place { window: (1920, 1080), picture: (1849, 1040), at: (35, 40) });
        assert_eq!(p.black(40), [Some((0, 40, 35, 1040)), Some((1884, 40, 36, 1040))]);
        // Half a screen: above and below, under the bar.
        let p = within((1920, 1080), (960, 1080), 40);
        assert_eq!(p, Place { window: (960, 1080), picture: (960, 540), at: (0, 290) });
        assert_eq!(p.black(40), [Some((0, 40, 960, 250)), Some((0, 830, 960, 250))]);
        // Full screen: nothing but the picture.
        let p = within((1920, 1080), (1920, 1080), 0);
        assert_eq!(p, Place { window: (1920, 1080), picture: (1920, 1080), at: (0, 0) });
        assert_eq!(p.black(0), [None, None]);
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
