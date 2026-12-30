use std::sync::Arc;

use crate::agent::accounts;
use crate::agent::AuthStatus;
use crate::error::{Error, Result};
use crate::host::EngineCtx;
use crate::workspace::{AgentRecord, AgentStatus};

use super::events::{emit_status, emit_workspace_changed};
use super::login_refresh::Relaunch;
use super::Supervisor;

const BUSY_MSG: &str = "Wait for the turn to finish before switching accounts.";

fn label(stamp: Option<&str>) -> &str {
    stamp.unwrap_or(accounts::DEFAULT_ACCOUNT)
}

/// The stamp a switch of `record` to `requested` would write (`None` for the
/// default), or why the switch is refused. Reads the record and the accounts
/// root only; the login probe and the busy check come after.
fn target_stamp(record: &AgentRecord, requested: &str) -> Result<Option<String>> {
    if record.archive.is_some() {
        return Err(Error::Other("agent is archived".into()));
    }
    let provider = record.provider.as_str();
    if !accounts::supports_accounts(provider) {
        return Err(Error::Other(format!(
            "`{provider}` has no accounts to switch between."
        )));
    }
    let requested = requested.trim();
    let target = (!accounts::is_default(requested)).then(|| requested.to_string());
    let current = record
        .account
        .as_deref()
        .filter(|id| !accounts::is_default(id));
    if target.as_deref() == current {
        return Err(Error::Other(format!(
            "This agent already runs under the `{}` account.",
            label(current)
        )));
    }
    if let Some(id) = target.as_deref() {
        if !accounts::account_dir(provider, id)?.is_dir() {
            return Err(Error::Other(format!("No {provider} account named `{id}`.")));
        }
    }
    Ok(target)
}

/// `Some(id)` for a managed account, `None` for the default however it is
/// spelled — the one comparison every stamp check uses.
pub(super) fn managed(account: Option<&str>) -> Option<&str> {
    account.filter(|id| !accounts::is_default(id))
}

/// Refuse a target whose login the probe reads as signed out, as a sign-in
/// owed. `Unknown` is let through: the launch is the final word, and a wrong
/// refusal would send the user chasing a login they already have. Blocking: a
/// Keychain presence check or a file read.
pub(super) fn ensure_signed_in(provider: &str, target: Option<&str>) -> Result<()> {
    let (status, detail) =
        accounts::probe_account(provider, target.unwrap_or(accounts::DEFAULT_ACCOUNT))?;
    if status != AuthStatus::SignedOut {
        return Ok(());
    }
    let why = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    Err(Error::SignInOwed(format!(
        "The `{}` account isn't signed in{why}. Sign in under Settings → Providers.",
        label(target)
    )))
}

/// The stamp for a new agent whose spawn names `requested` (an id, or
/// `default`) rather than following Settings, or why it is refused: a
/// provider without accounts, an id with no directory. An account that is
/// signed out is not refused, as the active one is not: the workspace is
/// made, its launch says a sign-in is owed, and it starts once that lands
/// (`Supervisor::sign_in_ended`). Takes no account lock: the stamp is
/// read at launch, which refuses an account removed since
/// (`accounts::existing_account_dir`).
pub(super) fn chosen_account(provider: &str, requested: &str) -> Result<Option<String>> {
    if !accounts::supports_accounts(provider) {
        return Err(Error::Other(format!(
            "`{provider}` has no accounts to pick from."
        )));
    }
    let target = managed(Some(requested.trim())).map(str::to_string);
    if let Some(id) = target.as_deref() {
        if !accounts::account_dir(provider, id)?.is_dir() {
            return Err(Error::Other(format!("No {provider} account named `{id}`.")));
        }
    }
    Ok(target)
}

