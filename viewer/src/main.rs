//! desklab-viewer: shows dma-buf frames from a dlp producer (tools/present/dlp.h)
//! in a Wayland window, with no CPU copy: each buffer becomes a wl_buffer
//! through zwp_linux_dmabuf_v1, and wp_presentation reports when it was shown.
//!
//!   desklab-viewer SOCKET [--title NAME] [--window-title TEXT] [--app-id ID] [--qmp QMP.sock [--agent AGENT.sock]]
//!                  [--log FILE.csv] [--fullscreen] [--target-fps N [--lead-us N]]
//!
//! The window can be resized; the picture is scaled to it (src/window.rs). Its bar has the
//! VM's name (--title), menus and buttons (src/bar.rs), as the desktop likes them (src/desktop.rs).
//! The desktop's own lists show --window-title, or else the name. --app-id is the name of the
//! .desktop file that has the window's icon, for a VM manager with one of its own.
//! With --qmp, keyboard and pointer input in the window go to QEMU (src/input.rs).
//! --agent is where QEMU's agent in the guest answers, for a clean shutdown.
//!
//! The producer listens on SOCKET; the viewer connects and sends HELLO with
//! the format/modifier pairs the compositor offers. On EOF it prints a summary.

mod bar;
mod cursor;
mod desktop;
mod draw;
mod input;
mod proto;
mod sync;
mod window;

use std::collections::HashMap;
use std::io::Write as _;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_callback, wl_compositor, wl_output, wl_registry, wl_seat, wl_surface};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1, zwp_linux_dmabuf_v1,
};
use wayland_protocols::wp::commit_timing::v1::client::{wp_commit_timer_v1, wp_commit_timing_manager_v1};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

/// A frame that waited this long for the compositor to ask for one is committed
/// anyway. A hidden window or a dark screen gets no frame callbacks, and only a new
/// commit makes the compositor release the buffer before it, which the guest waits for.
const HIDDEN_NS: u64 = 100_000_000;

/// Set by SIGINT/SIGTERM: a producer like the backend never hangs up, so this
/// is how a run ends with its summary and log written.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn fourcc_str(f: u32) -> String {
    f.to_le_bytes().iter().map(|&c| c as char).collect()
}

// ---------------------------------------------------------------- socket

fn connect(path: &str) -> std::io::Result<OwnedFd> {
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let mut sa: libc::sockaddr_un = std::mem::zeroed();
        sa.sun_family = libc::AF_UNIX as _;
        let b = path.as_bytes();
        if b.len() >= sa.sun_path.len() {
            return Err(std::io::Error::other("socket path too long"));
        }
        for (i, &c) in b.iter().enumerate() {
            sa.sun_path[i] = c as _;
        }
        let r = libc::connect(
            fd.as_raw_fd(),
            &sa as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_un>() as u32,
        );
        if r < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd)
    }
}

fn send(fd: RawFd, msg: &[u8]) -> std::io::Result<()> {
    let n = unsafe { libc::send(fd, msg.as_ptr() as *const _, msg.len(), libc::MSG_NOSIGNAL) };
    if n != msg.len() as isize {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// One packet and the fds that came with it. Ok(None): would block. Empty
/// packet with no fds: the producer hung up.
fn recv(fd: RawFd, buf: &mut [u8]) -> std::io::Result<Option<(usize, Vec<OwnedFd>)>> {
    unsafe {
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr() as *mut _, iov_len: buf.len() };
        let space = libc::CMSG_SPACE((std::mem::size_of::<RawFd>() * proto::MAX_PLANES) as u32) as usize;
        let mut cbuf = vec![0u8; space];
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = &mut iov;
        m.msg_iovlen = 1;
        m.msg_control = cbuf.as_mut_ptr() as *mut _;
        m.msg_controllen = space as _;
        let n = libc::recvmsg(fd, &mut m, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC);
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(e);
        }
        let mut fds = Vec::new();
        let mut c = libc::CMSG_FIRSTHDR(&m);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(c) as *const RawFd;
                let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
                for i in 0..count {
                    fds.push(OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i))));
                }
            }
            c = libc::CMSG_NXTHDR(&m, c);
        }
        if m.msg_flags & libc::MSG_TRUNC != 0 {
            return Err(std::io::Error::other("message truncated"));
        }
        Ok(Some((n as usize, fds)))
    }
}

// ---------------------------------------------------------------- state

