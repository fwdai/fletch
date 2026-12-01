//! What the user was told Fletch reports, and what they chose: the one record
//! every reporter answers to.
//!
//! It lives in the `settings` table and nowhere else. Usage events
//! (`fletch_core::telemetry`) are gated from it at launch, and crash reports
//! read it straight from the database each time one is about to leave
//! (`crash_reports`). There is no second copy to fall out of step with it, so
//! whatever database is in place — the same one, a restored one, a fresh one —
//! speaks for itself.
//!
//! Three things are recorded, and the welcome screen's exit writes them
//! together ([`DataSharing::commit`]): that the disclosure was passed, and the
//! answer to each of the two switches on it. Written in one transaction, so a
//! database never says "disclosed" without also saying what was chosen.

use fletch_core::database;
use fletch_core::host::boot::ONBOARDING_COMPLETE_SETTING;
use rusqlite::{Connection, OptionalExtension};

/// Set once the welcome screen that carries the disclosure has been left.
/// Backend-owned and written only by [`DataSharing::commit`].
pub const DISCLOSED_SETTING: &str = "data_sharing_disclosed";
/// The usage-analytics switch. Opt-out: only an explicit `"false"` is off.
pub const USAGE_SETTING: &str = "telemetry_enabled";
/// The crash-report switch. Opt-out: only an explicit `"false"` is off.
pub const CRASHES_SETTING: &str = "crash_reports_enabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataSharing {
    /// The user has been shown what is reported and the switches for it.
    /// Until then nothing is, whatever the switches say.
    pub disclosed: bool,
    pub usage: bool,
    pub crashes: bool,
}

impl DataSharing {
    /// Nothing disclosed, nothing allowed: what a database that cannot be read
    /// amounts to.
    pub const NONE: Self = Self {
        disclosed: false,
        usage: false,
        crashes: false,
    };

    /// Read the record. An error is an error, not a default: the callers turn
    /// it into [`Self::NONE`], so a database that cannot answer allows nothing.
    ///
    /// An install that finished its onboarding counts as disclosed without the
    /// flag: onboarding is only ever marked complete after the disclosure has
    /// been stored (`closeOnboarding`), and installs from before the flag saw
    /// the disclosure on the way to completing it.
    pub fn read(conn: &Connection) -> rusqlite::Result<Self> {
        let get = |key: &str| -> rusqlite::Result<Option<String>> {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
        };
        let is =
            |key: &str, word: &str| Ok::<_, rusqlite::Error>(get(key)?.as_deref() == Some(word));
        Ok(Self {
            disclosed: is(DISCLOSED_SETTING, "true")? || is(ONBOARDING_COMPLETE_SETTING, "true")?,
            usage: !is(USAGE_SETTING, "false")?,
            crashes: !is(CRASHES_SETTING, "false")?,
        })
    }

    /// Record that the disclosure was passed, with the answer to each switch.
    /// All three or none: on any failure the database is as it was.
    pub fn commit(conn: &Connection, usage: bool, crashes: bool) -> Result<(), String> {
        let word = |on: bool| if on { "true" } else { "false" };
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (key, value) in [
            (USAGE_SETTING, word(usage)),
            (CRASHES_SETTING, word(crashes)),
            (DISCLOSED_SETTING, "true"),
        ] {
            database::set_setting(&tx, key, value).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, fletch_core::DbState) {
        let dir = tempfile::tempdir().unwrap();
        let db = database::init(dir.path()).unwrap();
        (dir, db)
    }

    #[test]
    fn a_fresh_database_has_disclosed_nothing() {
        let (_dir, db) = db();
        let read = DataSharing::read(&db.lock()).unwrap();
        assert!(!read.disclosed);
        // The switches default on, which means nothing until the disclosure.
        assert!(read.usage && read.crashes);
    }

    #[test]
    fn the_disclosure_is_stored_with_both_choices() {
        let (_dir, db) = db();
        DataSharing::commit(&db.lock(), false, true).unwrap();
        assert_eq!(
            DataSharing::read(&db.lock()).unwrap(),
            DataSharing {
                disclosed: true,
                usage: false,
                crashes: true,
            }
        );
    }

    /// An install from before the flag: onboarding complete, nothing else.
    #[test]
    fn a_completed_onboarding_counts_as_disclosed() {
        let (_dir, db) = db();
        database::set_setting(&db.lock(), ONBOARDING_COMPLETE_SETTING, "true").unwrap();
        let read = DataSharing::read(&db.lock()).unwrap();
        assert!(read.disclosed && read.usage && read.crashes);
    }

    /// The disclosure could not be stored, and the app is started again: the
    /// database it finds says nothing was disclosed, so neither reporter opens
    /// — not even on the defaults.
    #[test]
    fn a_disclosure_that_could_not_be_stored_leaves_nothing_behind() {
        let (dir, db) = db();
        drop(db);
        let path = dir.path().join(database::DB_FILENAME);
        let read_only =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(DataSharing::commit(&read_only, true, true).is_err());
        drop(read_only);

        let restarted = database::init(dir.path()).unwrap();
        assert!(!DataSharing::read(&restarted.lock()).unwrap().disclosed);
    }

    /// A failure part-way leaves no half of the record: the choice written
    /// before it is rolled back with it.
    #[test]
    fn a_disclosure_that_fails_part_way_is_rolled_back() {
        let (_dir, db) = db();
        let conn = db.lock();
        // Refuse the last of the three writes.
        conn.execute_batch(&format!(
            "CREATE TRIGGER refuse_disclosed BEFORE INSERT ON settings
             WHEN NEW.key = '{DISCLOSED_SETTING}'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ))
        .unwrap();
        assert!(DataSharing::commit(&conn, false, false).is_err());

        let read = DataSharing::read(&conn).unwrap();
        assert!(!read.disclosed);
        assert!(
            read.usage && read.crashes,
            "the opt-outs were not left half-written"
        );
    }

    #[test]
    fn a_database_without_the_table_is_an_error_not_a_default() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(DataSharing::read(&conn).is_err());
    }
}