impl Supervisor {
    /// Move `agent_id`'s workspace onto another account of its provider (an
    /// id, or `default`), keeping the workspace and the conversation. Refused
    /// mid-turn; otherwise the stamp is persisted and a live agent is
    /// relaunched on its own session under it, so the next turn runs on the
    /// new account. That includes a per-turn agent between turns: its handle
    /// froze the account into its launch spec. A session with no process
    /// needs nothing more: whatever launches it next reads the new stamp. A
    /// relaunch that fails puts the old stamp back, so a refusal never leaves
    /// the agent on an account it couldn't start under.
    pub async fn switch_account(
        self: &Arc<Self>,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        account: &str,
    ) -> Result<AgentRecord> {
        // The existence check comes first, so an unknown id never creates a
        // delivery lock. The provider's account lock is held from the first
        // target check through the restamp and relaunch, so neither the old
        // account nor the target can be removed or signed out in between;
        // it comes before the delivery lock, so a removal waiting on it never
        // holds anything a switch needs. Then rewind's prologue: the delivery
        // lock is a send's, so a send that arrives meanwhile waits and then
        // routes to the process launched under the new stamp, and the route
        // keeps an archive from tearing the checkout down under the relaunch.
        let provider = self.workspace.agent(agent_id)?.provider;
        let _account = ctx.account_locks.lock(&provider).await;
        let _delivering = self.lock_delivery(agent_id).await;
        let _route = self.open_route(agent_id)?;

        // The probe and the target's token can take a Keychain read or a
        // refresh, so they run before the lifecycle lock every agent shares.
        let record = self.workspace.agent(agent_id)?;
        let target = target_stamp(&record, account)?;
        let provider = record.provider.clone();
        let probed = target.clone();
        tokio::task::spawn_blocking(move || ensure_signed_in(&provider, probed.as_deref()))
            .await
            .map_err(|e| Error::Other(format!("account probe failed: {e}")))??;
        if self.agents.lock().contains_key(agent_id) {
            if let Err(e) = self
                .prefetch_login_as(agent_id, &record, target.as_deref(), None)
                .await
            {
                self.discard_prefetch(agent_id);
                return Err(Error::Other(format!(
                    "Couldn't sign in to the `{}` account: {e}",
                    label(target.as_deref())
                )));
            }
        }

        // A relaunch consumed the token; on any other way out it must not be
        // left for a launch under the old stamp.
        let switched = self.switch_locked(ctx, agent_id, account).await;
        self.discard_prefetch(agent_id);
        let (from, to, relaunched) = switched?;
        tracing::info!(
            agent_id,
            from = label(from.as_deref()),
            to = label(to.as_deref()),
            relaunched,
            "switched the agent's provider account"
        );
        emit_workspace_changed(ctx.sink.as_ref());
        self.agent_record(agent_id)
            .ok_or_else(|| Error::AgentNotFound(agent_id.to_string()))
    }

    /// The switch under the lifecycle lock: the record re-read and checked
    /// again, the restamp, and the relaunch or its rollback. Returns the old
    /// stamp, the new one, and whether a process was relaunched.
    async fn switch_locked(
        self: &Arc<Self>,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        account: &str,
    ) -> Result<(Option<String>, Option<String>, bool)> {
        let _lifecycle_guard = self.agent_lifecycle.lock().await;
        let record = self.workspace.agent(agent_id)?;
        let target = target_stamp(&record, account)?;
        if self.is_busy(agent_id) {
            return Err(Error::Other(BUSY_MSG.into()));
        }

        self.workspace
            .update_agent_account(agent_id, target.as_deref())?;
        let rejection = self.take_rejection(agent_id);
        let live = self.agents.lock().contains_key(agent_id);
        if !live {
            self.rest_past_error(ctx, agent_id, &record);
            return Ok((record.account, target, false));
        }

        let refusal = match self.try_relaunch_locked(ctx, agent_id).await {
            Ok(Relaunch::Restarted) => return Ok((record.account, target, true)),
            Ok(Relaunch::Busy) => Error::Other(BUSY_MSG.into()),
            Err(e) => Error::Other(format!(
                "Couldn't start the agent under the `{}` account, so it stays on `{}`: {e}",
                label(target.as_deref()),
                label(record.account.as_deref()),
            )),
        };
        if let Err(undo) = self
            .workspace
            .update_agent_account(agent_id, record.account.as_deref())
        {
            tracing::warn!(agent_id, error = %undo, "restoring the account stamp failed");
        }
        self.restore_rejection(agent_id, rejection);
        emit_workspace_changed(ctx.sink.as_ref());
        Err(refusal)
    }

