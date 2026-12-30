//! What the desktop prefers: light or dark, and which window buttons go where. The manager
//! (GPUI) reads the same two settings from the same place, the desktop portal on the session
//! bus, and both programs follow changes at once.
//!
//! A thread asks and then listens, so that the window never waits: asking can start the
//! portal, which takes seconds on some desktops. Without a bus or a portal the bar stays as it
//! is by default. It speaks the few words of D-Bus that this takes; a library for it would be
//! more code than the rest of the viewer.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::sync::mpsc::{channel, Receiver};

use crate::bar::Buttons;

const BUS: &str = "org.freedesktop.DBus";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const SCHEME: [&str; 2] = ["org.freedesktop.appearance", "color-scheme"];
const LAYOUT: [&str; 2] = ["org.gnome.desktop.wm.preferences", "button-layout"];
/// Far more than any setting takes.
const MAX: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub enum Setting {
    Light(bool),
    Buttons(Buttons),
}

pub struct Settings {
    news: Receiver<Setting>,
    /// Can be read when there is news; None once the thread has ended.
    bell: Option<UnixStream>,
}

impl Settings {
    pub fn watch() -> Settings {
        let (tell, news) = channel();
        let bell = UnixStream::pair().and_then(|(ours, mut theirs)| {
            ours.set_nonblocking(true)?;
            std::thread::Builder::new().name("settings".into()).spawn(move || {
                let Some(bus) = connect() else { return };
                // Its end, for whatever reason, only means that nothing changes any more.
                let _ = listen(bus, |s| tell.send(s).is_ok() && theirs.write_all(&[0]).is_ok());
            })?;
            Ok(ours)
        });
        Settings { news, bell: bell.ok() }
    }

    /// For the poll set.
    pub fn fd(&self) -> i32 {
        self.bell.as_ref().map_or(-1, |b| b.as_raw_fd())
    }

    pub fn news(&mut self) -> Vec<Setting> {
        let mut buf = [0u8; 64];
        // The bell first: what comes after that rings again.
        while let Some(b) = self.bell.as_mut() {
            match b.read(&mut buf) {
                Ok(n) if n > 0 => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                _ => self.bell = None,
            }
        }
        self.news.try_iter().collect()
    }
}

// --- the bus

fn connect() -> Option<UnixStream> {
    let list = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .or_else(|_| std::env::var("XDG_RUNTIME_DIR").map(|d| format!("unix:path={d}/bus"))).ok()?;
    list.split(';').filter_map(address).find_map(|a| UnixStream::connect_addr(&a).ok())
}

/// One address of the bus, if it is a socket on this computer.
fn address(a: &str) -> Option<SocketAddr> {
    a.strip_prefix("unix:")?.split(',').filter_map(|kv| kv.split_once('=')).find_map(|kv| match kv {
        ("path", v) => SocketAddr::from_pathname(OsStr::from_bytes(&unescape(v)?)).ok(),
        ("abstract", v) => SocketAddr::from_abstract_name(unescape(v)?).ok(),
        _ => None,
    })
}

/// %20 and the like.
fn unescape(s: &str) -> Option<Vec<u8>> {
    let mut parts = s.split('%');
    let mut out = parts.next()?.as_bytes().to_vec();
    for p in parts {
        out.push(u8::from_str_radix(p.get(..2)?, 16).ok()?);
        out.extend(&p.as_bytes()[2..]);
    }
    Some(out)
}

/// Asks for both settings and then tells every change, until the bus goes away or `tell`
/// says that nobody listens.
fn listen(mut bus: UnixStream, mut tell: impl FnMut(Setting) -> bool) -> io::Result<()> {
    let uid: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
    bus.write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes())?;
    let (mut line, mut c) = (Vec::new(), [0u8]);
    while c[0] != b'\n' && line.len() < 512 {
        bus.read_exact(&mut c)?;
        line.push(c[0]);
    }
    if !line.starts_with(b"OK ") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Listening comes before asking, so that no change is missed in between.
    let rule = format!("type='signal',sender='{PORTAL}',interface='{SETTINGS}',member='SettingChanged'");
    let mut out = b"BEGIN\r\n".to_vec();
    out.extend(call(1, [BUS, "/org/freedesktop/DBus", BUS, "Hello"], &[]));
    out.extend(call(2, [BUS, "/org/freedesktop/DBus", BUS, "AddMatch"], &[&rule]));
    for (serial, key) in [(3, SCHEME), (4, LAYOUT)] {
        // `Read`, not the newer `ReadOne`: every version of the portal has it.
        out.extend(call(serial, [PORTAL, "/org/freedesktop/portal/desktop", SETTINGS, "Read"], &key));
    }
    bus.write_all(&out)?;
    loop {
        let mut head = [0u8; 16];
        bus.read_exact(&mut head)?;
        let n = rest(&head).ok_or(io::ErrorKind::InvalidData)?;
        let mut msg = head.to_vec();
        msg.resize(16 + n, 0);
        bus.read_exact(&mut msg[16..])?;
        if let Some(s) = setting(&msg) {
            if !tell(s) {
                return Ok(());
            }
        }
    }
}