#[derive(Default, Clone)]
struct Rec {
    seq: u64,
    buffer: u32,
    t_submit: u64,
    t_ready: u64,
    t_recv: u64,
    t_commit: u64,
    t_presented: u64,
    refresh_ns: u32,
    flags: u32,
}

struct Buf {
    wl: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct Feedback {
    table: Vec<(u32, u64)>,
    formats: Vec<(u32, u64)>,
    tranche: Vec<u16>,
    done: bool,
}

struct State {
    running: bool,
    configured: bool,
    win: Option<window::Window>,
    cursor: Option<cursor::Cursor>,
    feedback: Feedback,
    clock_id: u32,
    // events gathered during dispatch, handled after it
    released: Vec<u32>,
    frame_done: bool,
    presented: Vec<(u64, u64, u32, u32)>, // seq, t, refresh, flags
    // zwp_linux_buffer_params_v1.create's answer: the buffer, or None if it failed
    created: Option<Option<wl_buffer::WlBuffer>>,
    input: input::Input,
    output_mhz: i32, // the fastest output's current refresh, 0 until known
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents,
             _: &Connection, _: &QueueHandle<Self>) {}
}
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1);
delegate_noop!(State: ignore zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1);
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(st: &mut Self, _: &wl_output::WlOutput, ev: wl_output::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Mode { flags: WEnum::Value(f), refresh, .. } = ev {
            if f.contains(wl_output::Mode::Current) {
                st.output_mhz = st.output_mhz.max(refresh);
            }
        }
    }
}
delegate_noop!(State: ignore zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1);
/// Buffer id of a wl_buffer, set once `create` answers (u32::MAX until then).
type BufId = Arc<AtomicU32>;

