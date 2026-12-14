//! The queue's builder for an item no workflow is named for: an ordinary agent.
//!
//! While its agent works the item is `active` with `agent_id` set and no
//! `run_id` — a combination nothing else writes (the manual hand-off stamps
//! `agent_id` only on `proposed | open`). It settles through the same
//! [`Settlement`] a run does: a bound pull request puts it in review, an agent
//! deleted or archived without one puts it back on the board, and it counts
//! against `roadmap.max_concurrent` while it is `active`.
//!
//! The spawn goes through [`crate::commands::spawn_agent_impl`], the entry point
//! the desktop's and the remote's `spawn_agent` share. Reads here take the
//! caller's connection; [`start`] locks only to read and never across an await.

use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension};

use super::drainer::{FinalizedPr, Settlement};
use super::Db;
use crate::host::EngineCtx;

/// The `dispatched` detail for an agent build, where a run names its workflow.
pub(crate) const BUILT_BY_AGENT: &str = "an agent";

pub(crate) const AGENT_ARCHIVED: &str = "its agent was archived without opening a pull request";
pub(crate) const AGENT_DELETED: &str = "its agent was deleted";
pub(crate) const AGENT_UNSTARTABLE: &str = "its agent couldn't be started";

/// Nothing else opens the pull request for an agent build, so the brief asks.
const OPEN_A_PR: &str = "When the work is done, commit it and open a pull request with the \
                         `open_pr` op — nothing else will open one for this item.";

/// The ticket ([`super::drainer::build_brief`]) as an agent's first prompt.
pub(crate) fn brief(ticket: String) -> String {
    format!("{ticket}\n\n{OPEN_A_PR}")
}

/// The agent's side of [`super::drainer::settle`]. `archived` is `None` when
/// the agent's workspace row is gone; `pr` is the pull request bound to one of
/// its checkouts.
pub(crate) fn settle(archived: Option<bool>, pr: Option<&FinalizedPr>) -> Settlement {
    match (archived, pr) {
        (_, Some(_)) => Settlement::InReview,
        (None, None) => Settlement::Released(AGENT_DELETED),
        (Some(true), None) => Settlement::Released(AGENT_ARCHIVED),
        (Some(false), None) => Settlement::Running,
    }
}

/// Where the agent building an item stands, read off its workspace row and its
/// checkouts. `None` when the read fails — nothing is released on a guess.
pub(crate) fn settlement(
    conn: &Connection,
    agent_id: &str,
) -> Option<(Settlement, Option<FinalizedPr>)> {
    let read = || -> rusqlite::Result<(Option<bool>, Option<FinalizedPr>)> {
        let archived = conn
            .query_row(
                "SELECT archived_at IS NOT NULL FROM workspaces WHERE id = ?1",
                [agent_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
        Ok((archived, bound_pr(conn, agent_id)?))
    };
    match read() {
        Ok((archived, pr)) => Some((settle(archived, pr.as_ref()), pr)),
        Err(e) => {
            tracing::warn!(agent_id, error = %e, "roadmap drainer: cannot read the build agent");
            None
        }
    }
}

/// The PR bound to the agent's checkout of the project's primary repo, when it
/// has a URL. That repo is the one the board reads an item's PR in
/// (`drainer::primary_repo_path`, the same first-created rule), so a PR the
/// agent opened in another of the project's repos is not the item's: its number
/// would be looked up in the wrong repository.
fn bound_pr(conn: &Connection, agent_id: &str) -> rusqlite::Result<Option<FinalizedPr>> {
    conn.query_row(
        "SELECT t.pr_url, t.pr_number FROM worktrees t
          WHERE t.workspace_id = ?1 AND t.pr_number IS NOT NULL
            AND TRIM(COALESCE(t.pr_url, '')) <> ''
            AND t.repo_id = (SELECT r.id FROM repos r
                               JOIN workspaces w ON w.project_id = r.project_id
                              WHERE w.id = ?1 ORDER BY r.created_at LIMIT 1)",
        [agent_id],
        |r| {
            Ok(FinalizedPr {
                url: r.get(0)?,
                number: r.get(1)?,
            })
        },
    )
    .optional()
}

/// Items of the project an agent is building — counted with live runs against
/// the concurrency cap.
pub(crate) fn live_count(conn: &Connection, project_id: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM roadmap_items
          WHERE project_id = ?1 AND status = 'active'
            AND agent_id IS NOT NULL AND run_id IS NULL",
        [project_id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
    .max(0) as usize
}

/// The provider of the project's newest live ordinary agent: what was last
/// chosen to work in this project.
pub(crate) fn recent_provider(conn: &Connection, project_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT s.provider FROM workspaces w
           JOIN sessions s ON s.workspace_id = w.id AND s.superseded_at IS NULL
          WHERE w.project_id = ?1 AND w.archived_at IS NULL
            AND w.owner_run_id IS NULL AND w.purpose IS NULL
          ORDER BY w.created_at DESC LIMIT 1",
        [project_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|p| !p.trim().is_empty())
}

/// The provider a build agent runs under: [`recent_provider`], else the host's
/// first installed provider that isn't signed out, else `None` — which
/// `spawn_agent_impl` defaults like any spawn that names none.
async fn provider(db: &Db, project_id: &str) -> Option<String> {
    let recent = {
        let conn = db.lock();
        recent_provider(&conn, project_id)
    };
    if recent.is_some() {
        return recent;
    }
    crate::agent::host_providers()
        .await
        .into_iter()
        .find(|p| p.installed && p.auth != Some("signed_out"))
        .map(|p| p.id)
}

/// Spawn an ordinary agent in `repo_path` and hand it `brief` as its first
/// turn, with the provider's default model and effort. Its id, or why it
/// couldn't start.
pub(crate) async fn start(
    ctx: &Arc<EngineCtx>,
    db: &Db,
    project_id: &str,
    repo_path: String,
    brief: String,
) -> Result<String, String> {
    let sup = ctx
        .supervisor()
        .ok_or_else(|| "the agent supervisor isn't running".to_string())?;
    let provider = provider(db, project_id).await;
    let agent = crate::commands::spawn_agent_impl(
        sup.clone(),
        ctx.clone(),
        repo_path,
        provider,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(brief.clone()),
        None,
        None,
        None,
    )
    .await
    .map_err(|e| e.to_string())?;
    let turn_id = uuid::Uuid::new_v4().to_string();
    sup.send_user_message(ctx, &agent.id, &turn_id, &brief, &[])
        .await
        .map_err(|e| format!("agent {} started but never got its task — {e}", agent.name))?;
    Ok(agent.id)
}

#[cfg(test)]
#[path = "tests/agent_build.rs"]
mod tests;
