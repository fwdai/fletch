//! Whether crash and error reports may leave this machine.
//!
//! Reports go through Sentry's `before_send`, and two of its callers have no
//! database to ask: a failure early in startup, before the DB is open, and the
//! minidump handler, a separate process that outlives a hard crash of this
//! one. So the answer is kept where both can read it: one word in a file under
//! `~/.fletch`, rewritten by the app whenever the answer changes
//! ([`record`]). The user's choice itself is the `crash_reports_enabled`
//! setting; the file is that choice as the reporters see it.
//!
//! Reports are held to the same three conditions as usage events (see
//! `fletch_core::telemetry`): the Settings toggle, the environment's opt-out,
//! and — on a fresh install — the disclosure on the welcome screen. The file
//! says `on` only when all three allow it, and anything else, including a
//! missing or unreadable file, means no: a report that cannot prove it is
//! wanted is not sent.

use std::path::{Path, PathBuf};

use fletch_core::telemetry::env_opt_out;

/// `settings` key holding the user's choice. Opt-out: anything but an explicit
/// `"false"` means enabled. Backend-owned, like `telemetry_enabled`.
pub const SETTING: &str = "crash_reports_enabled";

const ON: &str = "on";
const OFF: &str = "off";

/// `~/.fletch/crash_reports` (`~/.fletch/dev/…` in a debug build).
fn gate_file() -> Option<PathBuf> {
    Some(
        dirs::home_dir()?
            .join(".fletch")
            .join(fletch_core::build_state_subpath("crash_reports")),
    )
}

/// Whether a report may be sent right now. Read per report rather than cached:
/// reports are rare, and the minidump handler has to see a switch flipped in
/// the app after it was started.
pub fn allowed() -> bool {
    !env_opt_out() && gate_file().is_some_and(|file| reads_on(&file))
}

/// Make `allowed` what every reporter sees from here on.
pub fn record(allowed: bool) {
    if let Some(file) = gate_file() {
        write(&file, allowed);
    }
}

fn reads_on(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|word| word.trim() == ON)
}

fn write(file: &Path, allowed: bool) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, if allowed { ON } else { OFF });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recorded_yes_allows_a_report() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dev").join("crash_reports");
        assert!(!reads_on(&file), "no file yet: nothing was agreed to");

        write(&file, true);
        assert!(reads_on(&file));
        write(&file, false);
        assert!(!reads_on(&file));

        std::fs::write(&file, "yes please").unwrap();
        assert!(!reads_on(&file), "only the exact word counts");
    }
}
