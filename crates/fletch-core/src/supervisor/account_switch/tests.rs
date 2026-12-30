use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::agent::Agent;
use crate::host::sink::RecordingSink;
use crate::supervisor::login_refresh::LoginVerdict;
use crate::supervisor::tests::{
    committed_repo, handed, record_in_checkouts, record_with_status, scripted_process,
    test_supervisor,
};
use crate::workspace::AgentStatus;

const AGENT: &str = "yosemite";

/// Run `test` with the accounts root at a fresh tempdir, on its own runtime:
/// the root is process-wide, so its lock has to be held across the awaits.
fn in_root<F, Fut>(test: F)
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: Future<Output = ()>,
{
    accounts::with_test_root(|root| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test(root.to_path_buf()));
    });
}

fn far_future_ms() -> i64 {
    crate::agent::host_login::now_ms() + 7 * 24 * 3_600_000
}

/// A managed claude account holding a file login that needs no refresh.
fn signed_in(root: &Path, id: &str) {
    let dir = signed_out(root, id);
    let blob = serde_json::json!({
        "claudeAiOauth": {
            "accessToken": format!("sk-ant-oat01-test-{id}"),
            "refreshToken": format!("sk-ant-ort01-test-{id}"),
            "expiresAt": far_future_ms(),
        }
    });
    std::fs::write(dir.join(".credentials.json"), blob.to_string()).unwrap();
}

fn signed_out(root: &Path, id: &str) -> PathBuf {
    let dir = root.join("claude").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A resting claude agent (no process) stamped with `account`, in a fresh
/// checkout under `dir`. It has no session to resume, so a relaunch of it
/// fails at once rather than launching anything.
async fn agent_on(dir: &Path, account: Option<&str>) -> Arc<Supervisor> {
    let checkout = committed_repo(dir, "repo").await;
    let sup = Arc::new(test_supervisor());
    let mut record = record_in_checkouts(&sup, AGENT, std::slice::from_ref(&checkout));
    record.account = account.map(str::to_string);
    record.session_id = None;
    sup.workspace.add_agent(&mut record).unwrap();
    sup
}

fn live_process(sup: &Supervisor, dir: &Path) {
    sup.agents
        .lock()
        .insert(AGENT.to_string(), Arc::new(Agent::idle_process(dir, None)));
}

/// A live process launched on a host token, so a 401 result reaches the
/// login retry (`observe_login`).
fn live_process_with_login(sup: &Supervisor, dir: &Path) {
    sup.agents.lock().insert(
        AGENT.to_string(),
        Arc::new(Agent::idle_process(dir, Some(far_future_ms()))),
    );
}

fn rejected_result() -> serde_json::Value {
    serde_json::json!({
        "type": "result",
        "is_error": true,
        "api_error_status": 401,
        "result": "Failed to authenticate. API Error: 401",
    })
}

fn stamp(sup: &Supervisor) -> Option<String> {
    sup.workspace.agent(AGENT).unwrap().account
}

fn event_names(sink: &RecordingSink) -> Vec<String> {
    sink.events().into_iter().map(|(name, _)| name).collect()
}

fn refusal(record: &AgentRecord, requested: &str) -> String {
    target_stamp(record, requested).unwrap_err().to_string()
}

#[test]
fn a_provider_without_accounts_is_refused() {
    in_root(|_| async {
        let mut record = record_with_status(AGENT, AgentStatus::Idle);
        record.provider = "opencode".into();
        assert!(refusal(&record, "work").contains("no accounts"));
    });
}

/// A codex login that needs no refresh: an access token whose `exp` is a week
/// out, distinct per account.
fn codex_signed_in(root: &Path, id: &str) -> PathBuf {
    use base64::Engine as _;
    let dir = root.join("codex").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let enc = |v: serde_json::Value| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string().as_bytes())
    };
    let exp = chrono::Utc::now().timestamp() + 7 * 24 * 3600;
    let access = format!(
        "{}.{}.sig-{id}",
        enc(serde_json::json!({"alg": "RS256"})),
        enc(serde_json::json!({"iat": exp - 10 * 24 * 3600, "exp": exp, "acct": id}))
    );
    let login = serde_json::json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {"id_token": "id", "access_token": access,
                   "refresh_token": format!("rt.{id}"), "account_id": id},
        "last_refresh": "2026-10-01T00:00:00Z"
    });
    std::fs::write(dir.join("auth.json"), login.to_string()).unwrap();
    dir
}

/// Codex no longer runs in its account's directory (its sessions live in the
/// agent's own overlay), so the switch takes it like claude.
#[test]
fn a_codex_workspace_is_no_longer_refused() {
    in_root(|root| async move {
        codex_signed_in(&root, "work");
        let mut record = record_with_status(AGENT, AgentStatus::Idle);
        record.provider = "codex".into();
        assert_eq!(
            target_stamp(&record, "work").unwrap().as_deref(),
            Some("work")
        );
    });
}

#[test]
fn a_resting_codex_session_is_restamped_onto_the_signed_in_account() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        codex_signed_in(&root, "work");
        codex_signed_in(&root, "home");
        let checkout = committed_repo(td.path(), "repo").await;
        let sup = Arc::new(test_supervisor());
        let mut record = record_in_checkouts(&sup, AGENT, std::slice::from_ref(&checkout));
        record.provider = "codex".into();
        record.account = Some("work".into());
        record.session_id = None;
        sup.workspace.add_agent(&mut record).unwrap();
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let record = sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert_eq!(record.account.as_deref(), Some("home"));
        assert!(sup.agents.lock().is_empty());
    });
}

#[test]
fn the_current_account_is_refused_whichever_way_the_default_is_spelled() {
    in_root(|root| async move {
        signed_in(&root, "work");
        let mut record = record_with_status(AGENT, AgentStatus::Idle);
        for stamp in [None, Some(""), Some("default")] {
            record.account = stamp.map(str::to_string);
            for requested in ["", "default", " default "] {
                assert!(refusal(&record, requested).contains("already runs under the `default`"));
            }
        }
        record.account = Some("work".into());
        assert!(refusal(&record, "work").contains("already runs under the `work`"));
    });
}

#[test]
fn a_managed_id_with_no_directory_is_refused() {
    in_root(|_| async {
        let record = record_with_status(AGENT, AgentStatus::Idle);
        assert!(refusal(&record, "gone").contains("No claude account named `gone`"));
    });
}

#[test]
fn an_id_that_is_not_an_account_name_is_refused() {
    in_root(|_| async {
        let record = record_with_status(AGENT, AgentStatus::Idle);
        assert!(refusal(&record, "../etc").contains("lowercase letters"));
    });
}

#[test]
fn a_signed_out_target_is_refused_and_the_stamp_kept() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_out(&root, "work");
        let sup = agent_on(td.path(), None).await;
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let why = sup
            .switch_account(&ctx, AGENT, "work")
            .await
            .unwrap_err()
            .to_string();

        assert!(why.contains("`work` account isn't signed in"), "{why}");
        assert_eq!(stamp(&sup), None);
    });
}

#[test]
fn a_switch_mid_turn_is_refused_and_the_stamp_kept() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        for busy in [AgentStatus::Running, AgentStatus::Spawning] {
            sup.statuses.lock().insert(AGENT.into(), busy);

            let why = sup
                .switch_account(&ctx, AGENT, "home")
                .await
                .unwrap_err()
                .to_string();

            assert_eq!(why, BUSY_MSG);
            assert_eq!(stamp(&sup).as_deref(), Some("work"));
        }
    });
}

