//! Input forwarding: the viewer window's wl_pointer/wl_keyboard become QMP
//! `input-send-event` commands for QEMU's virtio-tablet-pci (absolute pointer)
//! and virtio-keyboard-pci. Standard QMP, no protocol of our own.
//!
//! Keys go as QEMU "qnum" numbers (XT set 1, 0x80 for E0-prefixed keys), which
//! QEMU maps back to Linux keycodes for virtio-input; the guest's own keymap
//! applies. Pointer coordinates are scaled to QEMU's 0..0x7fff abs range over
//! the picture's size in the window. Events are sent once per wl_pointer.frame (or
//! per key), so a burst of motion becomes one QMP command.
//!
//! Host shortcuts (Super, Alt+Tab) are inhibited while the window has keyboard
//! focus, through zwp_keyboard_shortcuts_inhibit_v1; a tap on Right Ctrl alone
//! toggles that (the key itself still reaches the guest). Right Ctrl + F is full screen.
//! What happens on the bar and the edges is not for the guest: src/window.rs.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use wayland_client::protocol::{wl_keyboard, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1, zwp_keyboard_shortcuts_inhibitor_v1,
};

use crate::bar::Action;
use crate::State;

const KEY_RIGHTCTRL: u32 = 97;
const KEY_F: u32 = 33;
const ABS_MAX: f64 = 32767.0;

/// Linux evdev keycode -> QEMU qnum. Codes 1..=83 are the same number in both.
fn qnum(code: u32) -> Option<u32> {
    Some(match code {
        1..=83 => code,
        86 => 0x56,  // 102ND (< >)
        87 => 0x57,  // F11
        88 => 0x58,  // F12
        96 => 0x9c,  // KP Enter
        97 => 0x9d,  // Right Ctrl
        98 => 0xb5,  // KP /
        99 => 0xb7,  // SysRq / Print
        100 => 0xb8, // Right Alt
        102 => 0xc7, // Home
        103 => 0xc8, // Up
        104 => 0xc9, // Page Up
        105 => 0xcb, // Left
        106 => 0xcd, // Right
        107 => 0xcf, // End
        108 => 0xd0, // Down
        109 => 0xd1, // Page Down
        110 => 0xd2, // Insert
        111 => 0xd3, // Delete
        113 => 0xa0, // Mute
        114 => 0xae, // Volume Down
        115 => 0xb0, // Volume Up
        119 => 0xc6, // Pause
        125 => 0xdb, // Left Meta (Super)
        126 => 0xdc, // Right Meta
        127 => 0xdd, // Compose / Menu
        _ => return None,
    })
}

fn button_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0x110 => "left",
        0x111 => "right",
        0x112 => "middle",
        0x113 => "side",
        0x114 => "extra",
        _ => return None,
    })
}

pub struct Input {
    qmp: Option<UnixStream>,
    /// Where QEMU's agent in the guest answers, if it is there.
    agent: Option<PathBuf>,
    /// JSON InputEvent objects waiting for the next flush.
    events: Vec<String>,
    held_keys: HashSet<u32>,
    held_buttons: HashSet<u32>,
    /// Size of the picture on the desktop: pointer coordinates are relative to it.
    pub size: (i32, i32),
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    surface: Option<wl_surface::WlSurface>,
    pub seat: Option<wl_seat::WlSeat>,
    inhibit_mgr: Option<zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1>,
    inhibitor: Option<zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1>,
    pub want_inhibit: bool,
    focused: bool,
    rctrl_alone: bool,
    scroll_acc: (f64, f64),
    pub sent: u64,
}

