//! How the guest is doing, from what the backend reports (device/src/status.rs there).
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::time::{Duration, Instant};

/// Since the VM was started; a restart inside the guest doesn't clear it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    /// The guest tools' kernel module has connected.
    #[serde(default)]
    pub module: bool,
    /// The version of the messages between that module and the backend.
    #[serde(default)]
    pub protocol: Option<u32>,
    /// The release of NVIDIA's libraries that programs there use: the host's as soon as one does.
    pub libraries: Option<String>,
    pub first_frame: Option<bool>,
}

/// What keeps the guest from using the GPU.
#[derive(Clone, Debug, PartialEq)]
pub enum Mismatch {
    /// Its module and the backend don't speak the same version.
    Protocol { guest: u32, host: u32 },
    /// Its programs use NVIDIA's libraries of another release than the host's driver.
    Libraries { guest: String, host: String },
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event {
    Module { protocol: u32, ours: u32 },
    Libraries { version: String },
    FirstFrame,
    #[serde(other)]
    Unknown,
}

/// The backend's lines, as they come.
#[derive(Debug)]
pub struct Lines { from: File, text: Vec<u8> }

impl Lines {
    /// `from` doesn't block.
    pub fn new(from: File) -> Lines { Lines { from, text: vec![] } }

    /// The whole lines that are there now.
    fn read(&mut self) -> String {
        let _ = self.from.read_to_end(&mut self.text); // what came before "nothing yet" is kept
        let end = self.text.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        String::from_utf8_lossy(&self.text.drain(..end).collect::<Vec<_>>()).into_owned()
    }
}

/// Follows one guest.
#[derive(Debug)]
pub struct Watch {
    lines: Lines,
    pub guest: Guest,
    /// The host's driver.
    host: Option<String>,
    /// Since when programs there use only libraries of another release.
    wrong: Option<Instant>,
    protocol: Option<(u32, u32)>,
}

/// NVIDIA's libraries have this long to show up after a wrong release did.
pub const PATIENCE: Duration = Duration::from_secs(20);

impl Watch {
    pub fn new(lines: Lines, host: Option<String>) -> Watch {
        Watch { lines, guest: Guest { first_frame: Some(false), ..Default::default() }, host, wrong: None, protocol: None }
    }

    /// Whether there is news.
    pub fn read(&mut self) -> bool {
        let before = self.guest.clone();
        for line in self.lines.read().lines() {
            if let Ok(e) = serde_json::from_str(line) { self.event(e); }
        }
        self.guest != before
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Module { protocol, ours } => {
                (self.guest.module, self.guest.protocol) = (true, Some(protocol));
                self.protocol = Some((protocol, ours));
            }
            Event::Libraries { version } => {
                // One program may bring its own, as in a container. What counts is whether the
                // host's release is there at all.
                if self.host.as_ref() == Some(&version) {
                    self.wrong = None;
                } else if self.guest.libraries.is_some() && self.guest.libraries == self.host {
                    return;
                } else {
                    self.wrong.get_or_insert_with(Instant::now);
                }
                self.guest.libraries = Some(version);
            }
            Event::FirstFrame => self.guest.first_frame = Some(true),
            Event::Unknown => {}
        }
    }

    /// Said once each.
    pub fn mismatch(&mut self, patience: Duration) -> Option<Mismatch> {
        if let Some((guest, host)) = self.protocol.take().filter(|(guest, host)| guest != host) {
            return Some(Mismatch::Protocol { guest, host });
        }
        if self.wrong.is_some_and(|t| t.elapsed() > patience) {
            self.wrong = None;
            let text = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".into());
            return Some(Mismatch::Libraries { guest: text(&self.guest.libraries), host: text(&self.host) });
        }
        None
    }
}