// --- its messages

fn pad(m: &mut Vec<u8>, to: usize) {
    m.resize(m.len().next_multiple_of(to), 0);
}

fn put(m: &mut Vec<u8>, s: &str) {
    pad(m, 4);
    m.extend((s.len() as u32).to_le_bytes());
    m.extend(s.as_bytes());
    m.push(0);
}

/// A method call; its arguments are strings.
fn call(serial: u32, [to, path, interface, member]: [&str; 4], args: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    args.iter().for_each(|a| put(&mut body, a));
    let mut m = vec![b'l', 1, 0, 1];
    for n in [body.len() as u32, serial, 0] {
        m.extend(n.to_le_bytes());
    }
    for (code, kind, s) in [(1, b'o', path), (2, b's', interface), (3, b's', member), (6, b's', to)] {
        pad(&mut m, 8);
        m.extend([code, 1, kind, 0]);
        put(&mut m, s);
    }
    if !args.is_empty() {
        pad(&mut m, 8);
        m.extend([8, 1, b'g', 0, args.len() as u8]);
        m.extend(vec![b's'; args.len()]);
        m.push(0);
    }
    let fields = m.len() as u32 - 16;
    m[12..16].copy_from_slice(&fields.to_le_bytes());
    pad(&mut m, 8);
    m.extend(body);
    m
}

/// How much of a message follows its first 16 bytes. None: not one that we understand.
fn rest(head: &[u8; 16]) -> Option<usize> {
    let mut r = Reader { b: head, at: 4 };
    let (body, _, fields) = (r.number()? as usize, r.number()?, r.number()? as usize);
    (head[0] == b'l' && body <= MAX && fields <= MAX).then(|| fields.next_multiple_of(8) + body)
}

/// The setting that a message tells: the answer to one of our questions, or a change.
fn setting(msg: &[u8]) -> Option<Setting> {
    let mut r = Reader { b: msg, at: 12 };
    let end = 16 + r.number()? as usize;
    let (mut member, mut answers) = (None, None);
    while r.at < end {
        r.align(8);
        let code = r.byte()?;
        match (code, r.value("v")?) {
            (3, Value::Text(s)) => member = Some(s),
            (5, Value::Number(n)) => answers = Some(n),
            _ => {}
        }
    }
    r.align(8);
    let mut r = Reader { b: msg.get(r.at..)?, at: 0 };
    match (*msg.get(1)?, answers, member) {
        (2, Some(3), _) => meaning(SCHEME, r.value("v")?),
        (2, Some(4), _) => meaning(LAYOUT, r.value("v")?),
        (4, _, Some("SettingChanged")) => meaning([r.text()?, r.text()?], r.value("v")?),
        _ => None,
    }
}

fn meaning(key: [&str; 2], v: Value) -> Option<Setting> {
    match v {
        // 1 is dark, 2 is light; no preference is light too, as in the manager.
        Value::Number(n) if key == SCHEME => Some(Setting::Light(n != 1)),
        Value::Text(s) if key == LAYOUT => Some(Setting::Buttons(Buttons::parse(s))),
        _ => None,
    }
}