#[test]
fn an_archived_agent_is_refused() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), None).await;
        sup.workspace.begin_archive(AGENT).unwrap();
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let why = sup.switch_account(&ctx, AGENT, "home").await.unwrap_err();

        assert!(why.to_string().contains("archived"), "{why}");
    });
}

#[test]
fn a_resting_session_is_restamped_without_a_relaunch() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        let (ctx, sink, _dir) = crate::host::ctx::test_ctx();

        let record = sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert_eq!(record.account.as_deref(), Some("home"));
        assert_eq!(stamp(&sup).as_deref(), Some("home"));
        assert!(sup.agents.lock().is_empty());
        assert_eq!(event_names(&sink), vec!["workspace:changed".to_string()]);
    });
}

#[test]
fn a_switch_to_the_default_targets_no_stamp() {
    in_root(|_| async {
        let mut record = record_with_status(AGENT, AgentStatus::Idle);
        record.account = Some("work".into());
        for requested in ["default", ""] {
            assert_eq!(target_stamp(&record, requested).unwrap(), None);
        }
    });
}

#[test]
fn an_errored_session_is_switchable() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        sup.statuses.lock().insert(AGENT.into(), AgentStatus::Error);
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let record = sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert_eq!(record.account.as_deref(), Some("home"));
    });
}

/// The error belonged to the old account; the switched session rests idle
/// until its next launch says otherwise.
#[test]
fn an_errored_session_switched_at_rest_drops_the_old_error() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        sup.set_status(
            &ctx,
            AGENT,
            AgentStatus::Error,
            Some("sign in again".into()),
        );

        let record = sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert_eq!(record.status, AgentStatus::Idle);
        assert!(
            !sup.statuses.lock().contains_key(AGENT),
            "no live status for a resting agent"
        );
        assert_ne!(
            sup.workspace.agent(AGENT).unwrap().status,
            AgentStatus::Error
        );
    });
}

/// A `default` spelled out on the record is the default: a switch off it
/// and the way back both resolve like an absent stamp.
#[test]
fn a_spelled_out_default_stamp_switches_to_a_managed_account_and_back() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some(accounts::DEFAULT_ACCOUNT)).await;
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let record = sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert_eq!(record.account.as_deref(), Some("home"));
        // The way back would probe this machine's own login, so only the
        // stamp it writes is checked.
        assert_eq!(
            target_stamp(&record, accounts::DEFAULT_ACCOUNT).unwrap(),
            None
        );
    });
}

#[test]
fn a_relaunch_that_fails_to_start_has_already_stopped_the_old_process() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process(&sup, td.path());
        let (ctx, sink, _dir) = crate::host::ctx::test_ctx();

        // The agent has no session to resume, so the start fails; the
        // teardown and `Spawning` before it are what is under test.
        let _ = sup.switch_account(&ctx, AGENT, "home").await;

        assert!(!sup.agents.lock().contains_key(AGENT));
        assert!(sink
            .events()
            .iter()
            .any(|(name, payload)| name == "agent:status" && payload["status"] == "spawning"));
    });
}

#[test]
fn a_failed_relaunch_puts_the_old_stamp_back_and_says_why() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process(&sup, td.path());
        let (ctx, sink, _dir) = crate::host::ctx::test_ctx();

        let why = sup
            .switch_account(&ctx, AGENT, "home")
            .await
            .unwrap_err()
            .to_string();

        assert!(
            why.contains("under the `home` account, so it stays on `work`"),
            "{why}"
        );
        assert_eq!(stamp(&sup).as_deref(), Some("work"));
        assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Error));
        assert!(!sup.agents.lock().contains_key(AGENT));
        assert!(event_names(&sink).contains(&"workspace:changed".to_string()));
    });
}

#[test]
fn a_failed_relaunch_restores_the_old_accounts_rejected_token() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process(&sup, td.path());
        sup.logins.lock().rejected.insert(AGENT.into(), 42);
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        assert!(sup.switch_account(&ctx, AGENT, "home").await.is_err());

        assert_eq!(sup.logins.lock().rejected.get(AGENT), Some(&42));
    });
}

/// The old account had spent its one retry; the agent stays on it after a
/// failed switch, so the next 401 still gives up.
#[test]
fn a_failed_relaunch_keeps_the_old_accounts_spent_retry() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process_with_login(&sup, td.path());
        assert_eq!(
            sup.observe_login(AGENT, &rejected_result()),
            LoginVerdict::Retrying
        );
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        assert!(sup.switch_account(&ctx, AGENT, "home").await.is_err());

        live_process_with_login(&sup, td.path());
        assert_eq!(
            sup.observe_login(AGENT, &rejected_result()),
            LoginVerdict::GaveUp
        );
    });
}

/// A 401 spent the old account's one retry; the new account's first 401
/// gets a retry of its own.
#[test]
fn a_switch_gives_the_new_account_its_own_login_retry() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process_with_login(&sup, td.path());
        assert_eq!(
            sup.observe_login(AGENT, &rejected_result()),
            LoginVerdict::Retrying
        );
        // The process went away after the turn, so the switch is at rest.
        sup.agents.lock().remove(AGENT);
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        live_process_with_login(&sup, td.path());
        assert_eq!(
            sup.observe_login(AGENT, &rejected_result()),
            LoginVerdict::Retrying
        );
    });
}

/// The target's token is resolved before the lifecycle lock; a refusal under
/// it must not leave that token for the old account's next launch.
#[test]
fn a_switch_refused_under_the_lock_drops_the_target_token() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        live_process(&sup, td.path());
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        let held = sup.agent_lifecycle.lock().await;
        let switching = {
            let (sup, ctx) = (sup.clone(), ctx.clone());
            tokio::spawn(async move { sup.switch_account(&ctx, AGENT, "home").await })
        };
        while !sup.logins.lock().prefetched.contains_key(AGENT) {
            tokio::task::yield_now().await;
        }
        sup.statuses
            .lock()
            .insert(AGENT.into(), AgentStatus::Running);
        drop(held);

        let why = switching.await.unwrap().unwrap_err().to_string();

        assert_eq!(why, BUSY_MSG);
        assert!(!sup.logins.lock().prefetched.contains_key(AGENT));
        assert_eq!(stamp(&sup).as_deref(), Some("work"));
        assert!(sup.agents.lock().contains_key(AGENT));
    });
}

#[test]
fn a_switch_forgets_the_old_accounts_rejected_token() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        sup.logins.lock().rejected.insert(AGENT.into(), 42);
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();

        sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert!(!sup.logins.lock().rejected.contains_key(AGENT));
    });
}

/// A send that arrives while the switch holds the agent waits for it, so it
/// routes against the new stamp: the restamp's `workspace:changed` comes
/// before the send's `turn:sent`.
#[test]
fn a_send_during_a_switch_routes_after_the_restamp() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let sup = agent_on(td.path(), Some("work")).await;
        let (ctx, sink, _dir) = crate::host::ctx::test_ctx();

        let held = sup.agent_lifecycle.lock().await;
        let switching = {
            let (sup, ctx) = (sup.clone(), ctx.clone());
            tokio::spawn(async move { sup.switch_account(&ctx, AGENT, "home").await })
        };
        let switch_holds_delivery = || {
            sup.delivery_locks
                .lock()
                .get(AGENT)
                .is_some_and(|lock| lock.try_lock().is_err())
        };
        while !switch_holds_delivery() {
            tokio::task::yield_now().await;
        }
        let sending = {
            let (sup, ctx) = (sup.clone(), ctx.clone());
            tokio::spawn(async move {
                sup.send_user_message(&ctx, AGENT, "t-1", "go on", &[])
                    .await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            event_names(&sink).is_empty(),
            "the send ran ahead of the switch"
        );
        drop(held);

        switching.await.unwrap().unwrap();
        let _ = sending.await.unwrap();

        let names = event_names(&sink);
        let restamped = names.iter().position(|n| n == "workspace:changed").unwrap();
        let sent = names.iter().position(|n| n == "turn:sent").unwrap();
        assert!(restamped < sent, "{names:?}");
    });
}

