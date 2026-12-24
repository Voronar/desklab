//! Which NVIDIA drivers a guest can use. The same rules as cli/driver.py; a test compares the tables.
use desklab_api::{Action, Code, Driver, Level, Problem};

/// Releases the backend and the guest module have tables of their own for; another one gets the
/// nearest older one's.
pub const TABLES: [&str; 7] =
    ["535.129.03", "580.178.04", "595.71.05", "595.104.02", "595.112.07", "615.71.09", "620.73.04"];
pub const TESTED: [&str; 1] = ["595.112.07"];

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
    if Some(v) < parse(TABLES[0]) {
        return stop(Code::DriverUnsupported,
                    format!("NVIDIA driver {version} is too old; the oldest that can work is {}", TABLES[0]));
    }
    if !open_modules {
        return stop(Code::DriverClosedModules,
                    format!("NVIDIA driver {version} runs with the closed kernel modules; desklab needs the open ones"));
    }
    let tested = TESTED.join(", ");
    let (level, message) = if TESTED.contains(&version) {
        (Level::Ok, format!("NVIDIA driver {version}, open kernel modules"))
    } else if TABLES.contains(&version) {
        (Level::Note, format!("NVIDIA driver {version} is known but not tested (tested: {tested})"))
    } else {
        let near = TABLES.iter().rev().find(|t| parse(t) < Some(v)).unwrap_or(&TABLES[0]);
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
        assert!(judge(Some("600.10.01"), true).0.message.contains("like 595.112.07"));
    }

    #[test]
    fn same_tables_as_the_command() {
        let py = include_str!("../../cli/driver.py");
        for (name, list) in [("TABLES", &TABLES[..]), ("TESTED", &TESTED[..])] {
            let line = py.lines().find(|l| l.starts_with(&format!("{name} = "))).unwrap();
            let theirs: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
            assert_eq!(theirs, list, "{name}");
        }
    }
}
