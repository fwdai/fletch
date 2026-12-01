//! Whether crash and error reports may leave this machine.
//!
//! Reports go through Sentry's `before_send`, and two of its callers have no
//! database to ask: a failure early in startup, before the DB is open, and the
//! minidump handler, a separate process that outlives a hard crash of this
//! one. So the answer is kept where both can read it: one line in a file,
//! rewritten by the app whenever the answer changes ([`record`]). The user's
//! choice itself is the `crash_reports_enabled` setting; the file is that
//! choice as the reporters see it.
//!
//! The answer is given for one database — the one that holds the choice and
//! the onboarding it was made in — and must not outlive it: to a database that
//! replaced it, nobody has agreed to anything yet. So an `on` names the
//! database it was written for ([`db_stamp`]), and counts only while that very
//! file is still the one in place. Delete the database, restore another over
//! it, or start a fresh one, and the gate is shut until the app has read the
//! new one and said otherwise.
//!
//! Reports are held to the same three conditions as usage events (see
//! `fletch_core::telemetry`): the Settings toggle, the environment's opt-out,
//! and — on a fresh install — the disclosure on the welcome screen. The file
//! says `on` only when all three allow it, and anything else, including a
//! missing or unreadable file, means no: a report that cannot prove it is
//! wanted is not sent.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fletch_core::telemetry::env_opt_out;

/// `settings` key holding the user's choice. Opt-out: anything but an explicit
/// `"false"` means enabled. Backend-owned, like `telemetry_enabled`.
pub const SETTING: &str = "crash_reports_enabled";

const ON: &str = "on";
const OFF: &str = "off";

/// `crash_reports` in the app's data directory, beside the database. Resolved
/// without an `AppHandle`: both early readers run before there is one.
fn gate_file() -> PathBuf {
    fletch_core::data_dir().join("crash_reports")
}

/// The database the gate answers for.
fn db_file() -> PathBuf {
    fletch_core::data_dir().join(fletch_core::database::DB_FILENAME)
}

/// Whether a report may be sent right now. Read per report rather than cached:
/// reports are rare, and the minidump handler has to see a switch flipped in
/// the app after it was started.
pub fn allowed() -> bool {
    !env_opt_out() && reads_on(&gate_file(), &db_file())
}

/// Make `allowed` what every reporter sees from here on.
pub fn record(allowed: bool) {
    write(&gate_file(), &db_file(), allowed);
}

/// What tells one database file from any other that comes to sit at the same
/// path: the moment it was created. Readable without opening the database,
/// which neither early reader can do. `None` when there is no database, or on
/// a filesystem that records no creation time — and without a stamp nothing is
/// allowed.
fn db_stamp(db: &Path) -> Option<String> {
    let born = std::fs::metadata(db).ok()?.created().ok()?;
    Some(born.duration_since(UNIX_EPOCH).ok()?.as_nanos().to_string())
}

/// The gate's text when it allows: the word and the database it is for.
fn on_for(stamp: &str) -> String {
    format!("{ON} {stamp}")
}

fn reads_on(gate: &Path, db: &Path) -> bool {
    let Some(stamp) = db_stamp(db) else {
        return false;
    };
    std::fs::read_to_string(gate).is_ok_and(|text| text.trim() == on_for(&stamp))
}

fn write(gate: &Path, db: &Path, allowed: bool) {
    let text = match db_stamp(db) {
        Some(stamp) if allowed => on_for(&stamp),
        _ => OFF.to_string(),
    };
    if let Some(parent) = gate.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(gate, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A data directory with a database in it, as boot leaves one.
    fn data_dir() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("crash_reports");
        let db = dir.path().join("data.db");
        std::fs::write(&db, "a database").unwrap();
        (dir, gate, db)
    }

    /// Where the filesystem records no creation time there is no stamp, and
    /// the gate never opens: nothing to assert about it opening.
    fn stamps(db: &Path) -> bool {
        db_stamp(db).is_some()
    }

    #[test]
    fn only_a_recorded_yes_allows_a_report() {
        let (_dir, gate, db) = data_dir();
        if !stamps(&db) {
            return;
        }
        assert!(!reads_on(&gate, &db), "no file yet: nothing was agreed to");

        write(&gate, &db, true);
        assert!(reads_on(&gate, &db));
        write(&gate, &db, false);
        assert!(!reads_on(&gate, &db));

        std::fs::write(&gate, "yes please").unwrap();
        assert!(!reads_on(&gate, &db), "only the exact text counts");
        std::fs::write(&gate, ON).unwrap();
        assert!(
            !reads_on(&gate, &db),
            "a yes that names no database is no yes"
        );
    }

    /// The database is gone — deleted on its own, the directory left behind —
    /// and boot has not made a new one yet: the `on` beside it answers for
    /// nothing.
    #[test]
    fn a_yes_does_not_outlive_its_database() {
        let (_dir, gate, db) = data_dir();
        write(&gate, &db, true);
        std::fs::remove_file(&db).unwrap();
        assert!(!reads_on(&gate, &db));
    }

    /// A different database now sits at the path — a fresh one boot created,
    /// or one restored over it. The old `on` was not given for it.
    #[test]
    fn a_yes_does_not_carry_over_to_a_database_that_replaced_it() {
        let (_dir, gate, db) = data_dir();
        if !stamps(&db) {
            return;
        }
        write(&gate, &db, true);
        let old = db_stamp(&db);

        std::fs::remove_file(&db).unwrap();
        // Creation times are fine-grained but not infinitely so.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&db, "another database").unwrap();
        assert_ne!(db_stamp(&db), old);
        assert!(!reads_on(&gate, &db));

        // Once the app has read the new database and said yes for it, it is.
        write(&gate, &db, true);
        assert!(reads_on(&gate, &db));
    }

    /// With no database to answer for, a yes cannot even be recorded.
    #[test]
    fn a_yes_is_not_recorded_without_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("crash_reports");
        let db = dir.path().join("data.db");
        write(&gate, &db, true);
        assert_eq!(std::fs::read_to_string(&gate).unwrap(), OFF);
    }
}
