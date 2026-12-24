//! A small blocking client: one connection per call, and one that stays open for events.
use crate::{Code, ErrorBody, Event, Problem};
use serde::{de::DeserializeOwned, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Client {
    pub socket: PathBuf,
    /// Started when nothing answers.
    pub service: Option<PathBuf>,
}

fn unreachable(e: impl std::fmt::Display) -> Problem {
    Problem::new(Code::Internal, format!("the desklab service does not answer: {e}"))
}

impl Client {
    /// DESKLAB_SOCKET and DESKLAB_SERVICE, or those of the repository this program was built in.
    pub fn from_env() -> Result<Client, Problem> {
        let var = |n| std::env::var_os(n).map(PathBuf::from);
        let exe = std::env::current_exe().map_err(unreachable)?;
        let root = var("DESKLAB_ROOT")
            .or_else(|| exe.ancestors().find(|p| p.join("guests").is_dir() && p.join("cli").is_dir()).map(Into::into));
        let or = |v: Option<PathBuf>, rel: &str| v.or_else(|| Some(root.as_ref()?.join(rel)));
        Ok(Client {
            socket: or(var("DESKLAB_SOCKET"), "build/run/api.sock").ok_or_else(|| unreachable("set DESKLAB_SOCKET"))?,
            service: or(var("DESKLAB_SERVICE"), "build/target-service/release/desklab-service"),
        })
    }

    fn connect(&self) -> Result<UnixStream, Problem> {
        let first = match UnixStream::connect(&self.socket) {
            Ok(s) => return Ok(s),
            Err(e) => e,
        };
        let Some(program) = self.service.as_ref().filter(|p| p.exists()) else { return Err(unreachable(first)) };
        let mut cmd = Command::new(program);
        // It outlives us. Two started at once are no harm: the second one ends.
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0);
        let mut child = cmd.spawn().map_err(unreachable)?;
        std::thread::spawn(move || child.wait());
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(s) = UnixStream::connect(&self.socket) { return Ok(s); }
        }
        Err(unreachable(first))
    }

    /// Sends a request; returns the status and the rest of the connection, which is the body.
    /// HTTP 1.0, so that the body comes as it is and ends with the connection.
    fn send(&self, method: &str, path: &str, body: &[u8], patience: Duration) -> Result<(u16, BufReader<UnixStream>), Problem> {
        let mut s = self.connect()?;
        s.set_read_timeout(Some(patience)).map_err(unreachable)?;
        let head = format!("{method} /v1/{path} HTTP/1.0\r\nContent-Length: {}\r\n\r\n", body.len());
        s.write_all(&[head.as_bytes(), body].concat()).map_err(unreachable)?;
        let mut r = BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).map_err(unreachable)?;
        let status = line.split(' ').nth(1).and_then(|x| x.parse().ok()).ok_or_else(|| unreachable("not HTTP"))?;
        while line != "\r\n" {
            line.clear();
            if r.read_line(&mut line).map_err(unreachable)? == 0 { return Err(unreachable("it hung up")); }
        }
        Ok((status, r))
    }

    fn call<T: DeserializeOwned>(&self, method: &str, path: &str, body: &[u8]) -> Result<T, Problem> {
        let (status, mut r) = self.send(method, path, body, Duration::from_secs(30))?;
        let mut text = vec![];
        r.read_to_end(&mut text).map_err(unreachable)?;
        if status >= 400 {
            return Err(serde_json::from_slice::<ErrorBody>(&text).map_err(unreachable)?.error);
        }
        serde_json::from_slice(&text).map_err(unreachable)
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Problem> { self.call("GET", path, b"") }

    pub fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T, Problem> {
        self.call("POST", path, &serde_json::to_vec(body).map_err(unreachable)?)
    }

    pub fn patch<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T, Problem> {
        self.call("PATCH", path, &serde_json::to_vec(body).map_err(unreachable)?)
    }

    pub fn delete(&self, path: &str) -> Result<(), Problem> {
        self.call::<serde_json::Value>("DELETE", path, b"").map(|_| ())
    }

    /// Hands over each event until `each` returns false or the connection ends, which is an error.
    pub fn events(&self, mut each: impl FnMut(Event) -> bool) -> Result<(), Problem> {
        // The service says something at least every 15 s.
        let (status, r) = self.send("GET", "events", b"", Duration::from_secs(40))?;
        if status != 200 { return Err(unreachable(format!("status {status}"))); }
        let mut name = String::new();
        for line in r.lines() {
            let line = line.map_err(unreachable)?;
            if let Some(n) = line.strip_prefix("event: ") {
                name = n.into();
            } else if let Some(d) = line.strip_prefix("data: ") {
                let data: serde_json::Value = serde_json::from_str(d).map_err(unreachable)?;
                // One that this client doesn't know is none of its business.
                let Ok(e) = serde_json::from_value(serde_json::json!({"event": name, "data": data})) else { continue };
                if !each(e) { return Ok(()); }
            }
        }
        Err(unreachable("it ended"))
    }
}