impl Dispatch<zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, ()> for State {
    fn event(st: &mut Self, _: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
             ev: zwp_linux_buffer_params_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            zwp_linux_buffer_params_v1::Event::Created { buffer } => st.created = Some(Some(buffer)),
            zwp_linux_buffer_params_v1::Event::Failed => st.created = Some(None),
            _ => {}
        }
    }
    event_created_child!(State, zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (wl_buffer::WlBuffer, Arc::new(AtomicU32::new(u32::MAX))),
    ]);
}
delegate_noop!(State: ignore wp_commit_timing_manager_v1::WpCommitTimingManagerV1);
delegate_noop!(State: ignore wp_commit_timer_v1::WpCommitTimerV1);

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, ev: xdg_wm_base::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(st: &mut Self, xs: &xdg_surface::XdgSurface, ev: xdg_surface::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            xs.ack_configure(serial);
            st.configured = true;
            if let Some(w) = st.win.as_mut() {
                w.dirty = true;
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(st: &mut Self, _: &xdg_toplevel::XdgToplevel, ev: xdg_toplevel::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        use xdg_toplevel::Event;
        match (ev, st.win.as_mut()) {
            (Event::Close, _) => st.running = false,
            (Event::Configure { width, height, states }, Some(w)) => w.configure(width, height, &states),
            (Event::ConfigureBounds { width, height }, Some(w)) => w.configure_bounds(width, height),
            _ => {}
        }
    }
}

impl Dispatch<zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, ()> for State {
    fn event(st: &mut Self, _: &zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
             ev: zwp_linux_dmabuf_feedback_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwp_linux_dmabuf_feedback_v1::Event;
        let fb = &mut st.feedback;
        match ev {
            Event::FormatTable { fd, size } => unsafe {
                let p = libc::mmap(std::ptr::null_mut(), size as usize, libc::PROT_READ, libc::MAP_PRIVATE,
                                   fd.as_raw_fd(), 0);
                if p == libc::MAP_FAILED {
                    eprintln!("viewer: cannot map the dmabuf format table");
                    return;
                }
                let b = std::slice::from_raw_parts(p as *const u8, size as usize);
                fb.table = b.chunks_exact(16)
                    .map(|c| (u32::from_le_bytes(c[0..4].try_into().unwrap()),
                              u64::from_le_bytes(c[8..16].try_into().unwrap())))
                    .collect();
                libc::munmap(p, size as usize);
            },
            Event::TrancheFormats { indices } => {
                fb.tranche.extend(indices.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
            }
            Event::TrancheDone => {
                for &i in &fb.tranche {
                    if let Some(&f) = fb.table.get(i as usize) {
                        if !fb.formats.contains(&f) {
                            fb.formats.push(f);
                        }
                    }
                }
                fb.tranche.clear();
            }
            Event::Done => fb.done = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufId> for State {
    fn event(st: &mut Self, _: &wl_buffer::WlBuffer, ev: wl_buffer::Event, id: &BufId,
             _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = ev {
            st.released.push(id.load(Ordering::Relaxed));
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(st: &mut Self, _: &wl_callback::WlCallback, ev: wl_callback::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = ev {
            st.frame_done = true;
        }
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for State {
    fn event(st: &mut Self, _: &wp_presentation::WpPresentation, ev: wp_presentation::Event, _: &(),
             _: &Connection, _: &QueueHandle<Self>) {
        if let wp_presentation::Event::ClockId { clk_id } = ev {
            st.clock_id = clk_id;
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, u64> for State {
    fn event(st: &mut Self, _: &wp_presentation_feedback::WpPresentationFeedback,
             ev: wp_presentation_feedback::Event, seq: &u64, _: &Connection, _: &QueueHandle<Self>) {
        use wp_presentation_feedback::Event;
        match ev {
            Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, refresh, flags, .. } => {
                let t = (((tv_sec_hi as u64) << 32) | tv_sec_lo as u64) * 1_000_000_000 + tv_nsec as u64;
                let f = match flags {
                    WEnum::Value(k) => k.bits(),
                    WEnum::Unknown(v) => v,
                };
                st.presented.push((*seq, t, refresh, f));
            }
            Event::Discarded => st.presented.push((*seq, 0, 0, proto::DISCARDED)),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- stats

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((p / 100.0) * (v.len() - 1) as f64).round() as usize]
}

fn summary(recs: &[Rec], target_fps: f64) {
    let shown: Vec<&Rec> = recs.iter().filter(|r| r.t_presented != 0).collect();
    let discarded = recs.iter().filter(|r| r.flags & proto::DISCARDED != 0).count();
    let replaced = recs.iter().filter(|r| r.flags & proto::REPLACED != 0).count();
    let zero_copy = shown.iter().filter(|r| r.flags & proto::ZERO_COPY != 0).count();
    println!("viewer: {} frames received, {} presented, {} discarded, {} replaced before commit, {} zero-copy (direct scanout)",
             recs.len(), shown.len(), discarded, replaced, zero_copy);
    if shown.len() < 2 {
        return;
    }
    let refresh = shown.iter().map(|r| r.refresh_ns as f64).fold(0.0, f64::max) / 1e6;
    let mut iv: Vec<f64> = shown.windows(2).map(|w| (w[1].t_presented as f64 - w[0].t_presented as f64) / 1e6).collect();
    let target_ms = if target_fps > 0.0 { 1000.0 / target_fps } else { refresh };
    let drops = iv.iter().filter(|&&x| x > 1.5 * target_ms).count();
    let span = (shown.last().unwrap().t_presented - shown[0].t_presented) as f64 / 1e9;
    let mut lat_ready: Vec<f64> = shown.iter().map(|r| (r.t_presented as f64 - r.t_ready as f64) / 1e6).collect();
    let mut lat_submit: Vec<f64> = shown.iter().map(|r| (r.t_presented as f64 - r.t_submit as f64) / 1e6).collect();
    let mut lat_recv: Vec<f64> = shown.iter().map(|r| (r.t_presented as f64 - r.t_recv as f64) / 1e6).collect();
    let mut wait: Vec<f64> = shown.iter().map(|r| (r.t_commit as f64 - r.t_recv as f64) / 1e6).collect();
    println!("viewer: display refresh {refresh:.3} ms; presented {:.2} fps over {span:.1} s; target interval {target_ms:.3} ms",
             (shown.len() - 1) as f64 / span);
    println!("viewer: interval p50 {:.3} p99 {:.3} max {:.3} ms; drops (>1.5x target) {} = {:.2} per 1000",
             pct(&mut iv, 50.0), pct(&mut iv, 99.0), pct(&mut iv, 100.0), drops,
             drops as f64 * 1000.0 / iv.len() as f64);
    for (name, v) in [("submit->presented", &mut lat_submit), ("ready->presented", &mut lat_ready),
                      ("recv->presented", &mut lat_recv), ("recv->commit", &mut wait)] {
        println!("viewer: {name:18} p50 {:.3} p95 {:.3} p99 {:.3} max {:.3} ms",
                 pct(v, 50.0), pct(v, 95.0), pct(v, 99.0), pct(v, 100.0));
    }
}

// ---------------------------------------------------------------- main

/// Display refreshes per produced frame for --target-fps (1 = every refresh).
fn pace_k(target_fps: f64, refresh_ns: u32) -> u64 {
    if target_fps <= 0.0 || refresh_ns == 0 {
        return 1;
    }
    ((1e9 / target_fps) / refresh_ns as f64).round().max(1.0) as u64
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut sock_path = None;
    let mut log_path = None;
    let mut fullscreen = false;
    let mut target_fps = 0.0;
    let mut lead_us: Option<u64> = None; // paced mode: how early to ask; default half a refresh
    let mut qmp_path: Option<String> = None;
    let mut agent = None;
    let mut title = None;
    let mut window_title = None;
    let mut app_id = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--log" => { i += 1; log_path = args.get(i).cloned(); }
            "--fullscreen" => fullscreen = true,
            "--qmp" => { i += 1; qmp_path = args.get(i).cloned(); }
            "--agent" => { i += 1; agent = args.get(i).map(Into::into); }
            "--title" => { i += 1; title = args.get(i).cloned(); }
            "--window-title" => { i += 1; window_title = args.get(i).cloned(); }
            "--app-id" => { i += 1; app_id = args.get(i).cloned(); }
            "--lead-us" => { i += 1; lead_us = args.get(i).and_then(|s| s.parse().ok()); }
            "--target-fps" => { i += 1; target_fps = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0); }
            s if sock_path.is_none() => sock_path = Some(s.to_string()),
            s => { eprintln!("viewer: unexpected argument {s}"); std::process::exit(2); }
        }
        i += 1;
    }
    let Some(sock_path) = sock_path else {
        eprintln!("usage: desklab-viewer SOCKET [--title NAME] [--window-title TEXT] [--app-id ID] [--qmp QMP.sock [--agent AGENT.sock]] [--log FILE.csv] [--fullscreen] [--target-fps N [--lead-us N]]");
        std::process::exit(2);
    };

    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let mut settings = desktop::Settings::watch(); // early: mostly there before the first frame
    let conn = Connection::connect_to_env().expect("viewer: no Wayland display");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("viewer: registry");
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
    let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).expect("xdg_wm_base");
    let dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 =
        globals.bind(&qh, 4..=5, ()).expect("zwp_linux_dmabuf_v1 v4+");
    let presentation: wp_presentation::WpPresentation = globals.bind(&qh, 1..=2, ()).expect("wp_presentation");
    let timing: Option<wp_commit_timing_manager_v1::WpCommitTimingManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let input = input::Input::new(qmp_path.as_deref(), agent);
    let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 5..=7, ()).ok();
    // Tests set DLP_NO_INHIBIT: the host's desktop asks the user before it allows an inhibitor.
    let inhibit_mgr = if input.enabled() && std::env::var_os("DLP_NO_INHIBIT").is_none() { globals.bind(&qh, 1..=1, ()).ok() } else { None };

    let mut st = State {
        running: true,
        configured: false,
        win: None,
        cursor: None,
        feedback: Feedback::default(),
        clock_id: u32::MAX,
        released: Vec::new(),
        frame_done: false,
        presented: Vec::new(),
        created: None,
        input,
        output_mhz: 0,
    };
    // The window is on no output before its first frame, so guess the fastest; the
    // presentation feedback corrects it.
    for g in globals.contents().clone_list().iter().filter(|g| g.interface == "wl_output") {
        globals.registry().bind::<wl_output::WlOutput, _, _>(g.name, g.version.min(2), &qh, ());
    }
    queue.roundtrip(&mut st).expect("viewer: roundtrip");

    let surface = compositor.create_surface(&qh, ());
    let _fb = dmabuf.get_surface_feedback(&surface, &qh, ());
    let timer = timing.as_ref().map(|m| m.get_timer(&surface, &qh, ()));
    let xs = wm.get_xdg_surface(&surface, &qh, ());
    let top = xs.get_toplevel(&qh, ());
    let title: String = title.unwrap_or_else(|| "Virtual machine".into());
    top.set_title(window_title.unwrap_or_else(|| title.clone()));
    top.set_app_id(app_id.unwrap_or_else(|| "desklab-viewer".into()));
    if fullscreen {
        top.set_fullscreen(None);
    }
    st.win = Some(window::Window::new(&globals, &qh, &compositor, &surface, xs, top,
                                      &title, seat.is_some()));
    // Tests set DLP_KEEP_AWAKE: when an idle desktop turns its screen off, the frames end.
    let _awake = std::env::var_os("DLP_KEEP_AWAKE").and_then(|_| {
        let m: zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
        Some(m.create_inhibitor(&surface, &qh, ()))
    });
    surface.commit();
    st.cursor = Some(cursor::Cursor::new(&globals, &qh, &compositor));
    st.input.setup(&surface, seat, inhibit_mgr);
    // Explicit sync with the host compositor unless DLP_NO_SYNCOBJ is set.
    let mut sync: Option<sync::Sync> = if std::env::var_os("DLP_NO_SYNCOBJ").is_some() { None } else {
        globals.bind(&qh, 1..=1, ()).ok().and_then(|m| {
            let node = std::env::var("DESKLAB_DRM").unwrap_or_else(|_| "/dev/dri/renderD128".into());
            sync::Sync::new(m, &surface, &qh, &node)
                .map_err(|e| eprintln!("viewer: explicit sync off ({node}: {e})")).ok()
        })
    };
    println!("viewer: explicit sync {}", if sync.is_some() { "on (wp_linux_drm_syncobj_v1)" } else { "off" });
    while !(st.configured && st.feedback.done) {
        queue.blocking_dispatch(&mut st).expect("viewer: dispatch");
    }
    if st.clock_id != libc::CLOCK_MONOTONIC as u32 {
        eprintln!("viewer: warning: presentation clock is {} not CLOCK_MONOTONIC; latencies are wrong", st.clock_id);
    }
    let xr = 0x3432_5258u32; // XR24
    let n_xr = st.feedback.formats.iter().filter(|f| f.0 == xr).count();
    println!("viewer: commit timing {}", if timing.is_some() { "available" } else { "missing" });
    println!("viewer: compositor offers {} format/modifier pairs ({n_xr} for XR24)", st.feedback.formats.len());

    let sock = connect(&sock_path).unwrap_or_else(|e| {
        eprintln!("viewer: connect {sock_path}: {e}");
        std::process::exit(1)
    });
    let sfd = sock.as_raw_fd();
    send(sfd, &proto::hello(&st.feedback.formats)).expect("send HELLO");
    // What the producer was told the output's refresh is, and how many frames in a row
    // have said otherwise (the window moved to another output, or its mode changed).
    let mut told_ns = if st.output_mhz > 0 { (1e12 / st.output_mhz as f64).round() as u32 } else { 0 };
    let mut differs = 0u32;
    if told_ns != 0 {
        println!("viewer: output refresh {:.3} Hz", 1e9 / told_ns as f64);
        send(sfd, &proto::output(told_ns)).expect("send OUTPUT");
    }

    let mut log = log_path.map(|p| {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&p).expect("viewer: create log"));
        writeln!(f, "seq,buffer,t_submit,t_ready,t_recv,t_commit,t_presented,refresh_ns,flags").unwrap();
        f
    });

    let mut bufs: HashMap<u32, Buf> = HashMap::new();
    let mut recs: HashMap<u64, Rec> = HashMap::new();
    let mut done: Vec<Rec> = Vec::new();
    let mut pending: Option<proto::Present> = None; // waiting for the frame callback
    let mut pending_since = 0u64; // when the first frame of this wait came
    // Test aid: behave as if the window were hidden.
    let no_callbacks = std::env::var_os("DLP_NO_CALLBACKS").is_some();
    // Test aid: a headless compositor's virtual monitor has a steady refresh but doesn't
    // call its frames vsynced; the guest follows the host's refresh only when they are.
    let assume_vsync = if std::env::var_os("DLP_ASSUME_VSYNC").is_some() { 1 } else { 0 };
    let mut cb_outstanding = false;
    let mut last_presented_seq = 0u64;
    let mut next_target = 0u64; // paced: presentation time for the next commit
    let mut frame_done_at: Option<u64> = None;
    let trace = std::env::var_os("DLP_TRACE").is_some();
    let mut requested = false; // a FRAME_DONE is out and no PRESENT has answered it
    let mut refresh_ns = 0u32;
    let mut eof = false;
    let mut pkt = vec![0u8; 128 * 1024]; // room for a pointer image
    let mut failed: std::collections::HashSet<u32> = std::collections::HashSet::new();

    // Commits one frame. Called when nothing is in flight or on the callback.
    // `target`: wanted presentation time (CLOCK_MONOTONIC ns), 0 for none; it
    // goes out through wp_commit_timer_v1 when the compositor has it.
    let commit = |p: &proto::Present, bufs: &HashMap<u32, Buf>, recs: &mut HashMap<u64, Rec>,
                  qh: &QueueHandle<State>, target: u64, sync: &mut Option<sync::Sync>,
                  win: &mut Option<window::Window>| -> bool {
        let Some(b) = bufs.get(&p.buffer_id) else {
            eprintln!("viewer: PRESENT of unknown buffer {}", p.buffer_id);
            return false;
        };
        if let Some(w) = win.as_mut() {
            w.layout(b.width, b.height);
        }
        surface.attach(Some(&b.wl), 0, 0);
        surface.damage_buffer(0, 0, b.width as i32, b.height as i32);
        surface.frame(qh, ());
        presentation.feedback(&surface, qh, p.seq);
        if let (Some(t), true) = (timer.as_ref(), target > 0) {
            let sec = target / 1_000_000_000;
            t.set_timestamp((sec >> 32) as u32, sec as u32, (target % 1_000_000_000) as u32);
        }
        if let Some(s) = sync.as_mut() {
            if let Err(e) = s.before_commit(p.buffer_id, qh) {
                eprintln!("viewer: explicit sync: {e}");
                std::process::exit(1);
            }
        }
        surface.commit();
        if let Some(w) = win.as_mut() {
            w.committed();
        }
        if let Some(r) = recs.get_mut(&p.seq) {
            r.t_commit = now_ns();
        }
        true
    };

    while st.running && !(eof && recs.is_empty()) && !STOP.load(std::sync::atomic::Ordering::Relaxed) {
        // 1. Wayland side: release, frame callback, presentation feedback.
        queue.dispatch_pending(&mut st).expect("viewer: dispatch");
        for id in st.released.drain(..) {
            // With explicit sync the release point, not wl_buffer.release, frees a buffer.
            if !eof && sync.is_none() {
                let _ = send(sfd, &proto::release(id));
            }
        }
        if std::mem::take(&mut st.frame_done) && !no_callbacks {
            cb_outstanding = false;
            if let Some(p) = pending.take() {
                cb_outstanding = commit(&p, &bufs, &mut recs, &qh, std::mem::take(&mut next_target), &mut sync, &mut st.win);
            }
            // Full rate: every frame callback asks for a frame. Paced rates
            // are driven by presentation feedback below instead, because
            // Mutter sends frame callbacks when it starts compositing, which
            // is not locked to vblank.
            if !eof && !requested && pace_k(target_fps, refresh_ns) == 1 {
                if trace { eprintln!("{} cb -> FRAME_DONE (refresh {refresh_ns})", now_ns() / 1000); }
                requested = true;
                let _ = send(sfd, &proto::frame_done(now_ns()));
            }
        }
        if pending.is_some() && now_ns() >= pending_since + HIDDEN_NS {
            let p = pending.take().unwrap();
            next_target = 0;
            cb_outstanding |= commit(&p, &bufs, &mut recs, &qh, 0, &mut sync, &mut st.win);
            if !eof && !requested {
                requested = true;
                let _ = send(sfd, &proto::frame_done(now_ns()));
            }
        }
        if let Some(at) = frame_done_at {
            if now_ns() >= at {
                frame_done_at = None;
                if trace { eprintln!("{} timer({}) -> FRAME_DONE", now_ns() / 1000, at / 1000); }
                if !eof && !requested {
                    requested = true;
                    let _ = send(sfd, &proto::frame_done(now_ns()));
                }
            }
        }
        for (seq, t, refresh, flags) in st.presented.drain(..) {
            if let Some(mut r) = recs.remove(&seq) {
                r.t_presented = t;
                r.refresh_ns = refresh;
                if refresh > 0 {
                    refresh_ns = refresh;
                    // Over 0.5 % off, for 10 frames running.
                    differs = if refresh.abs_diff(told_ns) > told_ns / 200 { differs + 1 } else { 0 };
                    if differs >= 10 && !eof {
                        (told_ns, differs) = (refresh, 0);
                        println!("viewer: output refresh now {:.3} Hz", 1e9 / refresh as f64);
                        let _ = send(sfd, &proto::output(refresh));
                    }
                }
                // Paced: the next frame should land k vblanks after this one,
                // so ask for it just after the vblank in between.
                let k = pace_k(target_fps, refresh_ns);
                if trace { eprintln!("{} presented seq {seq} t {} k {k}", now_ns() / 1000, t / 1000); }
                // Only when this was the newest frame: a request is one token,
                // and a second one in circulation doubles the frame rate.
                if k > 1 && t == 0 && !requested && recs.is_empty() && pending.is_none() {
                    // Discarded and nothing newer in flight: without a timestamp
                    // there is nothing to pace from, so ask at once.
                    frame_done_at = Some(now_ns());
                } else if k > 1 && seq >= last_presented_seq && !requested && recs.is_empty() && pending.is_none() {
                    last_presented_seq = seq;
                    if timer.is_some() {
                        // Ask now, and have the compositor hold the commit
                        // until the vblank k refreshes after this one. Mutter
                        // presents at the first vblank after the target, so aim
                        // half a refresh before the one we want.
                        next_target = t + k * refresh_ns as u64 - refresh_ns as u64 / 2;
                        frame_done_at = Some(now_ns());
                    } else {
                        // No commit timing: guess. Mutter latches a commit for
                        // the vblank after next unless it lands well before
                        // its dispatch, so ask `lead` early.
                        let lead = lead_us.map(|u| u * 1000).unwrap_or(refresh_ns as u64 / 2);
                        frame_done_at = Some((t + (k - 1) * refresh_ns as u64).saturating_sub(lead));
                    }
                }
                r.flags |= flags | if t > 0 { assume_vsync } else { 0 };
                if !eof {
                    let _ = send(sfd, &proto::presented(seq, t, refresh, r.flags));
                }
                done.push(r);
            }
        }
        if eof && pending.is_some() {
            let p = pending.take().unwrap();
            if let Some(mut r) = recs.remove(&p.seq) {
                r.flags |= proto::REPLACED;
                done.push(r);
            }
        }
        if let Some(w) = st.win.as_mut() {
            w.relayout();
            w.refresh(st.input.want_inhibit, st.input.enabled());
            st.input.size = w.size;
            if let Some(c) = st.cursor.as_mut() {
                c.window(w.size);
                c.settle();
            }
        }
        st.input.set_inhibit(&qh);
        st.input.flush();
        queue.flush().expect("viewer: flush");

        // 2. Wait for either side.
        let Some(guard) = queue.prepare_read() else { continue };
        let mut pfd = vec![
            libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: if eof { -1 } else { sfd }, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: st.input.fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: settings.fd(), events: libc::POLLIN, revents: 0 },
        ];
        let watched = sync.as_ref().map(|s| s.watch()).unwrap_or_default();
        pfd.extend(watched.iter().map(|&(fd, _)| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        let wake = [frame_done_at, pending.as_ref().map(|_| pending_since + HIDDEN_NS),
                    st.cursor.as_ref().and_then(|c| c.wake()), st.win.as_ref().and_then(|w| w.wake())].into_iter().flatten().min();
        let timeout = match (eof, wake) {
            (true, _) => 1000,
            (false, Some(at)) => ((at.saturating_sub(now_ns()) + 999_999) / 1_000_000) as i32,
            (false, None) => -1,
        };
        let r = unsafe { libc::poll(pfd.as_mut_ptr(), pfd.len() as _, timeout) };
        if pfd[2].revents != 0 {
            st.input.drain_replies();
        }
        if pfd[3].revents != 0 {
            for s in settings.news() {
                if let Some(w) = st.win.as_mut() {
                    w.follow(s);
                }
            }
        }
        if let Some(s) = sync.as_mut() {
            for (i, &(_, id)) in watched.iter().enumerate() {
                if pfd[4 + i].revents != 0 && s.released(id) && !eof {
                    let _ = send(sfd, &proto::release(id));
                }
            }
        }
        if r == 0 && eof {
            // Feedback for the last frames never came; stop waiting.
            for (_, mut rec) in recs.drain() {
                rec.flags |= proto::DISCARDED;
                done.push(rec);
            }
            break;
        }
        if pfd[0].revents & libc::POLLIN != 0 {
            // WouldBlock is normal: the socket woke us but held no complete
            // message for this queue yet (seen while the window is resized).
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("viewer: read: {e:?}"),
            }
        } else {
            drop(guard);
        }

        // 3. Producer side.
        if pfd[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
            loop {
                match recv(sfd, &mut pkt) {
                    Ok(None) => break,
                    Ok(Some((0, _))) => { eof = true; break; }
                    Ok(Some((n, mut fds))) => match proto::parse(&pkt[..n]) {
                        Ok(proto::Msg::Import(im)) => {
                            if fds.len() != im.n_planes as usize {
                                eprintln!("viewer: IMPORT {} carried {} fds for {} planes", im.buffer_id,
                                          fds.len(), im.n_planes);
                                std::process::exit(1);
                            }
                            println!("viewer: import buffer {} {}x{} {} modifier {:#018x} offset {} stride {}",
                                     im.buffer_id, im.width, im.height, fourcc_str(im.fourcc), im.modifier,
                                     im.planes[0].offset, im.planes[0].stride);
                            let params = dmabuf.create_params(&qh, ());
                            for (pi, fd) in fds.drain(..).enumerate() {
                                let pl = im.planes[pi];
                                params.add(fd.as_fd(), pi as u32, pl.offset, pl.stride,
                                           (im.modifier >> 32) as u32, im.modifier as u32);
                            }
                            // `create`, not `create_immed`: a buffer the compositor refuses
                            // is then an event, not a fatal protocol error. Imports are
                            // rare (a few per run), so waiting for the answer is cheap.
                            params.create(im.width as i32, im.height as i32, im.fourcc,
                                          zwp_linux_buffer_params_v1::Flags::empty());
                            st.created = None;
                            while st.created.is_none() {
                                queue.blocking_dispatch(&mut st).expect("viewer: dispatch");
                            }
                            params.destroy();
                            if let Some(old) = bufs.remove(&im.buffer_id) {
                                old.wl.destroy();
                            }
                            match st.created.take().unwrap() {
                                Some(wl) => {
                                    wl.data::<BufId>().unwrap().store(im.buffer_id, Ordering::Relaxed);
                                    failed.remove(&im.buffer_id);
                                    bufs.insert(im.buffer_id, Buf { wl, width: im.width, height: im.height });
                                }
                                None => {
                                    eprintln!("viewer: compositor refused buffer {} ({} modifier {:#018x}); its frames are dropped",
                                              im.buffer_id, fourcc_str(im.fourcc), im.modifier);
                                    failed.insert(im.buffer_id);
                                }
                            }
                        }
                        Ok(proto::Msg::Present(p)) if failed.contains(&p.buffer_id) => {
                            // Not displayable: hand it straight back so the guest
                            // keeps going (its flip completes on RELEASE + FRAME_DONE).
                            let _ = send(sfd, &proto::presented(p.seq, 0, 0, proto::DISCARDED));
                            let _ = send(sfd, &proto::release(p.buffer_id));
                            requested = true;
                            let _ = send(sfd, &proto::frame_done(now_ns()));
                        }
                        Ok(proto::Msg::Present(p)) => {
                            let t = now_ns();
                            requested = false;
                            recs.insert(p.seq, Rec { seq: p.seq, buffer: p.buffer_id, t_submit: p.t_submit_ns,
                                                     t_ready: p.t_ready_ns, t_recv: t, ..Default::default() });
                            if cb_outstanding {
                                // Mailbox: a newer frame replaces one still waiting.
                                if pending.is_none() {
                                    pending_since = t;
                                }
                                if let Some(old) = pending.replace(p) {
                                    if let Some(mut r) = recs.remove(&old.seq) {
                                        r.flags |= proto::REPLACED;
                                        let _ = send(sfd, &proto::presented(old.seq, 0, 0, r.flags));
                                        done.push(r);
                                    }
                                    let _ = send(sfd, &proto::release(old.buffer_id));
                                }
                            } else {
                                cb_outstanding = commit(&p, &bufs, &mut recs, &qh, std::mem::take(&mut next_target), &mut sync, &mut st.win);
                            }
                        }
                        Ok(proto::Msg::Cursor(c)) => {
                            if let Some(cur) = st.cursor.as_mut() {
                                cur.update(&c, &qh);
                            }
                        }
                        Ok(proto::Msg::Destroy(id)) => {
                            failed.remove(&id);
                            if let Some(s) = sync.as_mut() {
                                s.forget(id);
                            }
                            if let Some(b) = bufs.remove(&id) {
                                b.wl.destroy();
                            }
                        }
                        Ok(proto::Msg::Unknown) => {}
                        Err(e) => { eprintln!("viewer: bad message: {e}"); std::process::exit(1); }
                    },
                    // The producer closing with our feedback still unread is a reset, not an error.
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => { eof = true; break; }
                    Err(e) => { eprintln!("viewer: socket: {e}"); eof = true; break; }
                }
            }
        }
    }

    done.sort_by_key(|r| r.seq);
    if let Some(f) = log.as_mut() {
        for r in &done {
            writeln!(f, "{},{},{},{},{},{},{},{},{:#x}", r.seq, r.buffer, r.t_submit, r.t_ready, r.t_recv,
                     r.t_commit, r.t_presented, r.refresh_ns, r.flags).unwrap();
        }
        f.flush().unwrap();
    }
    summary(&done, target_fps);
    if st.input.enabled() {
        println!("viewer: {} input commands sent", st.input.sent);
    }
}