/// The removal gate reads the stamp, so the account an agent was switched off
/// is free to remove and the one it was switched onto is held.
#[test]
fn a_switch_moves_the_removal_gate_with_the_agent() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "work");
        signed_in(&root, "home");
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        let sup = Arc::new(Supervisor::new(Arc::new(
            crate::workspace::WorkspaceManager::new(ctx.db.clone()),
        )));
        let checkout = committed_repo(td.path(), "repo").await;
        let mut record = record_in_checkouts(&sup, AGENT, std::slice::from_ref(&checkout));
        record.account = Some("work".into());
        sup.workspace.add_agent(&mut record).unwrap();
        let removable =
            |id: &str| crate::commands::ensure_account_removable(&ctx, "claude", id).is_ok();
        assert!(!removable("work"));

        sup.switch_account(&ctx, AGENT, "home").await.unwrap();

        assert!(removable("work"));
        assert!(!removable("home"));
    });
}

/// A supervisor over the ctx's own database, so the accounts commands see the
/// agents the switch restamps; `AGENT` is stamped `work`.
async fn shared_db_agent(dir: &Path) -> (Arc<Supervisor>, Arc<EngineCtx>, tempfile::TempDir) {
    let (ctx, _sink, db_dir) = crate::host::ctx::test_ctx();
    let sup = Arc::new(Supervisor::new(Arc::new(
        crate::workspace::WorkspaceManager::new(ctx.db.clone()),
    )));
    let checkout = committed_repo(dir, "repo").await;
    let mut record = record_in_checkouts(&sup, AGENT, std::slice::from_ref(&checkout));
    record.account = Some("work".into());
    sup.workspace.add_agent(&mut record).unwrap();
    (sup, ctx, db_dir)
}

/// Start a switch to `to` and return once it holds the provider's account
/// lock, parked on the lifecycle lock `held` keeps.
async fn parked_switch(
    sup: &Arc<Supervisor>,
    ctx: &Arc<EngineCtx>,
    to: &'static str,
) -> tokio::task::JoinHandle<Result<AgentRecord>> {
    let switching = {
        let (sup, ctx) = (sup.clone(), ctx.clone());
        tokio::spawn(async move { sup.switch_account(&ctx, AGENT, to).await })
    };
    while !sup
        .delivery_locks
        .lock()
        .get(AGENT)
        .is_some_and(|lock| lock.try_lock().is_err())
    {
        tokio::task::yield_now().await;
    }
    assert!(ctx.account_locks.is_held("claude"));
    switching
}

/// The target is checked before it is stamped; a removal can't slip between
/// the two. It waits for the switch, then sees the new stamp and refuses.
#[test]
fn a_removal_during_a_switch_waits_and_then_refuses_the_new_stamp() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;

        let held = sup.agent_lifecycle.lock().await;
        let switching = parked_switch(&sup, &ctx, "home").await;
        let removing = {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                crate::commands::remove_provider_account_impl(&ctx, "claude", "home").await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!removing.is_finished(), "the removal ran inside the switch");
        drop(held);

        switching.await.unwrap().unwrap();
        let why = removing.await.unwrap().unwrap_err().to_string();

        assert!(why.contains("still run under this account"), "{why}");
        assert!(root.join("claude").join("home").is_dir());
        assert_eq!(stamp(&sup).as_deref(), Some("home"));
    });
}

/// A sign-out of the target waits for a switch that already checked its
/// login. Aborted before it runs, so no CLI logout is started here.
#[test]
fn a_sign_out_during_a_switch_waits_for_it() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;

        let held = sup.agent_lifecycle.lock().await;
        let switching = parked_switch(&sup, &ctx, "home").await;
        let signing_out = {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                crate::commands::sign_out_provider_account_impl(&ctx, "claude", "home").await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert!(
            !signing_out.is_finished(),
            "the sign-out ran inside the switch"
        );
        signing_out.abort();
        drop(held);
        switching.await.unwrap().unwrap();
        assert_eq!(stamp(&sup).as_deref(), Some("home"));
    });
}

/// Defence behind the lock: the re-check under the lifecycle lock still
/// refuses a target whose directory is gone.
#[test]
fn a_target_removed_before_the_restamp_is_refused() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        // Live, so the switch fetches the target's token after its probe:
        // that token being kept is the sign the probe has passed.
        live_process(&sup, td.path());

        let held = sup.agent_lifecycle.lock().await;
        let switching = parked_switch(&sup, &ctx, "home").await;
        while !sup.logins.lock().prefetched.contains_key(AGENT) {
            tokio::task::yield_now().await;
        }
        std::fs::remove_dir_all(root.join("claude").join("home")).unwrap();
        drop(held);

        let why = switching.await.unwrap().unwrap_err().to_string();

        assert!(why.contains("No claude account named `home`"), "{why}");
        assert_eq!(stamp(&sup).as_deref(), Some("work"));
    });
}

// --- the active account moves the whole fleet ---

/// A second resting agent `id` of `provider` stamped `account`, in its own
/// checkout under `dir`, in the shared-db supervisor.
async fn add_agent(sup: &Supervisor, dir: &Path, id: &str, provider: &str, account: Option<&str>) {
    let checkout = committed_repo(dir, id).await;
    let mut record = record_in_checkouts(sup, id, std::slice::from_ref(&checkout));
    record.provider = provider.into();
    record.account = account.map(str::to_string);
    sup.workspace.add_agent(&mut record).unwrap();
}

fn stamp_of(sup: &Supervisor, id: &str) -> Option<String> {
    sup.workspace.agent(id).unwrap().account
}

#[test]
fn the_active_account_restamps_every_resting_agent_of_the_provider() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        add_agent(&sup, td.path(), "denali", "claude", None).await;
        add_agent(&sup, td.path(), "rainier", "claude", Some("home")).await;
        add_agent(&sup, td.path(), "shasta", "codex", Some("work")).await;

        let moved = sup
            .follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();

        assert_eq!(moved, 2);
        assert_eq!(stamp(&sup).as_deref(), Some("home"));
        assert_eq!(stamp_of(&sup, "denali").as_deref(), Some("home"));
        assert_eq!(stamp_of(&sup, "rainier").as_deref(), Some("home"));
        assert_eq!(
            stamp_of(&sup, "shasta").as_deref(),
            Some("work"),
            "another provider's agents stay"
        );
        assert!(
            sup.agents.lock().is_empty(),
            "resting agents launch nothing"
        );
    });
}

#[test]
fn the_active_account_emits_one_workspace_change_and_none_when_nothing_moves() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (ctx, sink, _db) = crate::host::ctx::test_ctx();
        let sup = Arc::new(Supervisor::new(Arc::new(
            crate::workspace::WorkspaceManager::new(ctx.db.clone()),
        )));
        add_agent(&sup, td.path(), AGENT, "claude", Some("work")).await;

        sup.follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();
        assert_eq!(event_names(&sink), vec!["workspace:changed".to_string()]);

        let moved = sup
            .follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();
        assert_eq!(moved, 0);
        assert_eq!(event_names(&sink).len(), 1);
    });
}

