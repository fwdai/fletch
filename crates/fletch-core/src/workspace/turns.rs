//! `impl WorkspaceManager` — Fletch-origin user turns and their timing.

use rusqlite::OptionalExtension;

use super::sessions::current_session_id;
use super::*;
use crate::agent::PromptTexts;

/// Where a user turn sits among its session's records, as a SQL expression
/// over `t` (`session_user_turns`) and `r` (its prompt record, LEFT JOINed on
/// `native_id`): the prompt record's seq once paired. A turn that ended
/// without one ran, or was stopped, without the provider logging its prompt,
/// so it sits just past the records that existed when it was sent:
/// `record_watermark + 1`. NULL for a turn still in flight (its echo may yet
/// arrive) or a row from before watermarks, which have no position.
///
/// The cut a turn names is a record seq, and a turn placed this way shares
/// it with whatever record came next, so a cut there drops it with that
/// record's turn: an echo-less turn followed straight by another's prompt
/// stays out of a branch cut before that next turn.
pub(super) const TURN_POSITION: &str = "COALESCE(r.seq, CASE
         WHEN t.native_id IS NULL AND t.ended_at IS NOT NULL THEN t.record_watermark + 1
     END)";

/// One session's user turns in seq order, each tagged `inherited` as given —
/// the row decoder behind the stitched history read (`lineage`). `below`
/// keeps only the turns positioned below that seq ([`TURN_POSITION`]); a turn
/// still in flight has no position yet, so it is left out. `None` keeps every
/// turn, pending ones included.
pub(super) fn query_turns(
    conn: &Connection,
    session_id: &str,
    below: Option<i64>,
    inherited: bool,
) -> Result<Vec<UserTurn>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT t.turn_id, t.seq, t.text, t.attachments, t.native_id, t.started_at, t.ended_at,
                t.outcome, {TURN_POSITION}, t.provider_run_ms
         FROM session_user_turns t
         LEFT JOIN transcripts.session_records r ON r.session_id = t.session_id AND r.native_id = t.native_id
         WHERE t.session_id = ?1 AND (?2 IS NULL OR {TURN_POSITION} < ?2)
         ORDER BY t.seq ASC",
    ))?;
    let rows: Vec<(UserTurn, String)> = stmt
        .query_map(rusqlite::params![session_id, below], |r| {
            Ok((
                UserTurn {
                    turn_id: r.get(0)?,
                    session_id: session_id.to_string(),
                    seq: r.get(1)?,
                    text: r.get(2)?,
                    attachments: Vec::new(),
                    native_id: r.get(4)?,
                    started_at: r.get(5)?,
                    ended_at: r.get(6)?,
                    outcome: r.get(7)?,
                    position: r.get(8)?,
                    provider_run_ms: r.get(9)?,
                    inherited,
                },
                r.get(3)?,
            ))
        })?
        .collect::<std::result::Result<_, rusqlite::Error>>()?;
    rows.into_iter()
        .map(|(turn, attachments_text)| {
            let attachments = serde_json::from_str(&attachments_text)
                .map_err(|e| Error::Other(format!("deserialize attachments: {e}")))?;
            Ok(UserTurn {
                attachments,
                ..turn
            })
        })
        .collect()
}

impl WorkspaceManager {
    // ── Outgoing user turns (session_user_turns) ──────────────────────────