    /// Drop the failure a session with no process rests in, once what caused
    /// it is gone: a restamp (the failure was the old account's) or a sign-in
    /// (the failure was the login's). The next launch is the judge from here.
    /// No process, so no transition: the agent just rests as its record says.
    fn rest_past_error(&self, ctx: &Arc<EngineCtx>, agent_id: &str, record: &AgentRecord) {
        if self.effective_status(agent_id, record) != AgentStatus::Error {
            return;
        }
        if let Err(e) = self.workspace.clear_agent_error(agent_id) {
            tracing::warn!(agent_id, error = %e, "clearing the old account's error failed");
        }
        self.statuses.lock().remove(agent_id);
        let rested = self
            .workspace
            .agent(agent_id)
            .map_or(AgentStatus::Idle, |r| r.status);
        emit_status(
            ctx.sink.as_ref(),
            agent_id,
            rested,
            None,
            self.turn_since(agent_id),
        );
    }

    /// Move every live agent of `provider` onto `target` (`None` for the
    /// default), the account Settings just made active: the selection names
    /// the account every agent runs under, not only new ones. Each agent is
    /// restamped at once, so the header and the usage attribution follow the
    /// selection immediately; one with a live process is relaunched on its
    /// own session the way a binary swap or a model change is
    /// (`respawn_agent_preserving_session`): now when it is idle, at the next
    /// turn end when it is mid-turn (the turn in flight finishes on the token
    /// it has). Codex rebuilds its per-turn handle the same way, so its next
    /// turn copies the new account's login. Rested sessions take the stamp
    /// and drop an error the old account left. Agents already on `target`
    /// (one switched there by hand) are left alone. The caller holds the
    /// provider's account lock, so the target is still the signed-in account
    /// it checked. Returns how many agents moved.
    pub async fn follow_active_account(
        self: &Arc<Self>,
        ctx: &Arc<EngineCtx>,
        provider: &str,
        target: Option<&str>,
    ) -> Result<usize> {
        let target = managed(target);
        let mut moved = 0;
        for (agent_id, stamp) in self.workspace.agents_on_provider(provider)? {
            if managed(stamp.as_deref()) == target {
                continue;
            }
            let record = match self.workspace.agent(&agent_id) {
                Ok(record) => record,
                Err(_) => continue,
            };
            if let Err(e) = self.workspace.update_agent_account(&agent_id, target) {
                tracing::warn!(agent_id, error = %e, "restamping the agent onto the active account failed");
                continue;
            }
            moved += 1;
            // The old account's rejected-token mark and spent retry were its
            // own, and a token resolved for it must not sign in this launch.
            self.take_rejection(&agent_id);
            self.discard_prefetch(&agent_id);
            if self.agents.lock().contains_key(&agent_id) {
                // The process runs on the old login until the relaunch; a
                // limit its turn hits meanwhile is the old account's
                // (`observe_limit`).
                self.mark_moved(&agent_id);
                self.respawn_pending.lock().insert(agent_id.clone());
                let sup = self.clone();
                let ctx = ctx.clone();
                crate::host::spawn(async move {
                    // Fire-and-forget: a failed restart is logged and set on
                    // the agent's status inside the call.
                    let _ = sup.respawn_agent_preserving_session(&ctx, &agent_id).await;
                });
            } else {
                self.rest_past_error(ctx, &agent_id, &record);
            }
        }
        if moved > 0 {
            tracing::info!(
                provider,
                to = label(target),
                moved,
                "moved the provider's agents onto the active account"
            );
            emit_workspace_changed(ctx.sink.as_ref());
        }
        Ok(moved)
    }