#[test]
fn the_active_account_skips_archived_agents() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        sup.workspace.begin_archive(AGENT).unwrap();

        let moved = sup
            .follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();

        assert_eq!(moved, 0);
        assert_eq!(stamp(&sup).as_deref(), Some("work"));
    });
}

/// The turn in flight finishes on the token it has; the respawn the turn
/// end drains relaunches the agent under the new stamp.
#[test]
fn a_busy_agent_is_restamped_and_flagged_for_the_turn_end_respawn() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        live_process(&sup, td.path());
        sup.statuses
            .lock()
            .insert(AGENT.into(), AgentStatus::Running);
        sup.logins.lock().rejected.insert(AGENT.into(), 42);

        sup.follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();
        // The deferred respawn re-flags itself once it finds the agent busy.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert_eq!(stamp(&sup).as_deref(), Some("home"));
        assert!(sup.respawn_pending.lock().contains(AGENT));
        assert!(
            sup.agents.lock().contains_key(AGENT),
            "mid-turn, nothing stopped"
        );
        assert!(!sup.logins.lock().rejected.contains_key(AGENT));
    });
}

#[test]
fn an_errored_resting_agent_is_rested_on_the_active_account() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        sup.set_status(&ctx, AGENT, AgentStatus::Error, Some("limit".into()));

        sup.follow_active_account(&ctx, "claude", Some("home"))
            .await
            .unwrap();

        assert_eq!(stamp(&sup).as_deref(), Some("home"));
        assert_ne!(sup.status_of(AGENT), Some(AgentStatus::Error));
        assert_ne!(
            sup.workspace.agent(AGENT).unwrap().status,
            AgentStatus::Error
        );
    });
}

#[test]
fn selecting_an_account_in_settings_moves_the_fleet_onto_it() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;

        crate::commands::set_active_provider_account_impl(&sup, &ctx, "claude", Some("home"))
            .await
            .unwrap();

        assert_eq!(
            crate::database::get_setting(&ctx.db.lock(), &accounts::active_setting_key("claude"))
                .as_deref(),
            Some("home")
        );
        assert_eq!(stamp(&sup).as_deref(), Some("home"));
    });
}

/// The whole fleet would launch on a login the account doesn't have.
#[test]
fn selecting_a_signed_out_account_in_settings_is_refused() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_out(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;

        let why =
            crate::commands::set_active_provider_account_impl(&sup, &ctx, "claude", Some("home"))
                .await
                .unwrap_err()
                .to_string();

        assert!(why.contains("`home` account isn't signed in"), "{why}");
        assert_eq!(
            crate::database::get_setting(&ctx.db.lock(), &accounts::active_setting_key("claude")),
            None
        );
        assert_eq!(stamp(&sup).as_deref(), Some("work"));
    });
}

/// A spawn that picks a signed-in account is stamped with it. (The default's
/// probe reads this machine's own login, so it isn't asserted here.)
#[test]
fn a_spawn_picks_a_signed_in_account() {
    in_root(|root| async move {
        signed_in(&root, "home");
        assert_eq!(
            chosen_account("claude", " home ").unwrap().as_deref(),
            Some("home")
        );
    });
}

#[test]
fn a_spawn_picking_a_missing_account_is_refused() {
    in_root(|_| async move {
        let missing = chosen_account("claude", "work").unwrap_err().to_string();
        assert!(
            missing.contains("No claude account named `work`"),
            "{missing}"
        );
        let none = chosen_account("cursor", "home").unwrap_err().to_string();
        assert!(none.contains("no accounts"), "{none}");
    });
}

/// A signed-out pick is stamped like the active account would be: the
/// workspace is made and its launch asks for the sign-in.
#[test]
fn a_spawn_picking_a_signed_out_account_is_stamped_with_it() {
    in_root(|root| async move {
        signed_out(&root, "home");
        assert_eq!(
            chosen_account("claude", "home").unwrap().as_deref(),
            Some("home")
        );
    });
}

#[cfg(target_os = "macos")]
mod launched;

/// A launch refused because its login is gone, as it is stored on the agent.
fn owed() -> String {
    Error::from(crate::agent::host_login::claude::LoginError::Revoked).to_string()
}

const HELD: &str = "held for the sign-in";

/// Give the managed account `id` of `provider` a login, as its sign-in would.
fn sign_in(root: &Path, provider: &str, id: &str) {
    match provider {
        "codex" => {
            let dir = root.join("codex").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let auth = serde_json::json!({
                "OPENAI_API_KEY": null,
                "tokens": {"access_token": "x", "refresh_token": "y"},
                "auth_mode": "chatgpt",
            });
            std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
        }
        _ => signed_in(root, id),
    }
}

/// A resting agent of `provider` whose every launch is taken by a scripted
/// process, with the file that process appends what it is handed to: a launch
/// goes all the way through, login gate included. On the `work` account when
/// the provider has accounts.
async fn launchable(
    dir: &Path,
    provider: &str,
) -> (Arc<Supervisor>, Arc<EngineCtx>, tempfile::TempDir, PathBuf) {
    let (sup, ctx, _sink, db_dir, log) = launchable_heard(dir, provider).await;
    (sup, ctx, db_dir, log)
}

/// [`launchable`], with the sink its events go to.
async fn launchable_heard(
    dir: &Path,
    provider: &str,
) -> (
    Arc<Supervisor>,
    Arc<EngineCtx>,
    Arc<RecordingSink>,
    tempfile::TempDir,
    PathBuf,
) {
    let (ctx, sink, db_dir) = crate::host::ctx::test_ctx();
    let (sup, log) = supervisor_over(&ctx, dir);
    let checkout = committed_repo(dir, "repo").await;
    let mut record = record_in_checkouts(&sup, AGENT, std::slice::from_ref(&checkout));
    record.provider = provider.into();
    record.account = accounts::supports_accounts(provider).then(|| "work".into());
    sup.workspace.add_agent(&mut record).unwrap();
    (sup, ctx, sink, db_dir, log)
}

/// A supervisor over `ctx`'s database, as a boot makes it: the messages
/// stored as still to deliver are back in its queue. Every launch of the
/// agent is taken by a scripted process (`launchable`).
fn supervisor_over(ctx: &Arc<EngineCtx>, dir: &Path) -> (Arc<Supervisor>, PathBuf) {
    let sup = Arc::new(Supervisor::new(Arc::new(
        crate::workspace::WorkspaceManager::new(ctx.db.clone()),
    )));
    ctx.set_supervisor(sup.clone());
    sup.rehydrate_pending_messages();
    let log = scripted_process(&sup, AGENT, dir, Some(far_future_ms()));
    (sup, log)
}

/// The app started again over the same database: a new supervisor, with
/// nothing of the old one's memory.
fn restarted(ctx: &Arc<EngineCtx>, dir: &Path) -> (Arc<Supervisor>, Arc<EngineCtx>, PathBuf) {
    let ctx = Arc::new(EngineCtx::new(
        Arc::new(RecordingSink::new()),
        ctx.db.clone(),
        Box::new(|| false),
    ));
    let (sup, log) = supervisor_over(&ctx, dir);
    (sup, ctx, log)
}

