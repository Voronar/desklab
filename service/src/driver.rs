//! Which NVIDIA drivers a guest can use. The same rules as cli/driver.py, and the same list.
use desklab_api::{Action, Code, Driver, Level, Problem};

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

pub fn judge(version: Option<&str>, open_modules: bool) -> (Driver, Option<Problem>) {
    let driver = |level, message: String| Driver { version: version.map(str::to_owned), level, message };
    let stop = |code, message: String| {
        (driver(Level::Stop, message.clone()), Some(Problem::new(code, message).offer(&[Action::StartSafe])))
    };
    let Some(version) = version else {
        return stop(Code::DriverMissing, "the NVIDIA driver is not loaded".into());
    };
    let Some(v) = parse(version) else {
        return stop(Code::DriverUnsupported,
                    format!("NVIDIA driver {version} is not supported (its version isn't three numbers)"));
    };
    let oldest = known().next().unwrap().0;
    if Some(v) < parse(oldest) {
        return stop(Code::DriverUnsupported,
                    format!("NVIDIA driver {version} is too old; the oldest that can work is {oldest}"));
    }
    if !open_modules {
        return stop(Code::DriverClosedModules,
                    format!("NVIDIA driver {version} runs with the closed kernel modules; desklab needs the open ones"));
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
    (driver(level, message), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges() {
        let code = |v, open| judge(v, open).1.map(|p| p.code);
        assert_eq!(code(None, true), Some(Code::DriverMissing));
        assert_eq!(code(Some("470.256.02"), true), Some(Code::DriverUnsupported));
        assert_eq!(code(Some("595.112"), true), Some(Code::DriverUnsupported));
        assert_eq!(code(Some("595.112.07"), false), Some(Code::DriverClosedModules));
        assert_eq!(judge(Some("595.112.07"), true).0.level, Level::Ok);
        assert_eq!(judge(Some("620.73.04"), true).0.level, Level::Note);
        assert!(judge(Some("600.10.01"), true).0.message.contains("like 595.112.13"));
    }

    #[test]
    fn the_list_is_in_order() {
        let v: Vec<_> = known().map(|k| parse(k.0).expect(k.0)).collect();
        assert!(v.is_sorted() && known().any(|k| k.1));
    }
}