    /// A sign-in flow for `account` of `provider` (`None` or the default id
    /// for the default account) has ended; `completed` when it ended cleanly.
    /// If the account now has a login, let every workspace resting on its
    /// refused login carry on.
    ///
    /// What the flow's ending says is not what decides: a CLI can store the
    /// login and fail a later step, and a user can close the flow once the
    /// browser is done. So an account provider's login is probed, and a
    /// workspace is moved when the probe reads signed in, or reads nothing
    /// either way after a flow that completed. A provider whose login can't
    /// be probed per account goes by the flow alone.
    ///
    /// Each workspace resting on that sign-in (`rests_on_sign_in`) then
    /// carries on. One with no process and nothing held drops the failure
    /// and rests, for its next message to start. Any other is revived
    /// (`revive_and_flush`): one holding a message is launched and handed it,
    /// and one whose process is still up on the refused login is relaunched
    /// on the new one (`revive`). The turn a login gave up on mid-session is
    /// such a held message (`report_login_failure`), whether its process is
    /// still up, has exited since, or belonged to an earlier run of the app.
    /// A message the user stopped stays held through all of it.
    ///
    /// Left alone: a workspace resting in any other failure or on another
    /// account, and a workflow run's step agent, whose retries are its
    /// scheduler's. One still launching is left to its launch, which reads
    /// the login again because of this sign-in (`note_sign_in`). Returns how
    /// many workspaces carried on.
    pub async fn sign_in_ended(
        self: &Arc<Self>,
        ctx: &Arc<EngineCtx>,
        provider: &str,
        account: Option<&str>,
        completed: bool,
    ) -> Result<usize> {
        let target = managed(account);
        let signed_in = if accounts::supports_accounts(provider) {
            let (p, probed) = (provider.to_string(), label(target).to_string());
            let (status, _) =
                tokio::task::spawn_blocking(move || accounts::probe_account(&p, &probed))
                    .await
                    .map_err(|e| Error::Other(format!("account probe failed: {e}")))??;
            match status {
                AuthStatus::SignedIn => true,
                AuthStatus::SignedOut => false,
                _ => completed,
            }
        } else {
            completed
        };
        if !signed_in {
            return Ok(0);
        }
        self.note_sign_in(provider, target);
        let mut resumed = 0;
        for (agent_id, stamp) in self.workspace.agents_on_provider(provider)? {
            if managed(stamp.as_deref()) != target {
                continue;
            }
            let Ok(record) = self.workspace.agent(&agent_id) else {
                continue;
            };
            if record.owner_run_id.is_some() || !self.rests_on_sign_in(&agent_id, &record) {
                continue;
            }
            resumed += 1;
            let at_rest = !self.agents.lock().contains_key(&agent_id);
            if at_rest && self.message_queue.lock().is_empty(&agent_id) {
                self.rest_past_error(ctx, &agent_id, &record);
            } else {
                self.clone().revive_and_flush(ctx, &agent_id);
            }
        }
        if resumed > 0 {
            tracing::info!(
                provider,
                account = label(target),
                resumed,
                "resumed the workspaces that waited on the account's sign-in"
            );
        }
        Ok(resumed)
    }

    /// Whether `agent_id` rests in a failure only a sign-in ends
    /// (`turn_error::AUTH`), with or without a process: a launch refused for
    /// its login leaves none, a login the API refused mid-session leaves its
    /// process up (`report_login_failure`).
    pub(super) fn rests_on_sign_in(&self, agent_id: &str, record: &AgentRecord) -> bool {
        let status = self.effective_status(agent_id, record);
        super::turn_error::error_kind(&status, record.last_error.as_deref())
            == Some(super::turn_error::AUTH)
    }
}

#[cfg(test)]
mod tests;