async fn wait_for_status(sup: &Supervisor, want: AgentStatus) {
    for _ in 0..300 {
        if sup.status_of(AGENT) == Some(want.clone()) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never {want:?}: {:?}", sup.agent_record(AGENT));
}

/// The turn ids of the messages stored as still to deliver.
fn pending(sup: &Supervisor) -> Vec<String> {
    sup.workspace
        .read_all_pending_messages()
        .unwrap()
        .into_iter()
        .map(|(_, msg)| msg.turn_id)
        .collect()
}

/// Whether the held message has reached a process. (A process is handed its
/// session's opening handshake as it starts, so the file is not empty.)
fn held_was_handed(log: &Path) -> bool {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .contains(HELD)
}

/// Send the first message to a workspace whose account has no login, and
/// leave it as the refused launch does: in `Error`, a sign-in owed, the
/// message held and stored, and no process made.
async fn sent_while_signed_out(
    root: &Path,
    dir: &Path,
    provider: &str,
) -> (Arc<Supervisor>, Arc<EngineCtx>, tempfile::TempDir, PathBuf) {
    std::fs::create_dir_all(root.join(provider).join("work")).unwrap();
    let (sup, ctx, db, log) = launchable(dir, provider).await;

    let held = sup
        .clone()
        .send_user_message(&ctx, AGENT, "t-held", HELD, &[])
        .await
        .unwrap();
    assert!(held, "no process to take it");
    wait_for_status(&sup, AgentStatus::Error).await;

    let record = sup.agent_record(AGENT).unwrap();
    assert_eq!(
        record.error_kind.as_deref(),
        Some("auth"),
        "{:?}",
        record.last_error
    );
    assert!(sup.agents.lock().is_empty(), "no login, no process");
    assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-held"]);
    assert_eq!(pending(&sup), ["t-held"]);
    assert!(!held_was_handed(&log));
    (sup, ctx, db, log)
}

/// The whole path, for either account provider: a first message sent to a
/// workspace whose account has no login is held by the refused launch, and
/// the sign-in launches the workspace and delivers it, once. A recovery that
/// launched nothing would leave the process waiting for a message forever.
async fn a_sign_in_delivers_the_held_message_once(root: PathBuf, provider: &'static str) {
    let td = tempfile::tempdir().unwrap();
    let (sup, ctx, _db, log) = sent_while_signed_out(&root, td.path(), provider).await;

    sign_in(&root, provider, "work");
    let resumed = sup
        .sign_in_ended(&ctx, provider, Some("work"), true)
        .await
        .unwrap();

    assert_eq!(resumed, 1);
    assert_eq!(handed(&log, HELD, 1).await, 1);
    for _ in 0..300 {
        if pending(&sup).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(pending(&sup).is_empty(), "delivered, so no longer stored");
    assert!(sup.message_queue.lock().is_empty(AGENT));
    assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
    assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Running));
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!(handed(&log, HELD, 1).await, 1, "and only once");
}

#[test]
fn a_claude_sign_in_delivers_the_message_its_launch_held() {
    in_root(|root| a_sign_in_delivers_the_held_message_once(root, "claude"));
}

/// A codex account with no credential is refused at the launch too. Launched
/// without one, its first turn would take the message and fail on the CLI's
/// own login error, with nothing left to deliver after the sign-in.
#[test]
fn a_codex_sign_in_delivers_the_message_its_launch_held() {
    in_root(|root| a_sign_in_delivers_the_held_message_once(root, "codex"));
}

/// A message the user stopped stays held through the sign-in: the workspace
/// comes back, and the message waits for the user to send again.
#[test]
fn a_stopped_message_stays_held_through_the_sign_in() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log) = sent_while_signed_out(&root, td.path(), "claude").await;
        sup.clone().stop_agent(ctx.clone(), AGENT).await.unwrap();

        signed_in(&root, "work");
        sup.sign_in_ended(&ctx, "claude", Some("work"), true)
            .await
            .unwrap();
        wait_for_status(&sup, AgentStatus::Idle).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        assert!(!held_was_handed(&log), "the stop holds the message");
        assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-held"]);

        // The user's next message is the resume: both go out, once.
        sup.clone()
            .send_user_message(&ctx, AGENT, "t-next", "and now this", &[])
            .await
            .unwrap();
        assert_eq!(handed(&log, HELD, 1).await, 1);
        assert_eq!(handed(&log, "and now this", 1).await, 1);
    });
}

/// The stop is stored with the message it holds. The app started again
/// before the sign-in still has a stopped message: the sign-in brings the
/// workspace back and sends nothing, and the user's next message releases it.
#[test]
fn a_stopped_message_stays_held_through_a_restart_and_the_sign_in() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, _log) = sent_while_signed_out(&root, td.path(), "claude").await;
        sup.clone().stop_agent(ctx.clone(), AGENT).await.unwrap();
        drop(sup);

        let (sup, ctx, log) = restarted(&ctx, td.path());
        assert!(sup.message_queue.lock().is_parked(AGENT));
        signed_in(&root, "work");
        sup.sign_in_ended(&ctx, "claude", Some("work"), true)
            .await
            .unwrap();
        wait_for_status(&sup, AgentStatus::Idle).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        assert!(!held_was_handed(&log), "the stop holds the message");
        assert_eq!(pending(&sup), ["t-held"]);

        sup.clone()
            .send_user_message(&ctx, AGENT, "t-next", "and now this", &[])
            .await
            .unwrap();
        assert_eq!(handed(&log, HELD, 1).await, 1);
        assert_eq!(handed(&log, "and now this", 1).await, 1);
    });
}

/// The same for a stop made while the sign-in's launch is under way: whoever
/// asked for the launch delivers nothing after it, so the stop is not read a
/// second time and found gone.
#[test]
fn a_stop_during_the_launch_a_sign_in_started_holds_the_message() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log) = sent_while_signed_out(&root, td.path(), "claude").await;
        signed_in(&root, "work");

        // The launch waits on the lifecycle lock held here.
        let parked = sup.agent_lifecycle.lock().await;
        sup.sign_in_ended(&ctx, "claude", Some("work"), true)
            .await
            .unwrap();
        sup.clone().stop_agent(ctx.clone(), AGENT).await.unwrap();
        drop(parked);
        wait_for_status(&sup, AgentStatus::Idle).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        assert!(!held_was_handed(&log), "the stop holds the message");
        assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-held"]);
    });
}

/// One stop holds the message however many recoveries are bringing the
/// session back: Try again beside the sign-in's own. The first launch reads
/// the stop; the recovery behind it finds the process up and the message
/// still the stopped one, not a message nobody owns.
#[test]
fn a_stop_holds_the_message_through_two_recoveries_at_once() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log) = sent_while_signed_out(&root, td.path(), "claude").await;
        signed_in(&root, "work");

        // Both wait on the lifecycle lock held here, Try again first.
        let parked = sup.agent_lifecycle.lock().await;
        let retry = tokio::spawn(sup.clone().resume_agent(ctx.clone(), AGENT));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        sup.sign_in_ended(&ctx, "claude", Some("work"), true)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        sup.clone().stop_agent(ctx.clone(), AGENT).await.unwrap();
        drop(parked);
        retry.await.unwrap().unwrap();
        wait_for_status(&sup, AgentStatus::Idle).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        assert!(!held_was_handed(&log), "the stop holds the message");
        assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-held"]);

        // Sending again is what releases it.
        sup.clone()
            .send_user_message(&ctx, AGENT, "t-next", "and now this", &[])
            .await
            .unwrap();
        assert_eq!(handed(&log, HELD, 1).await, 1);
    });
}