impl Input {
    /// `qmp`: QEMU's QMP socket, or None to show frames only.
    pub fn new(qmp_path: Option<&str>, agent: Option<PathBuf>) -> Input {
        let qmp = qmp_path.and_then(|p| match qmp_connect(p) {
            Ok(s) => { println!("viewer: input -> QMP {p}"); Some(s) }
            Err(e) => { eprintln!("viewer: QMP {p}: {e}; input not forwarded"); None }
        });
        Input {
            qmp, agent, events: Vec::new(), held_keys: HashSet::new(), held_buttons: HashSet::new(),
            size: (0, 0), pointer: None, keyboard: None, surface: None, seat: None,
            inhibit_mgr: None, inhibitor: None, want_inhibit: true, focused: false, rctrl_alone: false,
            scroll_acc: (0.0, 0.0), sent: 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.qmp.is_some()
    }

    pub fn setup(&mut self, surface: &wl_surface::WlSurface, seat: Option<wl_seat::WlSeat>,
                 mgr: Option<zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1>) {
        self.surface = Some(surface.clone());
        self.seat = seat;
        self.inhibit_mgr = mgr;
    }

    /// The QMP socket, for the poll set: replies are read and dropped.
    pub fn fd(&self) -> i32 {
        use std::os::fd::AsRawFd;
        self.qmp.as_ref().map_or(-1, |s| s.as_raw_fd())
    }

    pub fn drain_replies(&mut self) {
        let mut buf = [0u8; 4096];
        if let Some(s) = self.qmp.as_mut() {
            loop {
                match s.read(&mut buf) {
                    Ok(0) => { eprintln!("viewer: QMP closed; input off"); self.qmp = None; break; }
                    Ok(n) => {
                        let txt = String::from_utf8_lossy(&buf[..n]);
                        if txt.contains("\"error\"") {
                            eprintln!("viewer: QMP: {}", txt.trim());
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => { eprintln!("viewer: QMP read: {e}; input off"); self.qmp = None; break; }
                }
            }
        }
    }

    pub fn flush(&mut self) {
        if self.events.is_empty() {
            return;
        }
        let Some(s) = self.qmp.as_mut() else { self.events.clear(); return };
        let cmd = format!("{{\"execute\":\"input-send-event\",\"arguments\":{{\"events\":[{}]}}}}\n",
                          self.events.join(","));
        self.events.clear();
        // The socket is non-blocking; a command is small and QEMU reads promptly,
        // so a short write means QEMU is stuck: drop input rather than block frames.
        match s.write(cmd.as_bytes()) {
            Ok(n) if n == cmd.len() => self.sent += 1,
            Ok(_) | Err(_) => eprintln!("viewer: QMP write failed; input event dropped"),
        }
    }

    /// A QMP command without arguments.
    pub fn command(&mut self, name: &str) {
        let Some(s) = self.qmp.as_mut() else { return };
        println!("viewer: {name}");
        if let Err(e) = s.write_all(format!("{{\"execute\":\"{name}\"}}\n").as_bytes()) {
            eprintln!("viewer: QMP {name}: {e}");
        }
    }

    /// Asks the guest to shut down, as desklab-service does: through QEMU's agent, and with
    /// the power button when none answers (some desktops then ask their user).
    pub fn shut_down(&mut self) {
        let Some(mut qmp) = self.qmp.as_ref().and_then(|s| s.try_clone().ok()) else { return };
        let agent = self.agent.clone();
        println!("viewer: asking the guest to shut down");
        std::thread::spawn(move || {
            let asked = agent.ok_or_else(|| std::io::ErrorKind::NotFound.into()).and_then(|a| agent_shutdown(&a));
            if let Err(e) = asked {
                println!("viewer: no agent in the guest ({e}); pressing its power button");
                if let Err(e) = qmp.write_all(b"{\"execute\":\"system_powerdown\"}\n") {
                    eprintln!("viewer: QMP system_powerdown: {e}");
                }
            }
        });
    }

    /// Presses these keys together and lets them go.
    pub fn tap(&mut self, codes: &[u32]) {
        for &c in codes {
            self.key(c, true);
        }
        self.flush();
        for &c in codes.iter().rev() {
            self.key(c, false);
        }
        self.flush();
    }

    pub fn toggle_shortcuts(&mut self) {
        self.want_inhibit = !self.want_inhibit;
        println!("viewer: host shortcuts {}", if self.want_inhibit { "go to the guest" } else { "stay on the host" });
    }

    fn key(&mut self, code: u32, down: bool) {
        let Some(q) = qnum(code) else { return };
        if down { self.held_keys.insert(code); } else if !self.held_keys.remove(&code) { return; }
        self.events.push(format!(
            "{{\"type\":\"key\",\"data\":{{\"down\":{down},\"key\":{{\"type\":\"number\",\"data\":{q}}}}}}}"));
    }

    fn button(&mut self, name: &str, down: bool) {
        self.events.push(format!("{{\"type\":\"btn\",\"data\":{{\"down\":{down},\"button\":\"{name}\"}}}}"));
    }

    /// Sends the position; returns it as fractions of the picture.
    fn motion(&mut self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (w, h) = self.size;
        if w <= 0 || h <= 0 {
            return None;
        }
        let ax = (x / w as f64 * ABS_MAX).clamp(0.0, ABS_MAX) as u32;
        let ay = (y / h as f64 * ABS_MAX).clamp(0.0, ABS_MAX) as u32;
        // Only the last position in a frame matters.
        self.events.retain(|e| !e.starts_with("{\"type\":\"abs\""));
        self.events.push(format!("{{\"type\":\"abs\",\"data\":{{\"axis\":\"x\",\"value\":{ax}}}}}"));
        self.events.push(format!("{{\"type\":\"abs\",\"data\":{{\"axis\":\"y\",\"value\":{ay}}}}}"));
        Some((ax as f64 / ABS_MAX, ay as f64 / ABS_MAX))
    }

    fn wheel(&mut self, name: &str) {
        self.button(name, true);
        self.button(name, false);
    }

    /// Releases everything the guest thinks is held (focus left the window).
    fn release_all(&mut self) {
        for k in self.held_keys.clone() {
            self.key(k, false);
        }
        for b in std::mem::take(&mut self.held_buttons) {
            if let Some(n) = button_name(b) {
                self.button(n, false);
            }
        }
        self.flush();
    }

    /// Asks the desktop for its shortcuts, or gives them back, if that has changed.
    pub fn set_inhibit(&mut self, qh: &QueueHandle<State>) {
        let on = self.want_inhibit && self.focused;
        match (on, self.inhibitor.is_some()) {
            (true, false) => {
                if let (Some(m), Some(s), Some(seat)) = (&self.inhibit_mgr, &self.surface, &self.seat) {
                    self.inhibitor = Some(m.inhibit_shortcuts(s, seat, qh, ()));
                }
            }
            (false, true) => self.inhibitor.take().unwrap().destroy(),
            _ => {}
        }
    }
}

/// Fails within 2 s when no agent answers.
fn agent_shutdown(socket: &Path) -> std::io::Result<()> {
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
    s.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
    // The channel may hold answers to someone before us; ours is the one with our number.
    let id = std::process::id();
    s.write_all(format!("{{\"execute\":\"guest-sync\",\"arguments\":{{\"id\":{id}}}}}\n").as_bytes())?;
    let mut lines = BufReader::new(s.try_clone()?).lines();
    loop {
        let line = lines.next().ok_or(std::io::ErrorKind::UnexpectedEof)??;
        if line.replace(' ', "").contains(&format!("\"return\":{id}}}")) {
            break;
        }
    }
    // It answers only when it can't.
    s.write_all(b"{\"execute\":\"guest-shutdown\"}\n")?;
    match lines.next() {
        Some(Ok(line)) if line.contains("\"error\"") => Err(std::io::Error::other(line)),
        _ => Ok(()),
    }
}

fn qmp_connect(path: &str) -> std::io::Result<UnixStream> {
    let s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?; // greeting
    if !line.contains("QMP") {
        return Err(std::io::Error::other(format!("not a QMP greeting: {}", line.trim())));
    }
    (&s).write_all(b"{\"execute\":\"qmp_capabilities\"}\n")?;
    line.clear();
    r.read_line(&mut line)?;
    if !line.contains("return") {
        return Err(std::io::Error::other(format!("qmp_capabilities: {}", line.trim())));
    }
    s.set_nonblocking(true)?;
    Ok(s)
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, ev: wl_seat::Event, _: &(),
             _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = ev else { return };
        let inp = &mut st.input;
        if caps.contains(wl_seat::Capability::Pointer) && inp.pointer.is_none() {
            inp.pointer = Some(seat.get_pointer(qh, ()));
        }
        if caps.contains(wl_seat::Capability::Keyboard) && inp.keyboard.is_none() {
            inp.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(st: &mut Self, ptr: &wl_pointer::WlPointer, ev: wl_pointer::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        use wl_pointer::Event;
        if st.window_pointer(ptr, &ev) {
            return;
        }
        let inp = &mut st.input;
        match ev {
            Event::Enter { serial, surface_x, surface_y, .. } => {
                // Invisible until the guest says what its pointer looks like; without a
                // pointer plane it draws its own into the frame.
                let at = inp.motion(surface_x, surface_y);
                if let Some(c) = st.cursor.as_mut() {
                    c.enter(ptr, serial);
                    at.into_iter().for_each(|p| c.moved(p));
                }
            }
            Event::Leave { .. } => {
                if let Some(c) = st.cursor.as_mut() {
                    c.leave();
                }
                for b in std::mem::take(&mut inp.held_buttons) {
                    if let Some(n) = button_name(b) {
                        inp.button(n, false);
                    }
                }
                inp.flush();
            }
            Event::Motion { surface_x, surface_y, .. } => {
                if let (Some(p), Some(c)) = (inp.motion(surface_x, surface_y), st.cursor.as_mut()) {
                    c.moved(p);
                }
            }
            Event::Button { button, state, .. } => {
                let down = matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed));
                if let Some(n) = button_name(button) {
                    // One that went down on the window's own parts isn't the guest's to release.
                    let news = if down { inp.held_buttons.insert(button) } else { inp.held_buttons.remove(&button) };
                    if news {
                        inp.button(n, down);
                    }
                }
            }
            Event::AxisDiscrete { axis, discrete } => {
                let vertical = matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll));
                let name = match (vertical, discrete > 0) {
                    (true, true) => "wheel-down",
                    (true, false) => "wheel-up",
                    (false, true) => "wheel-right",
                    (false, false) => "wheel-left",
                };
                for _ in 0..discrete.unsigned_abs() {
                    inp.wheel(name);
                }
                // The matching Axis event follows; don't count it twice.
                if vertical { inp.scroll_acc.1 = f64::NAN } else { inp.scroll_acc.0 = f64::NAN }
            }
            Event::Axis { axis, value, .. } => {
                // Smooth scrolling (touchpad): one wheel step per 15 units.
                let vertical = matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll));
                let acc = if vertical { &mut inp.scroll_acc.1 } else { &mut inp.scroll_acc.0 };
                if acc.is_nan() {
                    *acc = 0.0;
                    return;
                }
                *acc += value;
                let mut steps = Vec::new();
                while acc.abs() >= 15.0 {
                    let pos = *acc > 0.0;
                    *acc -= 15.0f64.copysign(*acc);
                    steps.push(match (vertical, pos) {
                        (true, true) => "wheel-down",
                        (true, false) => "wheel-up",
                        (false, true) => "wheel-right",
                        (false, false) => "wheel-left",
                    });
                }
                for s in steps {
                    inp.wheel(s);
                }
            }
            Event::Frame => inp.flush(),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, _: &(),
             _: &Connection, qh: &QueueHandle<Self>) {
        use wl_keyboard::Event;
        let inp = &mut st.input;
        match ev {
            Event::Enter { .. } => {
                inp.focused = true;
                inp.set_inhibit(qh);
            }
            Event::Leave { .. } => {
                inp.focused = false;
                inp.release_all();
                inp.set_inhibit(qh);
                if let Some(w) = st.win.as_mut() {
                    w.close_menu();
                }
            }
            Event::Key { key, state, .. } => {
                let down = matches!(state, WEnum::Value(wl_keyboard::KeyState::Pressed));
                if down && st.win.as_ref().is_some_and(|w| w.menu_open()) {
                    if let Some(a) = st.win.as_mut().and_then(|w| w.menu_key(key)) {
                        st.act(a);
                    }
                    return;
                }
                if (key, down) == (KEY_F, true) && inp.rctrl_alone {
                    // To the guest it was a tap on Right Ctrl.
                    inp.rctrl_alone = false;
                    inp.key(KEY_RIGHTCTRL, false);
                    inp.flush();
                    st.act(Action::FullScreen);
                    return;
                }
                if key == KEY_RIGHTCTRL {
                    if down {
                        inp.rctrl_alone = true;
                    } else if std::mem::take(&mut inp.rctrl_alone) {
                        inp.toggle_shortcuts();
                    }
                } else if down {
                    inp.rctrl_alone = false;
                }
                inp.key(key, down);
                inp.flush();
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1, ()> for State {
    fn event(_: &mut Self, _: &zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1,
             ev: zwp_keyboard_shortcuts_inhibitor_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwp_keyboard_shortcuts_inhibitor_v1::Event;
        match ev {
            Event::Active => println!("viewer: host shortcuts inhibited (Right Ctrl tap toggles)"),
            Event::Inactive => println!("viewer: host shortcuts active"),
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(State: ignore zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1);
