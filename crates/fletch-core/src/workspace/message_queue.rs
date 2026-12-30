//! `impl WorkspaceManager` — the pending outgoing-message queue.

use super::sessions::current_session_id;
use super::*;

impl WorkspaceManager {
    // ── Queued follow-up messages (pending_messages) ─────────────────────
    // The stored copy of the in-memory `MessageQueue` (see `message_queue`),
    // so what an agent is still owed survives an app restart. The queue in
    // memory is the record; these rows are rewritten from it, whole, after
    // every change (`Supervisor::change_queue`). Unlike `session_user_turns`
    // these are *un-delivered* messages: once delivered they are a normal
    // turn and no longer in the queue, so no longer here.

    /// Make the stored queue of the workspace's current session exactly
    /// `queue`: its messages in order, each marked with whether the queue is
    /// stopped. Whole and in one transaction, so the rows are never a mix of
    /// two states of the queue. A no-op (`Ok`) when the workspace has no
    /// session yet: a message is only ever held for a session.
    pub fn store_pending_messages(
        &self,
        workspace_id: &str,
        queue: &crate::message_queue::StoredQueue,
    ) -> Result<()> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(());
        };
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM pending_messages WHERE session_id = ?1", [&sid])?;
        for (seq, msg) in (1_i64..).zip(&queue.messages) {
            let attachments_json = serde_json::to_string(&msg.attachments)
                .map_err(|e| Error::Other(format!("serialize attachments: {e}")))?;
            tx.execute(
                "INSERT INTO pending_messages
                    (session_id, seq, turn_id, text, attachments, created_at, parked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    sid,
                    seq,
                    msg.turn_id,
                    msg.text,
                    attachments_json,
                    now_millis(),
                    queue.parked
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Drop every persisted follow-up for the workspace's current session
    /// (archive / discard teardown). Discard removes the workspace row and the
    /// FK cascade handles it too; archive keeps the row, so this clears it.
    pub fn clear_pending_messages(&self, workspace_id: &str) -> Result<()> {
        let conn = self.db.lock();
        let Some(sid) = current_session_id(&conn, workspace_id) else {
            return Ok(());
        };
        conn.execute("DELETE FROM pending_messages WHERE session_id = ?1", [&sid])?;
        Ok(())
    }

    /// The workspaces whose stored queue the user stopped, among those
    /// [`Self::read_all_pending_messages`] reads back.
    pub fn read_parked_queues(&self) -> Result<Vec<String>> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT s.workspace_id
             FROM pending_messages p
             JOIN sessions s ON s.id = p.session_id AND s.superseded_at IS NULL
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE w.archived_at IS NULL AND p.parked = 1",
        )?;
        let parked = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, rusqlite::Error>>()?;
        Ok(parked)
    }

    /// Every persisted follow-up across all non-archived workspaces, for
    /// rehydrating the in-memory queue at startup. Returns `(workspace_id,
    /// PendingMsg)` pairs in per-workspace enqueue (seq) order. Archived
    /// workspaces are excluded so a leftover row can never resurrect a queue for
    /// an agent the user has put away, and so are superseded sessions: only the
    /// current one has an agent to deliver to.
    pub fn read_all_pending_messages(
        &self,
    ) -> Result<Vec<(String, crate::message_queue::PendingMsg)>> {
        let conn = self.db.lock();
        let mut stmt = conn.prepare(
            "SELECT s.workspace_id, p.turn_id, p.text, p.attachments
             FROM pending_messages p
             JOIN sessions s ON s.id = p.session_id AND s.superseded_at IS NULL
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE w.archived_at IS NULL
             ORDER BY s.workspace_id, p.seq ASC",
        )?;
        let rows: Vec<(String, String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<std::result::Result<_, rusqlite::Error>>()?;
        rows.into_iter()
            .map(|(workspace_id, turn_id, text, attachments_text)| {
                let attachments = serde_json::from_str(&attachments_text)
                    .map_err(|e| Error::Other(format!("deserialize attachments: {e}")))?;
                Ok((
                    workspace_id,
                    crate::message_queue::PendingMsg {
                        turn_id,
                        text,
                        attachments,
                    },
                ))
            })
            .collect()
    }
}