enum Value<'a> {
    Number(u32),
    Text(&'a str),
    /// Of a type that none of our settings has; the reader isn't past it.
    Other,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn number(&mut self) -> Option<u32> {
        self.align(4);
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    /// `n` bytes and the zero after them.
    fn chars(&mut self, n: usize) -> Option<&'a str> {
        let s = std::str::from_utf8(self.take(n)?).ok()?;
        self.byte()?;
        Some(s)
    }

    fn text(&mut self) -> Option<&'a str> {
        let n = self.number()? as usize;
        self.chars(n)
    }

    fn signature(&mut self) -> Option<&'a str> {
        let n = self.byte()? as usize;
        self.chars(n)
    }

    fn value(&mut self, mut kind: &'a str) -> Option<Value<'a>> {
        // `Read` wraps the value twice.
        while kind == "v" {
            kind = self.signature()?;
        }
        Some(match kind {
            "u" => Value::Number(self.number()?),
            "s" | "o" => Value::Text(self.text()?),
            "g" => Value::Text(self.signature()?),
            _ => Value::Other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message from the portal: `body` is what follows the header.
    fn message(kind: u8, fields: &[u8], body: &[u8]) -> Vec<u8> {
        let mut m = vec![b'l', kind, 1, 1];
        for n in [body.len() as u32, 9, fields.len() as u32] {
            m.extend(n.to_le_bytes());
        }
        m.extend(fields);
        pad(&mut m, 8);
        m.extend(body);
        m
    }

    fn answer(to: u8, body: &[u8]) -> Vec<u8> {
        message(2, &[5, 1, b'u', 0, to, 0, 0, 0, 8, 1, b'g', 0, 1, b'v', 0], body)
    }

    fn changed(key: [&str; 2], value: &[u8]) -> Vec<u8> {
        let (mut fields, mut body) = (vec![3, 1, b's', 0], Vec::new());
        put(&mut fields, "SettingChanged");
        key.iter().for_each(|k| put(&mut body, k));
        body.extend(value);
        message(4, &fields, &body)
    }

    /// A string in a variant that starts at `at`.
    fn text(at: usize, s: &str) -> Vec<u8> {
        let mut v = vec![0; at];
        v.extend([1, b's', 0]);
        put(&mut v, s);
        v.split_off(at)
    }

    #[test]
    fn answers_and_changes_are_understood() {
        let dark = answer(3, &[1, b'v', 0, 1, b'u', 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(setting(&dark), Some(Setting::Light(false)), "wrapped twice, by Read");
        assert_eq!(setting(&answer(3, &[1, b'u', 0, 0, 0, 0, 0, 0])), Some(Setting::Light(true)), "no preference");
        let left = Some(Setting::Buttons(Buttons::parse("close:")));
        assert_eq!(setting(&answer(4, &text(0, "close:"))), left);
        let body: usize = LAYOUT.iter().fold(0, |n, k| usize::next_multiple_of(n, 4) + 4 + k.len() + 1);
        assert_eq!(setting(&changed(LAYOUT, &text(body, "close:"))), left);
        assert_eq!(setting(&changed(["org.gnome.desktop.interface", "font-name"], &text(0, "x"))), None);
        assert_eq!(setting(&answer(2, &[])), None, "AddMatch's");
        assert_eq!(setting(&answer(3, &text(0, "dark"))), None, "of another type");
        for n in 0..dark.len() {
            assert_eq!(setting(&dark[..n]), None, "cut after {n} bytes");
        }
    }

    #[test]
    fn a_change_arrives_until_the_bus_goes_away() {
        let (ours, mut bus) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let n = bus.read(&mut buf).unwrap();
            assert!(buf[..n].starts_with(b"\0AUTH EXTERNAL ") && buf[..n].ends_with(b"\r\n"));
            bus.write_all(b"OK 0123\r\n").unwrap();
            let n = bus.read(&mut buf).unwrap();
            // Each call is as long as it says.
            let mut calls = buf[..n].strip_prefix(b"BEGIN\r\n").unwrap();
            for _ in 0..4 {
                calls = &calls[16 + rest(calls[..16].try_into().unwrap()).unwrap()..];
            }
            assert!(calls.is_empty());
            bus.write_all(&answer(3, &[1, b'u', 0, 0, 1, 0, 0, 0])).unwrap();
            bus.write_all(&changed(SCHEME, &[1, b'u', 0, 2, 0, 0, 0])).unwrap();
        });
        let mut got = Vec::new();
        assert!(listen(ours, |s| { got.push(s); true }).is_err());
        server.join().unwrap();
        assert_eq!(got, [Setting::Light(false), Setting::Light(true)]);
    }

    #[test]
    fn addresses_of_the_bus() {
        let path = |a: &str| address(a).and_then(|a| a.as_pathname().map(|p| p.to_owned()));
        assert_eq!(path("unix:path=/run/user/1000/bus,guid=12"), Some("/run/user/1000/bus".into()));
        assert_eq!(path("unix:guid=12,path=/a%20b"), Some("/a b".into()));
        assert_eq!(address("unix:abstract=/tmp/x").unwrap().as_abstract_name(), Some(&b"/tmp/x"[..]));
        assert!(address("tcp:host=localhost").is_none() && address("unix:path=/a%2").is_none() && address("").is_none());
    }
}