/// A login read ahead of a launch and found gone is not kept for it: the
/// account may be signed in by the time the launch comes (a sign-in started
/// from the draft and finished while the checkout was made), and no later
/// sign-in would come to put it right.
#[test]
fn a_login_refused_ahead_of_a_launch_is_read_again_by_the_launch() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_out(&root, "work");
        let (sup, ctx, _db, _log) = launchable(td.path(), "claude").await;

        let ahead = sup.prefetch_login(AGENT).await.unwrap_err();
        assert!(ahead.owes_sign_in(), "{ahead}");
        assert!(!sup.logins.lock().prefetched.contains_key(AGENT));

        signed_in(&root, "work");
        sup.clone().resume_agent(ctx, AGENT).await.unwrap();

        assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Idle));
        assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
        assert!(sup.agents.lock().contains_key(AGENT));
    });
}

/// A claude session whose login the API refused twice in one turn, left as
/// the give-up leaves it: in `Error`, a sign-in owed, the process (returned)
/// still up on its dead token, and the turn it gave up on held and stored
/// like a message no launch ever took.
async fn gave_up_mid_session(
    root: &Path,
    dir: &Path,
) -> (
    Arc<Supervisor>,
    Arc<EngineCtx>,
    tempfile::TempDir,
    PathBuf,
    Arc<Agent>,
) {
    gave_up_with_a_follow_up(root, dir, None).await
}

const FOLLOW_UP: &str = "and then this";

fn message(turn_id: &str, text: &str) -> crate::message_queue::PendingMsg {
    crate::message_queue::PendingMsg {
        turn_id: turn_id.into(),
        text: text.into(),
        attachments: Vec::new(),
    }
}

/// Where the process `gave_up_mid_session` leaves up appends what it is
/// handed.
fn refused_process_log(dir: &Path) -> PathBuf {
    dir.join("refused-process.log")
}

/// What that process was handed after its session's opening handshake:
/// nothing, for as long as no message reaches the refused login.
fn handed_to_refused_process(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(refused_process_log(dir))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.contains(r#""subtype":"initialize""#))
        .map(str::to_string)
        .collect()
}

/// [`gave_up_mid_session`], with `follow_up` sent while the refused turn
/// ran and so held behind it. The turn's end is played as the stream plays
/// it: the queue is drained for the process once the turn closes, and the
/// refused turn is held again after that. The drain's delivery waits on the
/// delivery lock, held here until both are done, so it runs with the whole
/// queue in front of it.
async fn gave_up_with_a_follow_up(
    root: &Path,
    dir: &Path,
    follow_up: Option<&str>,
) -> (
    Arc<Supervisor>,
    Arc<EngineCtx>,
    tempfile::TempDir,
    PathBuf,
    Arc<Agent>,
) {
    signed_out(root, "work");
    let (sup, ctx, db, log) = launchable(dir, "claude").await;
    let script = format!("cat >> '{}'", refused_process_log(dir).display());
    let original = Arc::new(Agent::over_process(
        Path::new("/bin/sh"),
        &["-c".to_string(), script],
        dir,
        Some(1),
        |_| {},
    ));
    sup.agents.lock().insert(AGENT.into(), original.clone());
    sup.statuses.lock().insert(AGENT.into(), AgentStatus::Idle);
    let turn = message("t-owed", HELD);
    sup.remember_turn(AGENT, &turn);
    assert_eq!(
        sup.observe_login(AGENT, &rejected_result()),
        LoginVerdict::Retrying
    );
    // The retry, played: relaunched and handed the turn again.
    sup.change_queue(AGENT, |queue| {
        queue.drain_coalesced(AGENT);
        queue.delivered(AGENT);
    });
    sup.respawn_pending.lock().remove(AGENT);
    sup.remember_turn(AGENT, &turn);
    let mut held = vec!["t-owed"];
    if let Some(text) = follow_up {
        sup.change_queue(AGENT, |queue| {
            queue.enqueue(AGENT, message("t-follow-up", text))
        });
        held.push("t-follow-up");
    }
    assert_eq!(
        sup.observe_login(AGENT, &rejected_result()),
        LoginVerdict::GaveUp
    );
    let refused = sup.delivered_turn(AGENT);
    let delivering = sup.lock_delivery(AGENT).await;
    crate::supervisor::messaging::drain_message_queue(&sup, &ctx, AGENT);
    sup.report_login_failure(&ctx, AGENT, refused);
    drop(delivering);
    // Long enough for the drain's delivery to have run.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let record = sup.agent_record(AGENT).unwrap();
    assert_eq!(record.status, AgentStatus::Error);
    assert_eq!(record.error_kind.as_deref(), Some("auth"));
    assert_eq!(sup.message_queue.lock().turn_ids(AGENT), held);
    assert_eq!(pending(&sup), held);
    assert_eq!(
        handed_to_refused_process(dir),
        [""; 0],
        "the process on the refused login is handed nothing"
    );
    (sup, ctx, db, log, original)
}

/// The refused turn and the follow-up held behind it reached a process, in
/// the order they were sent, once each.
async fn both_were_handed_in_order(log: &Path) {
    assert_eq!(handed(log, HELD, 1).await, 1);
    assert_eq!(handed(log, FOLLOW_UP, 1).await, 1);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let all = std::fs::read_to_string(log).unwrap();
    assert_eq!(all.matches(HELD).count(), 1, "once");
    assert_eq!(all.matches(FOLLOW_UP).count(), 1, "once");
    assert!(all.find(HELD) < all.find(FOLLOW_UP), "in send order");
}

/// A follow-up was held behind the turn the login gave up on. Neither goes
/// to the process on the refused login, at the turn's end or after; the
/// sign-in's relaunch takes both, the refused turn first. The same when the
/// app was started again in between: the stored queue is the queue.
async fn a_sign_in_delivers_the_refused_turn_ahead_of_its_follow_up(root: PathBuf, restart: bool) {
    let td = tempfile::tempdir().unwrap();
    let (mut sup, mut ctx, _db, mut log, original) =
        gave_up_with_a_follow_up(&root, td.path(), Some(FOLLOW_UP)).await;
    if restart {
        drop(original);
        (sup, ctx, log) = restarted(&ctx, td.path());
        assert_eq!(
            sup.message_queue.lock().turn_ids(AGENT),
            ["t-owed", "t-follow-up"]
        );
    }

    signed_in(&root, "work");
    let resumed = sup.sign_in_ended(&ctx, "claude", Some("work"), true).await;

    assert_eq!(resumed.unwrap(), 1);
    both_were_handed_in_order(&log).await;
    assert!(pending(&sup).is_empty(), "delivered, so no longer stored");
    assert_eq!(handed_to_refused_process(td.path()), [""; 0]);
}

#[test]
fn a_sign_in_delivers_the_refused_turn_ahead_of_its_follow_up_in_one_run() {
    in_root(|root| a_sign_in_delivers_the_refused_turn_ahead_of_its_follow_up(root, false));
}

#[test]
fn a_sign_in_delivers_the_refused_turn_ahead_of_its_follow_up_after_a_restart() {
    in_root(|root| a_sign_in_delivers_the_refused_turn_ahead_of_its_follow_up(root, true));
}

/// A message sent to a session whose process is still up on its refused
/// login is not handed to that process. While the account stays signed out
/// it is held behind the refused turn; once the account has a login, sending
/// is enough to bring the session back on it, with all of it delivered in
/// order.
#[test]
fn a_message_to_a_process_on_a_refused_login_is_held_for_its_relaunch() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log, original) = gave_up_mid_session(&root, td.path()).await;
        let send = |turn_id: &'static str, text: &'static str| {
            sup.clone()
                .send_user_message(&ctx, AGENT, turn_id, text, &[])
        };
        let handed_to_refused = || handed_to_refused_process(td.path());

        assert!(send("t-early", "while signed out").await.unwrap(), "held");
        wait_for_status(&sup, AgentStatus::Error).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(handed_to_refused(), [""; 0]);
        assert!(!held_was_handed(&log));
        assert_eq!(pending(&sup), ["t-owed", "t-early"]);
        assert_eq!(
            sup.agent_record(AGENT).unwrap().error_kind.as_deref(),
            Some("auth"),
            "the sign-in is still what it waits on"
        );

        // Held for the relaunch, or written into the turn a relaunch ahead
        // of the routing already started (this process's token is long
        // lapsed, `relaunch_if_login_due`): after the two held, either way.
        signed_in(&root, "work");
        send("t-follow-up", FOLLOW_UP).await.unwrap();

        both_were_handed_in_order(&log).await;
        assert_eq!(handed(&log, "while signed out", 1).await, 1);
        assert_eq!(handed_to_refused(), [""; 0]);
        assert!(!Arc::ptr_eq(
            sup.agents.lock().get(AGENT).unwrap(),
            &original
        ));
        assert!(pending(&sup).is_empty());
    });
}

