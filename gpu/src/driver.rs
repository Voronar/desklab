//! Which NVIDIA drivers a guest can use. The same rules as cli/driver.py, and the same list.
use crate::files::Files;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub version: Option<String>,
    pub level: Level,
    /// For people.
    pub message: String,
    /// Why it can't work, when the level is `Stop`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    /// Untested; it may work.
    Note,
    /// Guests can't use this GPU.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Missing,
    Unsupported,
    ClosedModules,
    /// Newer than this program.
    #[serde(other)]
    Unknown,
}

/// Releases with tables of their own, and whether they are tested, oldest first.
fn known() -> impl DoubleEndedIterator<Item = (&'static str, bool)> {
    include_str!("../drivers.txt").lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| l.split_once(' ').map_or((l, false), |(v, word)| (v, word == "tested")))
}

/// As the backend does: three numbers, or it refuses to start.
fn parse(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The release of the driver that runs now.
pub fn version(files: &Files) -> Option<String> {
    std::fs::read_to_string(&files.driver_version).ok().map(|v| v.trim().to_owned())
}

/// This computer's.
pub fn host(files: &Files) -> Driver {
    let open = std::fs::read_to_string(&files.driver_info).is_ok_and(|t| t.contains("Open Kernel Module"));
    judge(version(files).as_deref(), open)
}

pub fn judge(version: Option<&str>, open_modules: bool) -> Driver {
    let driver = |level, message: String| Driver { version: version.map(str::to_owned), level, message, reason: None };
    let stop = |reason, message: String| Driver { reason: Some(reason), ..driver(Level::Stop, message) };
    let Some(version) = version else {
        return stop(Reason::Missing, "the NVIDIA driver is not loaded".into());
    };
    let Some(v) = parse(version) else {
        return stop(Reason::Unsupported,
                    format!("NVIDIA driver {version} is not supported (its version isn't three numbers)"));
    };
    let oldest = known().next().unwrap().0;
    if Some(v) < parse(oldest) {
        return stop(Reason::Unsupported,
                    format!("NVIDIA driver {version} is too old; the oldest that can work is {oldest}"));
    }
    if !open_modules {
        return stop(Reason::ClosedModules,
                    format!("NVIDIA driver {version} runs with the closed kernel modules; the open ones are needed"));
    }
    let tested = known().filter(|k| k.1).map(|k| k.0).collect::<Vec<_>>().join(", ");
    let (level, message) = if known().any(|k| k == (version, true)) {
        (Level::Ok, format!("NVIDIA driver {version}, open kernel modules"))
    } else if known().any(|k| k.0 == version) {
        (Level::Note, format!("NVIDIA driver {version} is known but not tested (tested: {tested})"))
    } else {
        let near = known().rev().map(|k| k.0).find(|t| parse(t) < Some(v)).unwrap_or(oldest);
        (Level::Note, format!("NVIDIA driver {version} is not known; it is treated like {near}, and some programs \
                               in the guest may fail (tested: {tested})"))
    };
    driver(level, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges() {
        let reason = |v, open| judge(v, open).reason;
        assert_eq!(reason(None, true), Some(Reason::Missing));
        assert_eq!(reason(Some("470.256.02"), true), Some(Reason::Unsupported));
        assert_eq!(reason(Some("595.112"), true), Some(Reason::Unsupported));
        assert_eq!(reason(Some("595.112.07"), false), Some(Reason::ClosedModules));
        assert_eq!(judge(Some("595.112.07"), true).level, Level::Ok);
        assert_eq!(judge(Some("620.73.04"), true).level, Level::Note);
        assert!(judge(Some("600.10.01"), true).message.contains("like 595.112.13"));
    }

    #[test]
    fn the_list_is_in_order() {
        let v: Vec<_> = known().map(|k| parse(k.0).expect(k.0)).collect();
        assert!(v.is_sorted() && known().any(|k| k.1));
    }
}
