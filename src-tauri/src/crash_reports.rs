//! Whether crash and error reports may leave this machine.
//!
//! Every report passes Sentry's `before_send`, which asks [`allowed`]. The
//! answer is read from the database each time, over a read-only connection of
//! its own: the record of what was disclosed and chosen (`data_sharing`) is
//! the only copy there is, and whichever database is in place speaks for
//! itself. Nothing is cached or mirrored, so nothing can outlive the database
//! it was true of — a restored or fresh one is asked like any other.
//!
//! Two of `before_send`'s callers run where the app's own connection does not
//! exist: a failure early in startup, before the database is opened, and the
//! minidump handler, a separate process that outlives a hard crash of this
//! one. Hence the separate connection, opened by path.
//!
//! A report goes out only when all of these hold, and anything that prevents
//! finding out — no database, one that cannot be read, a busy one — counts as
//! no: a report that cannot prove it is wanted is not sent.
//!
//! * the environment has not opted out (`DO_NOT_TRACK`);
//! * the disclosure on the welcome screen has been passed;
//! * the crash-report switch is not off.

use std::path::{Path, PathBuf};

use fletch_core::telemetry::env_opt_out;
use rusqlite::{Connection, OpenFlags};

use crate::data_sharing::DataSharing;

/// The app's database. Resolved without an `AppHandle`: both early readers run
/// before there is one.
fn db_file() -> PathBuf {
    fletch_core::data_dir().join(fletch_core::database::DB_FILENAME)
}

/// Whether a report may be sent right now. Read per report: reports are rare,
/// and the minidump handler has to see a switch flipped in the app after it
/// was started.
pub fn allowed() -> bool {
    !env_opt_out() && allowed_by(&db_file())
}

fn allowed_by(db: &Path) -> bool {
    // Read-only, and so never creating a database that is not there.
    Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|conn| DataSharing::read(&conn))
        .is_ok_and(|sharing| sharing.disclosed && sharing.crashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_sharing::CRASHES_SETTING;
    use fletch_core::database;

    /// A data directory as boot leaves one, and the path of its database.
    fn data_dir() -> (tempfile::TempDir, fletch_core::DbState, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let db = database::init(dir.path()).unwrap();
        let path = dir.path().join(database::DB_FILENAME);
        (dir, db, path)
    }

    #[test]
    fn nothing_is_allowed_before_the_disclosure() {
        let (_dir, _db, path) = data_dir();
        assert!(!allowed_by(&path));
    }

    #[test]
    fn the_disclosure_allows_reports_and_the_switch_stops_them() {
        let (_dir, db, path) = data_dir();
        DataSharing::commit(&db.lock(), true, true).unwrap();
        assert!(allowed_by(&path));

        database::set_setting(&db.lock(), CRASHES_SETTING, "false").unwrap();
        assert!(
            !allowed_by(&path),
            "the switch is seen as soon as it is flipped"
        );
        database::set_setting(&db.lock(), CRASHES_SETTING, "true").unwrap();
        assert!(allowed_by(&path));
    }

    #[test]
    fn opting_out_on_the_welcome_screen_never_opens_the_gate() {
        let (_dir, db, path) = data_dir();
        DataSharing::commit(&db.lock(), true, false).unwrap();
        assert!(!allowed_by(&path));
    }

    #[test]
    fn no_database_means_no_and_none_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(database::DB_FILENAME);
        assert!(!allowed_by(&path));
        assert!(!path.exists());
    }

    #[test]
    fn a_file_that_is_not_a_database_means_no() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(database::DB_FILENAME);
        std::fs::write(&path, "not a database").unwrap();
        assert!(!allowed_by(&path));
    }

    /// A restore that copies another database over this one in place: same
    /// path, same file, different contents. What the restored database says is
    /// what counts — here, that nothing was ever disclosed.
    #[test]
    fn a_database_restored_in_place_answers_for_itself() {
        let (_dir, db, path) = data_dir();
        DataSharing::commit(&db.lock(), true, true).unwrap();
        assert!(allowed_by(&path));
        // The app is not running during a restore.
        drop(db);

        let (_other_dir, other, other_path) = data_dir();
        drop(other);
        std::fs::copy(&other_path, &path).unwrap();
        assert!(!allowed_by(&path));

        // And the other way: an opted-out database restored over a fresh one.
        let (_out_dir, opted_out, out_path) = data_dir();
        DataSharing::commit(&opted_out.lock(), true, false).unwrap();
        drop(opted_out);
        std::fs::copy(&out_path, &path).unwrap();
        assert!(!allowed_by(&path));
    }
}