/// The sign-in for the `work` account lands, and the turn its login gave up
/// on reaches the process the sign-in brought up, once.
async fn the_sign_in_delivers_the_turn_once(
    root: &Path,
    sup: &Arc<Supervisor>,
    ctx: &Arc<EngineCtx>,
    log: &Path,
) {
    signed_in(root, "work");
    let resumed = sup
        .sign_in_ended(ctx, "claude", Some("work"), true)
        .await
        .unwrap();

    assert_eq!(resumed, 1);
    assert_eq!(handed(log, HELD, 1).await, 1);
    assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!(handed(log, HELD, 1).await, 1, "and only once");
}

/// A login the API refused twice mid-session leaves the process up on its
/// dead token (`report_login_failure`). A retry while the account is still
/// signed out fails without taking that process down; the sign-in relaunches
/// it on the new login and sends the turn the old one gave up on, once.
#[test]
fn a_sign_in_relaunches_a_process_whose_login_gave_up() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log, original) = gave_up_mid_session(&root, td.path()).await;
        let still_original =
            |sup: &Supervisor| Arc::ptr_eq(sup.agents.lock().get(AGENT).unwrap(), &original);

        let retried = sup.clone().resume_agent(ctx.clone(), AGENT).await;
        assert!(retried.unwrap_err().owes_sign_in());
        assert!(still_original(&sup), "nothing to relaunch it on yet");
        assert_eq!(
            sup.agent_record(AGENT).unwrap().error_kind.as_deref(),
            Some("auth")
        );
        assert!(!held_was_handed(&log));

        the_sign_in_delivers_the_turn_once(&root, &sup, &ctx, &log).await;
        assert!(!still_original(&sup), "relaunched on the new login");
    });
}

/// Two recoveries of the same refused process at once (the sign-in's and a
/// message's, say) relaunch it once: the one behind finds the process that
/// takes messages already there.
#[test]
fn two_revives_of_a_refused_process_relaunch_it_once() {
    use crate::supervisor::lifecycle::Revived;
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log, _original) = gave_up_mid_session(&root, td.path()).await;
        signed_in(&root, "work");
        let revive = || {
            let (sup, ctx) = (sup.clone(), ctx.clone());
            tokio::spawn(async move { sup.revive(&ctx, AGENT).await })
        };

        // Both have seen the refused process, and wait on the lock held here.
        let parked = sup.agent_lifecycle.lock().await;
        let (first, second) = (revive(), revive());
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        drop(parked);
        let mut outcomes = [
            first.await.unwrap().unwrap(),
            second.await.unwrap().unwrap(),
        ];
        outcomes.sort_by_key(|revived| *revived == Revived::AlreadyUp);

        assert_eq!(outcomes, [Revived::Launched, Revived::AlreadyUp]);
        assert_eq!(handed(&log, HELD, 1).await, 1);
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let launches = r#""subtype":"initialize""#;
        assert_eq!(handed(&log, launches, 1).await, 1, "one process launched");
        assert_eq!(handed(&log, HELD, 1).await, 1, "and the turn sent once");
    });
}

/// The process on the dead token exits before the user signs in. The
/// sign-in still owes the turn that login gave up on: it is held in the
/// queue, not with the process, so the launch the sign-in starts takes it.
#[test]
fn a_sign_in_delivers_the_refused_turn_after_its_process_exited() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log, _original) = gave_up_mid_session(&root, td.path()).await;

        let generation = sup.generations.lock().get(AGENT).copied().unwrap_or(0);
        crate::supervisor::lifecycle::apply_exit_if_current(
            &sup,
            &ctx,
            AGENT,
            generation,
            true,
            String::new(),
        );
        assert!(sup.agents.lock().is_empty(), "the process is gone");
        assert_eq!(
            sup.agent_record(AGENT).unwrap().error_kind.as_deref(),
            Some("auth"),
            "and the sign-in is still owed"
        );

        the_sign_in_delivers_the_turn_once(&root, &sup, &ctx, &log).await;
    });
}

/// The app is quit and started again before the user signs in. The refused
/// turn was stored when the login gave up, so the new run holds it, and the
/// sign-in there delivers it.
#[test]
fn a_sign_in_delivers_the_refused_turn_after_a_restart() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, _log, original) = gave_up_mid_session(&root, td.path()).await;
        drop((sup, original));

        let (sup, ctx, log) = restarted(&ctx, td.path());
        let record = sup.agent_record(AGENT).unwrap();
        assert_eq!(record.status, AgentStatus::Error);
        assert_eq!(record.error_kind.as_deref(), Some("auth"));
        assert!(sup.agents.lock().is_empty());
        assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-owed"]);

        the_sign_in_delivers_the_turn_once(&root, &sup, &ctx, &log).await;
    });
}

/// A provider without accounts that refused a launch for want of a login (a
/// box with no credential to hand its guest) is recovered the same way: its
/// sign-in launches the workspace and delivers what it held. Nothing probes
/// such a login per account, so a flow that did not complete moves nothing.
#[test]
fn a_sign_in_delivers_what_a_provider_without_accounts_held() {
    in_root(|_root| async move {
        let td = tempfile::tempdir().unwrap();
        let (sup, ctx, _db, log) = launchable(td.path(), "opencode").await;
        let refused = crate::sandbox::provider::opencode::NO_AUTH_MSG;
        sup.set_status(
            &ctx,
            AGENT,
            AgentStatus::Error,
            Some(Error::SignInOwed(refused.into()).to_string()),
        );
        sup.hold_again(
            AGENT,
            crate::message_queue::PendingMsg {
                turn_id: "t-held".into(),
                text: HELD.into(),
                attachments: Vec::new(),
            },
        );
        assert_eq!(
            sup.agent_record(AGENT).unwrap().error_kind.as_deref(),
            Some("auth")
        );

        let abandoned = sup.sign_in_ended(&ctx, "opencode", None, false).await;
        assert_eq!(abandoned.unwrap(), 0);
        assert!(!held_was_handed(&log));

        let resumed = sup.sign_in_ended(&ctx, "opencode", None, true).await;
        assert_eq!(resumed.unwrap(), 1);
        assert_eq!(handed(&log, HELD, 1).await, 1);
        assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(handed(&log, HELD, 1).await, 1, "and only once");
    });
}