    /// Insert an outgoing user message for the workspace's current session.
    /// Idempotent on `turn_id` (send auto-retries reuse the same id). Returns
    /// `true` if a new row was inserted, `false` on duplicate / no session.
    ///
    /// Callers insert before the message reaches the agent, so the row's
    /// `record_watermark` (the session's last record seq, read in the same
    /// statement) is below the record its prompt produces
    /// (`associate_pending_user_turns`).
    pub fn insert_user_turn(
        &self,
        workspace_id: &str,
        turn_id: &str,
        text: &str,
        attachments: &[String],
    ) -> Result<bool> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(false);
        };
        let attachments_json = serde_json::to_string(attachments)
            .map_err(|e| Error::Other(format!("serialize attachments: {e}")))?;

        let tx = conn.unchecked_transaction()?;
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM session_user_turns WHERE session_id = ?1",
            [&sid],
            |r| r.get(0),
        )?;
        let n = tx.execute(
            "INSERT OR IGNORE INTO session_user_turns
                (turn_id, session_id, seq, text, attachments, native_id, record_watermark,
                 created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL,
                     (SELECT COALESCE(MAX(seq), 0) FROM transcripts.session_records WHERE session_id = ?2),
                     ?6)",
            rusqlite::params![turn_id, sid, seq, text, attachments_json, now_millis()],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Withdraw turns that never reached the agent as themselves: the row
    /// [`Self::insert_user_turn`] just created for a send that then failed, or
    /// the rows of queued follow-ups that went out folded into another turn's
    /// coalesced prompt. Only a row that never ran, never matched and has no
    /// outcome is removed; any of those makes it a turn of its own.
    pub fn delete_pending_user_turns(&self, turn_ids: &[String]) -> Result<()> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare(
            "DELETE FROM session_user_turns
             WHERE turn_id = ?1 AND native_id IS NULL AND started_at IS NULL
               AND outcome IS NULL",
        )?;
        for turn_id in turn_ids {
            stmt.execute([turn_id])?;
        }
        Ok(())
    }

    /// Open a turn's row as it flips to Running, with the caller's timestamp
    /// so the same value reaches the live timer (via the `turn:started` event)
    /// and the persisted duration. It opens a row that is not open: one that
    /// never ran, or one whose earlier attempt has ended (a turn handed to the
    /// agent again after the login it ran on was refused), whose end and
    /// outcome are the new attempt's to write. A row already open keeps its
    /// clock. No-op when the row doesn't exist.
    pub fn mark_user_turn_started(&self, turn_id: &str, started_at: i64) -> Result<()> {
        let conn = self.db.lock();
        conn.execute(
            "UPDATE session_user_turns SET started_at = ?1, ended_at = NULL, outcome = NULL
             WHERE turn_id = ?2 AND (started_at IS NULL OR ended_at IS NOT NULL)",
            rusqlite::params![started_at, turn_id],
        )?;
        Ok(())
    }

    /// Withdraw a turn's run start: the hand-off to the process failed after
    /// the stamp above, so the turn never ran. Clearing `started_at` keeps the
    /// row out of `mark_user_turn_ended`'s open-turn set — an unrelated Idle
    /// would otherwise close it — and lets the retry's own stamp land. A turn
    /// already closed is left alone.
    pub fn unmark_user_turn_started(&self, turn_id: &str) -> Result<()> {
        let conn = self.db.lock();
        conn.execute(
            "UPDATE session_user_turns SET started_at = NULL
             WHERE turn_id = ?1 AND ended_at IS NULL",
            [turn_id],
        )?;
        Ok(())
    }

    /// Close the in-flight turn at turn end by stamping `ended_at` and
    /// `outcome` on the open turn (started, not yet ended) of the workspace's
    /// current session, and return its stats for telemetry. `None` when none is open — e.g. the
    /// resting Idle emitted at spawn, or a turn the provider opened on its own,
    /// which has no row. At
    /// most one turn is ever open per session (each end closes the open turn
    /// before the next one starts), but the `WHERE` would safely close all open
    /// turns if one were ever stranded; duration then anchors on the earliest.
    pub fn mark_user_turn_ended(
        &self,
        workspace_id: &str,
        outcome: TurnOutcome,
    ) -> Result<Option<ClosedTurn>> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(None);
        };
        let started_at: Option<i64> = conn.query_row(
            "SELECT MIN(started_at) FROM session_user_turns
             WHERE session_id = ?1 AND started_at IS NOT NULL AND ended_at IS NULL",
            [&sid],
            |r| r.get(0),
        )?;
        let Some(started_at) = started_at else {
            return Ok(None);
        };
        let now = now_millis();
        conn.execute(
            "UPDATE session_user_turns SET ended_at = ?1, outcome = ?3
             WHERE session_id = ?2 AND started_at IS NOT NULL AND ended_at IS NULL",
            rusqlite::params![now, sid, outcome.as_str()],
        )?;
        // Records land before the terminal event that trips turn-end detection,
        // so the window is complete by the time we get here.
        let record_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM transcripts.session_records
             WHERE session_id = ?1 AND created_at BETWEEN ?2 AND ?3",
            rusqlite::params![sid, started_at, now],
            |r| r.get(0),
        )?;
        Ok(Some(ClosedTurn {
            duration_ms: now - started_at,
            record_count,
        }))
    }

    /// The newest turn of the workspace's current session to have started
    /// running — the one in flight, or the last to run. A follow-up queued
    /// behind it has not, and a turn the provider opens on its own writes no
    /// row, so `None` also means the host does not know which turn this is.
    pub fn latest_user_turn_id(&self, workspace_id: &str) -> Result<Option<String>> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(None);
        };
        Ok(conn
            .query_row(
                "SELECT turn_id FROM session_user_turns
                 WHERE session_id = ?1 AND started_at IS NOT NULL
                 ORDER BY seq DESC LIMIT 1",
                [&sid],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Count a turn the provider opened on its own, from `started_at` to now,
    /// toward the turn it followed: the latest one of the workspace's current
    /// session to have run and closed. Nothing to count it toward (a session
    /// whose only turns are an ancestor's, say) drops it.
    pub fn add_provider_run(&self, workspace_id: &str, started_at: i64) -> Result<()> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(());
        };
        conn.execute(
            "UPDATE session_user_turns SET provider_run_ms = provider_run_ms + ?1
             WHERE turn_id = (
                 SELECT turn_id FROM session_user_turns
                 WHERE session_id = ?2 AND started_at IS NOT NULL AND ended_at IS NOT NULL
                 ORDER BY seq DESC LIMIT 1
             )",
            rusqlite::params![(now_millis() - started_at).max(0), sid],
        )?;
        Ok(())
    }

    /// Mark turns whose messages were dropped before they ever ran — queued
    /// follow-ups an archive or discard throws away — as `failed`, so their
    /// rows read as given up on rather than waiting forever. Only a row that
    /// never started and has no outcome yet is touched; a message that was
    /// queued without a row (the busy path writes none) has nothing to mark.
    pub fn mark_user_turns_abandoned(&self, turn_ids: &[String]) -> Result<()> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare(
            "UPDATE session_user_turns SET outcome = ?2
             WHERE turn_id = ?1 AND started_at IS NULL AND outcome IS NULL",
        )?;
        for turn_id in turn_ids {
            stmt.execute(rusqlite::params![turn_id, TurnOutcome::Failed.as_str()])?;
        }
        Ok(())
    }

    /// Pair the pending (`native_id IS NULL`) user turns of the workspace's
    /// current session with the transcript records that echo their prompts,
    /// filling in `native_id`. Run after every transcript ingest. Returns the
    /// number newly paired.
    ///
    /// Pairing is by position, the same for every provider: its reader names
    /// which records are the session's own prompt echoes (`prompt_texts`), and
    /// the pending turns, in send order, each take the first unclaimed echo
    /// past both the turn's `record_watermark` and the echo the turn before it
    /// took in this pass. Text only guards a pairing, it never finds one: the
    /// echo must open with the turn's text as whole lines (so "fix" never takes
    /// "fix the build"), or contain its first attachment path when it has
    /// attachments (the runner adds an `Attached file: <path>` line, and a
    /// path is the more distinctive of the two). The guard is what keeps a
    /// user record with no row behind it (one the provider wrote itself, or a
    /// prompt Fletch did not send) from being taken by the wrong turn. At worst a
    /// turn stays pending; a wrong claim would be worse, since every cut at the
    /// turn (`resolve_anchor`) lands on the record it claimed.
    ///
    /// A turn left without an echo (stopped before the provider logged it)
    /// stays pending without holding up the turns after it; it is placed by its
    /// watermark instead (`query_turns`). Turns sent during one running turn
    /// (claude's live injections), or before the previous turn's ingest
    /// finished, share a watermark, and the order rule pairs them in send order.
    ///
    /// A record at or below the watermark was stored before the turn's row,
    /// and so before its message went out (`insert_user_turn`): it is never the
    /// echo. A seq is fixed for good: a re-ingested record keeps its first row
    /// (`append_session_records`). A row from before the watermark existed has
    /// none, and is bounded by the order rule alone.
    pub fn associate_pending_user_turns(
        &self,
        workspace_id: &str,
        prompt_texts: PromptTexts,
    ) -> Result<usize> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(0);
        };

        // Pending turns, oldest first.
        let pending: Vec<(String, String, String, Option<i64>)> = {
            let mut stmt = conn.prepare(
                "SELECT turn_id, text, attachments, record_watermark FROM session_user_turns
                 WHERE session_id = ?1 AND native_id IS NULL ORDER BY seq ASC",
            )?;
            let v = stmt
                .query_map([&sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<std::result::Result<_, rusqlite::Error>>()?;
            v
        };
        if pending.is_empty() {
            return Ok(0);
        }

        // Transcript records past the lowest watermark, oldest first: nothing
        // at or below it can be any pending turn's echo.
        let floor = pending
            .iter()
            .map(|(.., watermark)| watermark.unwrap_or(0))
            .min()
            .unwrap_or(0);
        let records: Vec<(i64, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT seq, native_id, body FROM transcripts.session_records
                 WHERE session_id = ?1 AND source = 'transcript' AND seq > ?2
                 ORDER BY seq ASC",
            )?;
            let v = stmt
                .query_map(rusqlite::params![sid, floor], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<std::result::Result<_, rusqlite::Error>>()?;
            v
        };
        let bodies: Vec<serde_json::Value> = records
            .iter()
            .map(|(_, _, body)| serde_json::from_str(body).unwrap_or_default())
            .collect();
        // (seq, native_id, prompt text) of every echo, oldest first.
        let echoes: Vec<(i64, &str, String)> = records
            .iter()
            .zip(prompt_texts(&bodies))
            .filter_map(|((seq, nid, _), prompt)| Some((*seq, nid.as_str(), prompt?)))
            .collect();

        // native_ids already claimed by any user turn for this session.
        let mut claimed: std::collections::HashSet<String> = {
            let mut stmt = conn.prepare(
                "SELECT native_id FROM session_user_turns
                 WHERE session_id = ?1 AND native_id IS NOT NULL",
            )?;
            let v = stmt
                .query_map([&sid], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<_, rusqlite::Error>>()?;
            v
        };

        let tx = conn.unchecked_transaction()?;
        let mut associated = 0usize;
        // The seq the previous turn of this pass took.
        let mut taken = 0i64;
        for (turn_id, text, attachments_text, watermark) in pending {
            let attachments: Vec<String> =
                serde_json::from_str(&attachments_text).unwrap_or_default();
            let text = text.trim();
            let fits = |echo: &str| match attachments.first() {
                Some(path) => echo.contains(path.as_str()),
                None => {
                    !text.is_empty()
                        && echo
                            .strip_prefix(text)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\n'))
                }
            };
            let after = watermark.unwrap_or(0).max(taken);
            let hit = echoes
                .iter()
                .find(|(seq, nid, echo)| *seq > after && !claimed.contains(*nid) && fits(echo));
            if let Some((seq, nid, _)) = hit {
                tx.execute(
                    "UPDATE session_user_turns SET native_id = ?1 WHERE turn_id = ?2",
                    rusqlite::params![nid, turn_id],
                )?;
                claimed.insert(nid.to_string());
                taken = *seq;
                associated += 1;
            }
        }
        tx.commit()?;
        Ok(associated)
    }
}