/// A codex session whose login goes between two turns: codex's credential
/// step ahead of the turn refuses the hand-off. The agent then waits for the
/// sign-in exactly as one whose launch was refused does (the same state, so
/// the same prompt to its user): no process, the message held. The sign-in
/// launches it and delivers the message, once.
#[test]
fn a_login_gone_between_turns_waits_for_the_sign_in_and_carries_on() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.join("codex").join("work")).unwrap();
        let (sup, ctx, sink, _db, relaunched) = launchable_heard(td.path(), "codex").await;
        // The session's runner, up since its launch, on a login that goes
        // after its first turn.
        let log = td.path().join("turns.log");
        let signed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let login = signed_out.clone();
        let runner = Agent::per_turn_process(
            &log,
            td.path(),
            Arc::new(
                move || match login.load(std::sync::atomic::Ordering::SeqCst) {
                    true => Err(Error::SignInOwed("codex is signed out".into())),
                    false => Ok(()),
                },
            ),
        );
        sup.agents.lock().insert(AGENT.into(), Arc::new(runner));
        sup.statuses.lock().insert(AGENT.into(), AgentStatus::Idle);
        let send = |turn_id: &'static str, text: &'static str| {
            sup.clone()
                .send_user_message(&ctx, AGENT, turn_id, text, &[])
        };

        assert!(!send("t-1", "the first turn").await.unwrap(), "delivered");
        assert_eq!(handed(&log, "the first turn", 1).await, 1);
        crate::supervisor::transition_active(&sup, &ctx, AGENT, AgentStatus::Idle);

        signed_out.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut statuses = sup.subscribe_status();
        let heard_before = sink.events().len();
        assert!(send("t-2", HELD).await.unwrap(), "held");
        // Said once: the refused hand-off is the answer, and the send does
        // not launch into the same refusal behind it. The turn it opened
        // goes straight to the ask: an idle in between would read, to a
        // phone's alerts and to a workflow waiting on the turn, as the turn
        // having completed.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let mut said = Vec::new();
        while let Ok(event) = statuses.try_recv() {
            said.push(event.status);
        }
        assert_eq!(said, [AgentStatus::Running, AgentStatus::Error]);
        let heard: Vec<String> = sink.events()[heard_before..]
            .iter()
            .filter(|(name, _)| name == "agent:status")
            .map(|(_, status)| status["status"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            heard.first().map(String::as_str),
            Some("running"),
            "{heard:?}"
        );
        assert!(
            heard[1..].iter().all(|status| status == "error"),
            "{heard:?}"
        );
        assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Error));
        assert_eq!(
            sup.workspace
                .read_history_turns(AGENT)
                .unwrap()
                .last()
                .map(|t| (t.started_at, t.outcome.clone())),
            Some((None, None)),
            "no turn is recorded for a prompt that was never handed over"
        );

        let record = sup.agent_record(AGENT).unwrap();
        assert_eq!(record.error_kind.as_deref(), Some("auth"), "{record:?}");
        assert!(sup.agents.lock().is_empty(), "the runner is retired");
        assert_eq!(sup.message_queue.lock().turn_ids(AGENT), ["t-2"]);
        assert_eq!(pending(&sup), ["t-2"]);
        assert!(!held_was_handed(&log) && !held_was_handed(&relaunched));

        // Sending again while still signed out is the user trying again: it
        // does launch, and is refused at the login gate.
        assert!(send("t-3", "trying again").await.unwrap(), "held");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        wait_for_status(&sup, AgentStatus::Error).await;
        assert!(!held_was_handed(&relaunched));

        sign_in(&root, "codex", "work");
        let resumed = sup.sign_in_ended(&ctx, "codex", Some("work"), true).await;

        assert_eq!(resumed.unwrap(), 1);
        assert_eq!(handed(&relaunched, HELD, 1).await, 1);
        assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
        assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Running));
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(handed(&relaunched, HELD, 1).await, 1, "and only once");
        assert!(!held_was_handed(&log));
    });
}

/// A sign-in ends the failure of every workspace that rested on that
/// account's login, and of no other: not one that crashed, not one whose
/// failure only reads like a login's, not one on another account.
#[test]
fn a_sign_in_rests_the_workspaces_that_waited_on_it() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_in(&root, "work");
        signed_in(&root, "home");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        add_agent(&sup, td.path(), "denali", "claude", Some("work")).await;
        add_agent(&sup, td.path(), "shasta", "claude", Some("work")).await;
        add_agent(&sup, td.path(), "rainier", "claude", Some("home")).await;
        const CHECKOUT: &str = "checkout of /repos/credentials failed: permission denied";
        sup.set_status(&ctx, AGENT, AgentStatus::Error, Some(owed()));
        sup.set_status(
            &ctx,
            "denali",
            AgentStatus::Error,
            Some("Agent process exited: exit status: 139".into()),
        );
        sup.set_status(&ctx, "shasta", AgentStatus::Error, Some(CHECKOUT.into()));
        sup.set_status(&ctx, "rainier", AgentStatus::Error, Some(owed()));

        let resumed = sup
            .sign_in_ended(&ctx, "claude", Some("work"), true)
            .await
            .unwrap();

        assert_eq!(resumed, 1);
        assert_ne!(sup.status_of(AGENT), Some(AgentStatus::Error));
        assert_eq!(sup.workspace.agent(AGENT).unwrap().last_error, None);
        assert_eq!(
            sup.status_of("denali"),
            Some(AgentStatus::Error),
            "a crash is not the login's to end"
        );
        let shasta = sup.agent_record("shasta").unwrap();
        assert_eq!(shasta.status, AgentStatus::Error);
        assert_eq!(shasta.error_kind, None, "no sign-in is offered for it");
        assert_eq!(shasta.last_error.as_deref(), Some(CHECKOUT));
        assert_eq!(
            sup.status_of("rainier"),
            Some(AgentStatus::Error),
            "another account's sign-in is still owed"
        );
        assert!(
            sup.agents.lock().is_empty(),
            "nothing held, nothing launched"
        );
    });
}

/// What the flow's ending says is not what decides. One that failed a later
/// step, or was closed once the browser was done, still left the account
/// signed in, and the workspaces waiting on it carry on; one that left it
/// signed out moves nothing, however it ended.
#[test]
fn a_sign_in_is_judged_by_the_login_it_left_not_by_how_the_flow_ended() {
    in_root(|root| async move {
        let td = tempfile::tempdir().unwrap();
        signed_out(&root, "work");
        let (sup, ctx, _db) = shared_db_agent(td.path()).await;
        sup.set_status(&ctx, AGENT, AgentStatus::Error, Some(owed()));

        for completed in [true, false] {
            let resumed = sup
                .sign_in_ended(&ctx, "claude", Some("work"), completed)
                .await
                .unwrap();
            assert_eq!(resumed, 0, "still signed out (completed: {completed})");
            assert_eq!(sup.status_of(AGENT), Some(AgentStatus::Error));
        }

        signed_in(&root, "work");
        let resumed = sup
            .sign_in_ended(&ctx, "claude", Some("work"), false)
            .await
            .unwrap();
        assert_eq!(resumed, 1, "signed in by a flow that then failed");
        assert_ne!(sup.status_of(AGENT), Some(AgentStatus::Error));
    });
}
