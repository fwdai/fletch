use super::paths::{build_workspaces_subpath, checkouts_root_in, migrate_checkouts_root_in};
use super::*;

/// The one branch that mutates on-disk state: legacy dir present, new dir
/// absent, not overridden → the whole tree moves, old path gone.
#[test]
fn migrate_moves_legacy_dir_when_present_and_new_absent() {
    let td = tempfile::tempdir().unwrap();
    let fletch = td.path().join(".fletch");
    std::fs::create_dir_all(fletch.join("worktrees").join("agent-1").join("repo")).unwrap();

    migrate_checkouts_root_in(&fletch, false);

    assert!(
        !fletch.join("worktrees").exists(),
        "legacy dir should be gone"
    );
    assert!(
        fletch
            .join("workspaces")
            .join("agent-1")
            .join("repo")
            .is_dir(),
        "contents should have moved under the new root"
    );
}

/// Override present → never touch anything, even with a legacy dir sitting
/// there (the caller manages the location, e.g. nested-Fletch Run).
#[test]
fn migrate_is_noop_when_overridden() {
    let td = tempfile::tempdir().unwrap();
    let fletch = td.path().join(".fletch");
    std::fs::create_dir_all(fletch.join("worktrees")).unwrap();

    migrate_checkouts_root_in(&fletch, true);

    assert!(
        fletch.join("worktrees").is_dir(),
        "override must leave legacy dir"
    );
    assert!(
        !fletch.join("workspaces").exists(),
        "override must not create new dir"
    );
}

/// No legacy dir (a fresh install) → nothing to migrate, no new dir created.
#[test]
fn migrate_is_noop_when_legacy_absent() {
    let td = tempfile::tempdir().unwrap();
    let fletch = td.path().join(".fletch");
    std::fs::create_dir_all(&fletch).unwrap();

    migrate_checkouts_root_in(&fletch, false);

    assert!(!fletch.join("workspaces").exists(), "nothing to migrate");
}

/// New dir already exists → leave both untouched; never merge a legacy dir
/// into a live workspaces root.
#[test]
fn migrate_is_noop_when_new_already_exists() {
    let td = tempfile::tempdir().unwrap();
    let fletch = td.path().join(".fletch");
    std::fs::create_dir_all(fletch.join("worktrees").join("old-agent")).unwrap();
    std::fs::create_dir_all(fletch.join("workspaces").join("live-agent")).unwrap();

    migrate_checkouts_root_in(&fletch, false);

    assert!(
        fletch.join("worktrees").join("old-agent").is_dir(),
        "legacy left as-is"
    );
    assert!(
        fletch.join("workspaces").join("live-agent").is_dir(),
        "live root untouched"
    );
    assert!(
        !fletch.join("workspaces").join("old-agent").exists(),
        "must not merge legacy contents into the existing new root"
    );
}

pub(crate) fn test_db() -> Arc<Mutex<Connection>> {
    let dir = tempfile::tempdir().unwrap();
    crate::database::init(dir.path()).unwrap()
}

fn init_repo(dir: &Path) -> PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    repo
}

pub(crate) fn mk_repo(path: &str) -> TrackedRepo {
    TrackedRepo {
        repo_path: PathBuf::from(path),
        subdir: "repo".into(),
        branch: None,
        parent_branch: None,
        pr_base: None,
        base_sha: None,
        pr_number: None,
        pr_url: None,
        pr_title: None,
        pr_state: None,
        label: None,
        adopted_checkout: None,
    }
}

// ── Conversation fixtures (lineage, session switches) ─────────────────────

/// A claude workspace `id` (on repo `repo`), whose session continues `lineage`.
pub(crate) fn agent(wm: &WorkspaceManager, id: &str, repo: &str, lineage: Option<SessionLineage>) {
    let mut rec = new_agent_record(
        id.into(),
        id.into(),
        "claude".into(),
        mk_repo(repo),
        "task".into(),
    );
    rec.lineage = lineage;
    wm.add_agent(&mut rec).unwrap();
}

/// One exchange in `ws`'s current session, as turn-end ingest leaves it: the
/// sent turn, its prompt and reply records (`{turn}-u`, `{turn}-a`), matched.
pub(crate) fn exchange(wm: &WorkspaceManager, ws: &str, turn: &str, text: &str) {
    wm.insert_user_turn(ws, turn, text, &[]).unwrap();
    let prompt = serde_json::json!({"type": "user", "text": text});
    let reply = serde_json::json!({"type": "assistant", "text": format!("re {text}")});
    wm.append_session_records(
        ws,
        "claude",
        "transcript",
        None,
        &[
            (format!("{turn}-u").as_str(), &prompt),
            (format!("{turn}-a").as_str(), &reply),
        ],
    )
    .unwrap();
    wm.associate_pending_user_turns(ws, test_prompts).unwrap();
}

/// The prompt echoes among the record shapes tests store: a claude record, as
/// claude's reader tells them, or the `{"type" | "role": "user", "text"}`
/// stand-in most tests use.
pub(crate) fn test_prompts(records: &[serde_json::Value]) -> Vec<Option<String>> {
    let claude = (crate::agent::transcript_reader("claude")
        .unwrap()
        .prompt_texts)(records);
    let stand_in = |record: &serde_json::Value| {
        let user = ["type", "role"]
            .iter()
            .any(|key| record.get(*key).and_then(|v| v.as_str()) == Some("user"));
        if !user || record.get("parent_tool_use_id").is_some() {
            return None;
        }
        let text = record.get("text")?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    records
        .iter()
        .zip(claude)
        .map(|(record, claude)| claude.or_else(|| stand_in(record)))
        .collect()
}

pub(crate) fn session_of(wm: &WorkspaceManager, ws: &str) -> String {
    sessions::current_session_id(&wm.db.lock(), ws).unwrap()
}

/// `(native_id, inherited)` of the workspace's stitched records.
pub(crate) fn history(wm: &WorkspaceManager, ws: &str) -> Vec<(String, bool)> {
    wm.read_history_records(ws)
        .unwrap()
        .into_iter()
        .map(|r| (r.native_id, r.inherited))
        .collect()
}

/// `(turn_id, inherited)` of the workspace's stitched turns.
pub(crate) fn history_turns(wm: &WorkspaceManager, ws: &str) -> Vec<(String, bool)> {
    wm.read_history_turns(ws)
        .unwrap()
        .into_iter()
        .map(|t| (t.turn_id, t.inherited))
        .collect()
}

pub(crate) fn owned(ids: &[&str]) -> Vec<(String, bool)> {
    ids.iter().map(|id| (id.to_string(), false)).collect()
}

pub(crate) fn inherited(ids: &[&str]) -> Vec<(String, bool)> {
    ids.iter().map(|id| (id.to_string(), true)).collect()
}

pub(crate) fn concat(parts: &[Vec<(String, bool)>]) -> Vec<(String, bool)> {
    parts.concat()
}

/// The title starts empty, round-trips through the record, and — unlike the
/// task — is overwritten on every write so the agent can refine an early guess.
#[test]
fn agent_title_round_trips_and_overwrites() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    let mut record = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "hello".into(),
    );
    wm.add_agent(&mut record).unwrap();
    assert_eq!(wm.agent("yosemite").unwrap().title, None);

    wm.set_agent_title("yosemite", "Greet the user").unwrap();
    assert_eq!(
        wm.agent("yosemite").unwrap().title.as_deref(),
        Some("Greet the user")
    );

    wm.set_agent_title("yosemite", "Fix sidebar flicker")
        .unwrap();
    assert_eq!(
        wm.agent("yosemite").unwrap().title.as_deref(),
        Some("Fix sidebar flicker")
    );

    assert!(wm.set_agent_title("nope", "x").is_err());
}

/// An adopted checkout is the authoritative path for that repo entry, while an
/// ordinary entry still derives one from the agent id + subdir. Every consumer
/// resolves through this, so the two must not be confusable.
#[test]
fn checkout_path_prefers_an_adopted_tree_over_the_derived_layout() {
    let derived = mk_repo("/r").checkout_path("yosemite").unwrap();
    assert_eq!(derived, repo_checkout_path("yosemite", "repo").unwrap());

    let run_tree = PathBuf::from("/runs/run-7/repo");
    let adopted = TrackedRepo {
        adopted_checkout: Some(run_tree.clone()),
        ..mk_repo("/r")
    };
    assert_eq!(adopted.checkout_path("yosemite").unwrap(), run_tree);
    assert!(adopted.is_adopted());
    assert!(!mk_repo("/r").is_adopted());
}

/// The adopted path has to survive the DB, not just the spawn call: every later
/// launch, gate and teardown reads the record back rather than the spawn request.
#[test]
fn adopted_checkout_round_trips_and_is_cleared_by_restore() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    let run_tree = PathBuf::from("/runs/run-7/repo");

    let mut record = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        TrackedRepo {
            adopted_checkout: Some(run_tree.clone()),
            ..mk_repo("/r")
        },
        "task".into(),
    );
    wm.add_agent(&mut record).unwrap();

    let loaded = wm.agent("yosemite").unwrap();
    assert_eq!(loaded.repos[0].adopted_checkout, Some(run_tree));
    assert_eq!(
        loaded.repos[0].checkout_path("yosemite").unwrap(),
        PathBuf::from("/runs/run-7/repo")
    );

    // Restore provisions an agent-owned clone at the derived path, so the row
    // must stop naming the run's tree.
    wm.begin_archive("yosemite").unwrap();
    wm.restore_agent("yosemite", vec![mk_repo("/r")]).unwrap();
    let restored = wm.agent("yosemite").unwrap();
    assert_eq!(restored.repos[0].adopted_checkout, None);
}

/// Helper: ensure the repo path exists in the repos table so add_agent can find it.
pub(crate) fn seed_repo(db: &Arc<Mutex<Connection>>, repo_path: &str) {
    let conn = db.lock();
    let path = Path::new(repo_path);
    let project_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let project_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![project_id, project_name, now_millis()],
    )
    .unwrap();
    // Re-read the project_id in case it already existed.
    let pid: String = conn
        .query_row(
            "SELECT id FROM projects WHERE name = ?1",
            [project_name],
            |row| row.get(0),
        )
        .unwrap();
    let repo_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO repos (id, project_id, path, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![repo_id, pid, repo_path, now_millis()],
    )
    .unwrap();
}

#[test]
fn persists_across_instances_and_rests_at_idle() {
    let db = test_db();

    // Seed repo paths so add_agent can look them up.
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");

    {
        let wm = WorkspaceManager::new(db.clone());
        wm.add_workspace_repo(repo.clone()).unwrap();
        // A resting agent has no durable disposition — it derives to
        // `Idle` (no live process, not running a turn).
        let mut running = new_agent_record(
            "yosemite".into(),
            "a".into(),
            "claude".into(),
            mk_repo("/r"),
            "c".into(),
        );
        wm.add_agent(&mut running).unwrap();

        // An agent the user explicitly Stopped stamps `stopped_at`, so it
        // stays Stopped across reloads (available via manual Resume).
        let mut stopped = new_agent_record(
            "dolomites".into(),
            "s".into(),
            "claude".into(),
            mk_repo("/r2"),
            "sc".into(),
        );
        wm.add_agent(&mut stopped).unwrap();
        wm.update_agent_status("dolomites", AgentStatus::Stopped, None)
            .unwrap();
    }

    // Second instance — status is derived, so the resting agent comes
    // back as Idle and the stopped one stays Stopped.
    let wm2 = WorkspaceManager::new(db);
    let cur = wm2.current().unwrap();
    assert!(cur.repos.iter().any(|p| p == &repo));
    assert_eq!(cur.agents.len(), 2);

    let yosemite = cur.agents.iter().find(|a| a.id == "yosemite").unwrap();
    let dolomites = cur.agents.iter().find(|a| a.id == "dolomites").unwrap();
    assert_eq!(yosemite.status, AgentStatus::Idle);
    assert_eq!(dolomites.status, AgentStatus::Stopped);
}

#[test]
fn the_stored_queue_is_replaced_whole_and_reads_back_as_written() {
    use crate::message_queue::{PendingMsg, StoredQueue};
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    wm.add_agent(&mut rec).unwrap();

    let pm = |id: &str, text: &str| PendingMsg {
        turn_id: id.into(),
        text: text.into(),
        attachments: vec![format!("/files/{id}.png")],
    };
    let store = |parked: bool, messages: Vec<PendingMsg>| {
        wm.store_pending_messages("yosemite", &StoredQueue { parked, messages })
            .unwrap();
    };
    let stored = || -> Vec<PendingMsg> {
        wm.read_all_pending_messages()
            .unwrap()
            .into_iter()
            .map(|(workspace, msg)| {
                assert_eq!(workspace, "yosemite");
                msg
            })
            .collect()
    };

    // In the order given, text and attachments intact.
    let first = vec![pm("t1", "first"), pm("t2", "second"), pm("t3", "third")];
    store(false, first.clone());
    assert_eq!(stored(), first);
    assert!(wm.read_parked_queues().unwrap().is_empty());

    // A later state of the queue replaces the earlier one outright: a message
    // put back at its head reads back first, one that went out is gone, and
    // one already stored under the same turn id carries its new text.
    let second = vec![pm("t0", "put back"), pm("t3", "third, merged")];
    store(true, second.clone());
    assert_eq!(stored(), second);
    assert_eq!(wm.read_parked_queues().unwrap(), ["yosemite"]);

    // Unstopped again, and then empty.
    store(false, second.clone());
    assert_eq!(stored(), second);
    assert!(wm.read_parked_queues().unwrap().is_empty());
    store(false, vec![]);
    assert!(stored().is_empty());

    // clear wipes whatever remains (teardown path).
    store(true, first);
    wm.clear_pending_messages("yosemite").unwrap();
    assert!(stored().is_empty());
    assert!(wm.read_parked_queues().unwrap().is_empty());
}

#[test]
fn pending_messages_excluded_for_archived_workspace() {
    use crate::message_queue::{PendingMsg, StoredQueue};
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());
    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    wm.add_agent(&mut rec).unwrap();
    wm.store_pending_messages(
        "yosemite",
        &StoredQueue {
            parked: true,
            messages: vec![PendingMsg {
                turn_id: "t1".into(),
                text: "hi".into(),
                attachments: vec![],
            }],
        },
    )
    .unwrap();

    // Archiving the workspace must hide its queued rows from rehydration, so
    // a put-away agent never resurrects a queue on the next launch.
    db.lock()
        .execute(
            "UPDATE workspaces SET archived_at = ?1 WHERE id = 'yosemite'",
            [now_millis()],
        )
        .unwrap();
    assert!(wm.read_all_pending_messages().unwrap().is_empty());
    assert!(wm.read_parked_queues().unwrap().is_empty());
}

#[test]
fn sandbox_engine_stamp_round_trips() {
    let db = test_db();
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");
    let wm = WorkspaceManager::new(db);

    // A stamped engine persists verbatim and comes back on load — the
    // stickiness contract: spawn paths reuse this, never the live setting.
    let mut stamped = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    stamped.sandbox_engine = Some("box".into());
    wm.add_agent(&mut stamped).unwrap();
    assert_eq!(
        wm.agent("yosemite").unwrap().sandbox_engine.as_deref(),
        Some("box")
    );

    // An unstamped record (pre-selection agents) stays NULL, which spawn
    // paths treat as sandbox-exec.
    let mut legacy = new_agent_record(
        "dolomites".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r2"),
        "t".into(),
    );
    wm.add_agent(&mut legacy).unwrap();
    assert_eq!(wm.agent("dolomites").unwrap().sandbox_engine, None);
}

#[test]
fn cloud_provider_stamp_round_trips() {
    let db = test_db();
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");
    let wm = WorkspaceManager::new(db.clone());

    // A box whose machine is at a provider: the engine stays `box`, and the
    // provider comes back on load, in the record and in its JSON.
    let mut cloud = new_agent_record(
        "matterhorn".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    cloud.sandbox_engine = Some("box".into());
    cloud.cloud_provider = Some("fly".into());
    wm.add_agent(&mut cloud).unwrap();
    let loaded = wm.agent("matterhorn").unwrap();
    assert_eq!(loaded.sandbox_engine.as_deref(), Some("box"));
    assert_eq!(loaded.cloud_provider.as_deref(), Some("fly"));
    assert_eq!(
        serde_json::to_value(&loaded).unwrap()["cloud_provider"],
        "fly"
    );
    let stored: Option<String> = db
        .lock()
        .query_row(
            "SELECT cloud_provider FROM workspaces WHERE id = 'matterhorn'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored.as_deref(), Some("fly"));

    // Every other workspace has none, and says so on the wire.
    let mut local = new_agent_record(
        "eiger".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r2"),
        "t".into(),
    );
    local.sandbox_engine = Some("box".into());
    wm.add_agent(&mut local).unwrap();
    let loaded = wm.agent("eiger").unwrap();
    assert_eq!(loaded.cloud_provider, None);
    assert!(serde_json::to_value(&loaded).unwrap()["cloud_provider"].is_null());
}

#[test]
fn account_stamp_round_trips() {
    let db = test_db();
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");
    let wm = WorkspaceManager::new(db);

    // Same stickiness contract as the engine stamp: every later spawn reads
    // the account back from the record, never from the live setting.
    let mut stamped = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    stamped.account = Some("work".into());
    wm.add_agent(&mut stamped).unwrap();
    assert_eq!(
        wm.agent("yosemite").unwrap().account.as_deref(),
        Some("work")
    );

    // Unstamped is the default account.
    let mut plain = new_agent_record(
        "dolomites".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r2"),
        "t".into(),
    );
    wm.add_agent(&mut plain).unwrap();
    assert_eq!(wm.agent("dolomites").unwrap().account, None);
}

/// Removing an account is gated on the live agents stamped with it — by
/// provider too, since the same id can exist under claude and codex.
#[test]
fn live_agents_on_account_counts_unarchived_stamps_of_that_provider() {
    let db = test_db();
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");
    seed_repo(&db, "/r3");
    let wm = WorkspaceManager::new(db.clone());

    for (id, provider, repo) in [
        ("yosemite", "claude", "/r"),
        ("dolomites", "claude", "/r2"),
        ("etna", "codex", "/r3"),
    ] {
        let mut rec = new_agent_record(
            id.into(),
            id.into(),
            provider.into(),
            mk_repo(repo),
            "t".into(),
        );
        rec.account = Some("work".into());
        wm.add_agent(&mut rec).unwrap();
    }

    let conn = db.lock();
    assert_eq!(live_agents_on_account(&conn, "claude", "work").unwrap(), 2);
    assert_eq!(live_agents_on_account(&conn, "codex", "work").unwrap(), 1);
    assert_eq!(
        live_agents_on_account(&conn, "claude", "personal").unwrap(),
        0
    );

    // An archived agent has given its checkout up; it no longer holds the account.
    conn.execute(
        "UPDATE workspaces SET archived_at = 1 WHERE id = 'yosemite'",
        [],
    )
    .unwrap();
    assert_eq!(live_agents_on_account(&conn, "claude", "work").unwrap(), 1);
}

/// The usage scan credits a session to its workspace's stamp, so every session
/// with a provider id maps to its account, unstamped ones to `default`.
#[test]
fn session_accounts_maps_each_provider_session_to_its_stamp() {
    let db = test_db();
    seed_repo(&db, "/r");
    seed_repo(&db, "/r2");
    let wm = WorkspaceManager::new(db.clone());
    let mut ids = Vec::new();
    for (id, repo, account) in [("yosemite", "/r", Some("work")), ("etna", "/r2", None)] {
        let mut rec = new_agent_record(
            id.into(),
            id.into(),
            "claude".into(),
            mk_repo(repo),
            "t".into(),
        );
        rec.account = account.map(str::to_string);
        wm.add_agent(&mut rec).unwrap();
        ids.push(
            wm.agent(id)
                .unwrap()
                .session_id
                .expect("claude has a session id"),
        );
    }

    let map = session_accounts(&db.lock()).unwrap();
    assert_eq!(map.get(&ids[0]).map(String::as_str), Some("work"));
    assert_eq!(map.get(&ids[1]).map(String::as_str), Some("default"));
}

/// A restamp moves the agent off the old account for every reader of the
/// stamp: the record, the removal gate and usage attribution.
#[test]
fn restamping_an_agent_moves_it_off_the_old_account() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());
    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    rec.account = Some("work".into());
    wm.add_agent(&mut rec).unwrap();
    let session = wm.agent("yosemite").unwrap().session_id.unwrap();

    wm.update_agent_account("yosemite", Some("home")).unwrap();

    assert_eq!(
        wm.agent("yosemite").unwrap().account.as_deref(),
        Some("home")
    );
    let conn = db.lock();
    assert_eq!(live_agents_on_account(&conn, "claude", "work").unwrap(), 0);
    assert_eq!(live_agents_on_account(&conn, "claude", "home").unwrap(), 1);
    assert_eq!(
        session_accounts(&conn)
            .unwrap()
            .get(&session)
            .map(String::as_str),
        Some("home")
    );
}

#[test]
fn restamping_to_the_default_clears_the_stamp() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    rec.account = Some("work".into());
    wm.add_agent(&mut rec).unwrap();

    wm.update_agent_account("yosemite", None).unwrap();

    assert_eq!(wm.agent("yosemite").unwrap().account, None);
}

#[test]
fn update_agent_effort_round_trips() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);

    let mut rec = new_agent_record(
        "eiger".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    wm.add_agent(&mut rec).unwrap();

    // A mid-session effort change persists and reloads — the composer's effort
    // picker reads this back, and every future spawn re-applies it.
    wm.update_agent_effort("eiger", Some("high")).unwrap();
    assert_eq!(wm.agent("eiger").unwrap().effort.as_deref(), Some("high"));

    // Clearing it falls back to the provider default (NULL).
    wm.update_agent_effort("eiger", None).unwrap();
    assert_eq!(wm.agent("eiger").unwrap().effort, None);
}

#[test]
fn update_agent_model_round_trips() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);

    let mut rec = new_agent_record(
        "matterhorn".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "t".into(),
    );
    wm.add_agent(&mut rec).unwrap();

    // A mid-session model change persists and reloads — the composer's model
    // picker reads this back, and every future spawn re-applies it.
    wm.update_agent_model("matterhorn", Some("opus")).unwrap();
    assert_eq!(
        wm.agent("matterhorn").unwrap().model.as_deref(),
        Some("opus")
    );

    // Clearing it falls back to the provider default (NULL).
    wm.update_agent_model("matterhorn", None).unwrap();
    assert_eq!(wm.agent("matterhorn").unwrap().model, None);
}

#[test]
fn status_derivation() {
    // Archived workspaces are stopped regardless of error/run state.
    assert_eq!(
        derive_status(true, false, false, None),
        AgentStatus::Stopped
    );
    // User-stopped workspaces are stopped.
    assert_eq!(
        derive_status(false, true, false, None),
        AgentStatus::Stopped
    );
    // A recorded error with no live process surfaces as Error.
    assert_eq!(
        derive_status(false, false, false, Some("boom")),
        AgentStatus::Error
    );
    // A live process wins over a stale error.
    assert_eq!(
        derive_status(false, false, true, Some("boom")),
        AgentStatus::Running
    );
    // A resting, clean workspace derives to Idle (lazy resume on send).
    assert_eq!(derive_status(false, false, false, None), AgentStatus::Idle);
}

#[test]
fn rejects_non_repo_path() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let wm = WorkspaceManager::new(db);
    let err = wm.add_workspace_repo(td.path().join("nope")).unwrap_err();
    assert!(err.to_string().contains("not a git repository"));
}

#[test]
fn add_repo_idempotent() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(repo.clone()).unwrap();
    wm.add_workspace_repo(repo.clone()).unwrap();
    let cur = wm.current().unwrap();
    assert_eq!(cur.repos.iter().filter(|p| **p == repo).count(), 1);
}

#[test]
fn rename_project_updates_display_name() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(repo.clone()).unwrap();

    let pid = wm.current().unwrap().projects[0].project_id.clone();
    let ws = wm.rename_project(&pid, "  My Project  ").unwrap();

    // Name is trimmed and decoupled from the folder path, which is untouched.
    assert_eq!(ws.projects[0].name, "My Project");
    assert_eq!(ws.projects[0].path, repo);
    assert!(ws.repos.contains(&repo));
}

#[test]
fn rename_project_rejects_empty_name() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(repo).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();

    let err = wm.rename_project(&pid, "   ").unwrap_err();
    assert!(err.to_string().contains("cannot be empty"));
}

#[test]
fn delete_project_cascades_non_archived_agents_and_settings() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo.clone()).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();

    let mut rec = new_agent_record(
        "yosemite".into(),
        "agent".into(),
        "claude".into(),
        mk_repo(repo.to_str().unwrap()),
        "task".into(),
    );
    wm.add_agent(&mut rec).unwrap();
    db.lock()
            .execute(
                "INSERT INTO project_settings (project_id, key, value) VALUES (?1, 'run.dev', 'npm run dev')",
                [&pid],
            )
            .unwrap();
    db.lock()
        .execute(
            "INSERT INTO wf_run (id,name,spec_json,task,project_id,repo_path,run_dir,branch,
                    base_sha,status,budgets_json,spent_json,created_at,updated_at)
                 VALUES ('r1','n','{}','t',?1,'/r','/d','wf/x','sha','done','{}','{}',0,0)",
            [&pid],
        )
        .unwrap();

    wm.delete_project(&pid, &["r1".to_string()]).unwrap();
    let ws = wm.current().unwrap();
    assert!(ws.projects.is_empty());
    assert!(ws.repos.is_empty());
    assert!(ws.agents.is_empty());
    let setting_count: i64 = db
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM project_settings WHERE project_id = ?1",
            [&pid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(setting_count, 0);
    let run_count: i64 = db
        .lock()
        .query_row("SELECT COUNT(*) FROM wf_run WHERE id = 'r1'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(run_count, 0, "workflow rows share the project commit");
}

#[test]
fn delete_project_rolls_back_when_the_workflow_set_changed() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo.clone()).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();

    let mut rec = new_agent_record(
        "yosemite".into(),
        "agent".into(),
        "claude".into(),
        mk_repo(repo.to_str().unwrap()),
        "task".into(),
    );
    wm.add_agent(&mut rec).unwrap();
    db.lock()
        .execute(
            "INSERT INTO wf_run (id,name,spec_json,task,project_id,repo_path,run_dir,branch,
                    base_sha,status,budgets_json,spent_json,created_at,updated_at)
                 VALUES ('r1','n','{}','t',?1,'/r','/d','wf/x','sha','done','{}','{}',0,0)",
            [&pid],
        )
        .unwrap();

    let error = wm.delete_project(&pid, &[]).unwrap_err();
    assert!(error.to_string().contains("workflow set changed"));
    let ws = wm.current().unwrap();
    assert_eq!(ws.projects.len(), 1, "project row is rolled back");
    assert_eq!(ws.agents.len(), 1, "agent cascade is rolled back");
    let run_count: i64 = db
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM wf_run WHERE project_id = ?1",
            [&pid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(run_count, 1, "workflow row is rolled back");
}

#[test]
fn relocate_repo_repoints_path() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let old = init_repo(td.path());
    let new = td.path().join("moved");
    std::fs::create_dir_all(new.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(old.clone()).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();

    let ws = wm.relocate_repo(&old, &new).unwrap();
    assert!(ws.repos.contains(&new));
    assert!(!ws.repos.contains(&old));
    // Same project — relocate keeps the id (and any per-project settings).
    assert_eq!(ws.projects[0].project_id, pid);
}

#[test]
fn relocate_repo_repoints_workflow_runs() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let old = init_repo(td.path());
    let new = td.path().join("moved");
    std::fs::create_dir_all(new.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(old.clone()).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();
    // A second, unrelated project whose historical run snapshotted the SAME path
    // string as `old` (a previous occupant of that path). `repo_path` isn't
    // unique across projects, so the rewrite must not drag this run along.
    let other_pid = "other-project".to_string();
    db.lock()
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES (?1, 'other', 0)",
            [&other_pid],
        )
        .unwrap();

    let old_str = old.to_string_lossy().to_string();
    let new_str = new.to_string_lossy().to_string();
    // A run snapshots its repo path at launch; `wf_run.repo_path` has no FK to
    // `repos`, so it won't follow the move unless relocate rewrites it.
    let insert = |id: &str, project_id: &String| {
        db.lock()
            .execute(
                "INSERT INTO wf_run (id,name,spec_json,task,project_id,repo_path,run_dir,branch,
                    base_sha,status,budgets_json,spent_json,created_at,updated_at)
                 VALUES (?1,'n','{}','t',?2,?3,'/d','wf/x','sha','done','{}','{}',0,0)",
                [&id.to_string(), project_id, &old_str],
            )
            .unwrap();
    };
    insert("r1", &pid);
    insert("r2", &other_pid);

    wm.relocate_repo(&old, &new).unwrap();

    let repo_path = |id: &str| -> String {
        db.lock()
            .query_row("SELECT repo_path FROM wf_run WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(
        repo_path("r1"),
        new_str,
        "this project's run follows the relocate"
    );
    assert_eq!(
        repo_path("r2"),
        old_str,
        "another project's run sharing the path string is left untouched"
    );
}

#[test]
fn relocate_repo_rejects_non_git_dest() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let old = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(old.clone()).unwrap();

    let err = wm.relocate_repo(&old, &td.path().join("nope")).unwrap_err();
    assert!(err.to_string().contains("not a git repository"));
}

#[test]
fn relocate_repo_rejects_pinned_collision() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let a = init_repo(td.path());
    let b = td.path().join("b");
    std::fs::create_dir_all(b.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(a.clone()).unwrap();
    wm.add_workspace_repo(b.clone()).unwrap();

    // Moving `a` onto `b`'s already-pinned path is refused, not silently merged.
    let err = wm.relocate_repo(&a, &b).unwrap_err();
    assert!(err.to_string().contains("already pinned"));
}

#[test]
fn remove_repo_leaves_agents_alone() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo.clone()).unwrap();

    let repo_str = repo.to_str().unwrap();
    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo(repo_str),
        "".into(),
    );
    wm.add_agent(&mut rec).unwrap();
    wm.remove_workspace_repo(&repo).unwrap();
    let cur = wm.current().unwrap();
    // The repo record is deleted, but the agent remains (its checkout
    // may reference a now-deleted repo — that's fine, the sidebar
    // union logic handles it).
    assert_eq!(cur.agents.len(), 1);
}

#[test]
fn attach_repo_creates_multi_repo_project() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let a = init_repo(td.path());
    let b = td.path().join("b");
    std::fs::create_dir_all(b.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(a.clone()).unwrap();
    let cur = wm.current().unwrap();
    let project_id = cur.projects[0].project_id.clone();

    let outcome = wm.attach_repo_to_project(&project_id, &b).unwrap();
    assert!(matches!(outcome, AttachOutcome::Inserted { .. }));
    let cur = wm.current().unwrap();
    assert_eq!(cur.repos.len(), 2);
    assert!(
        cur.projects.iter().all(|p| p.project_id == project_id),
        "both repos share the project"
    );

    // Re-attaching the same path is a no-op, not an error.
    let outcome = wm.attach_repo_to_project(&project_id, &b).unwrap();
    assert!(matches!(outcome, AttachOutcome::AlreadyAttached));
    assert_eq!(wm.current().unwrap().repos.len(), 2);

    // Undoing an insert removes exactly the inserted row.
    let outcome = wm
        .attach_repo_to_project(&project_id, &td.path().join("c"))
        .unwrap();
    wm.undo_attach(&outcome).unwrap();
    assert_eq!(wm.current().unwrap().repos.len(), 2);
}

#[test]
fn attach_repo_moves_empty_project_and_drops_it() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let a = init_repo(td.path());
    let b = td.path().join("b");
    std::fs::create_dir_all(b.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(a.clone()).unwrap();
    wm.add_workspace_repo(b.clone()).unwrap();
    let cur = wm.current().unwrap();
    let pid_a = cur
        .projects
        .iter()
        .find(|p| p.path == a)
        .unwrap()
        .project_id
        .clone();
    let pid_b = cur
        .projects
        .iter()
        .find(|p| p.path == b)
        .unwrap()
        .project_id
        .clone();
    assert_ne!(pid_a, pid_b);

    // `b` has no agents/runs, so it folds into `a`'s project and its own
    // now-empty project row is removed.
    let outcome = wm.attach_repo_to_project(&pid_a, &b).unwrap();
    let cur = wm.current().unwrap();
    assert!(cur.projects.iter().all(|p| p.project_id == pid_a));
    let count: i64 = db
        .lock()
        .query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "emptied source project row dropped");

    // Undoing the move restores the repo's source project — including the
    // dropped project row, verbatim.
    assert!(matches!(
        outcome,
        AttachOutcome::Moved {
            dropped_source: Some(_),
            ..
        }
    ));
    wm.undo_attach(&outcome).unwrap();
    let cur = wm.current().unwrap();
    assert_eq!(
        cur.projects
            .iter()
            .find(|p| p.path == b)
            .unwrap()
            .project_id,
        pid_b
    );
    let count: i64 = db
        .lock()
        .query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2, "dropped source project row restored");
}

#[test]
fn attach_repo_refuses_project_with_agents() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let a = init_repo(td.path());
    let b = td.path().join("b");
    std::fs::create_dir_all(b.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(a.clone()).unwrap();
    wm.add_workspace_repo(b.clone()).unwrap();
    let cur = wm.current().unwrap();
    let pid_a = cur
        .projects
        .iter()
        .find(|p| p.path == a)
        .unwrap()
        .project_id
        .clone();

    let mut rec = new_agent_record(
        "yosemite".into(),
        "a".into(),
        "claude".into(),
        mk_repo(b.to_str().unwrap()),
        "".into(),
    );
    wm.add_agent(&mut rec).unwrap();

    let err = wm.attach_repo_to_project(&pid_a, &b).unwrap_err();
    assert!(err.to_string().contains("agents or workflow runs"));

    // A rejected attach must not have changed anything (transaction
    // rolled back): `b` still belongs to its own project.
    let cur = wm.current().unwrap();
    assert_ne!(
        cur.projects
            .iter()
            .find(|p| p.path == b)
            .unwrap()
            .project_id,
        pid_a
    );

    // Attaching to a project that no longer exists fails without a row.
    let err = wm
        .attach_repo_to_project("gone", &td.path().join("c"))
        .unwrap_err();
    assert!(err.to_string().contains("project not found"));
    assert_eq!(wm.current().unwrap().repos.len(), 2);
}

#[test]
fn detach_repo_guards() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let a = init_repo(td.path());
    let b = td.path().join("b");
    std::fs::create_dir_all(b.join(".git")).unwrap();

    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(a.clone()).unwrap();
    let project_id = wm.current().unwrap().projects[0].project_id.clone();

    // Last repo can't be detached.
    let err = wm.detach_repo_from_project(&project_id, &a).unwrap_err();
    assert!(err.to_string().contains("at least one repository"));

    // A freshly attached, unused repo detaches cleanly.
    wm.attach_repo_to_project(&project_id, &b).unwrap();
    let cur = wm.detach_repo_from_project(&project_id, &b).unwrap();
    assert_eq!(cur.repos.len(), 1);

    // A repo with an agent checkout is protected from the FK cascade.
    wm.attach_repo_to_project(&project_id, &b).unwrap();
    let mut rec = new_agent_record(
        "dolomites".into(),
        "a".into(),
        "claude".into(),
        mk_repo(b.to_str().unwrap()),
        "".into(),
    );
    wm.add_agent(&mut rec).unwrap();
    let err = wm.detach_repo_from_project(&project_id, &b).unwrap_err();
    assert!(err.to_string().contains("used by existing agents"));
}

#[test]
fn repo_label_round_trip_and_clear() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(repo.clone()).unwrap();

    let cur = wm.set_repo_label(&repo, "  Frontend  ").unwrap();
    assert_eq!(cur.projects[0].label.as_deref(), Some("Frontend"));

    // Blank clears back to the basename fallback (label = None).
    let cur = wm.set_repo_label(&repo, "   ").unwrap();
    assert_eq!(cur.projects[0].label, None);

    let err = wm.set_repo_label(&td.path().join("nope"), "x").unwrap_err();
    assert!(err.to_string().contains("repo not found"));
}

#[test]
fn custom_agent_instructions_and_id_round_trip() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "shasta".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    rec.instructions = Some("You are the Reviewer. Be terse.".into());
    rec.custom_agent_id = Some("ca-reviewer".into());
    wm.add_agent(&mut rec).unwrap();

    // Read back via load_agent (single-row path)…
    let loaded = wm.agent(&id).unwrap();
    assert_eq!(
        loaded.instructions.as_deref(),
        Some("You are the Reviewer. Be terse.")
    );
    assert_eq!(loaded.custom_agent_id.as_deref(), Some("ca-reviewer"));

    // …and via the full list (query_all_agents path).
    let listed = wm
        .current()
        .unwrap()
        .agents
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    assert_eq!(listed.custom_agent_id.as_deref(), Some("ca-reviewer"));

    // A plain built-in spawn leaves both columns null.
    let mut plain = new_agent_record(
        "tahoe".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let plain_id = plain.id.clone();
    wm.add_agent(&mut plain).unwrap();
    let plain_loaded = wm.agent(&plain_id).unwrap();
    assert_eq!(plain_loaded.instructions, None);
    assert_eq!(plain_loaded.custom_agent_id, None);
}

#[test]
fn handoff_context_round_trips_separately_from_the_brief() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    // A session continuing a conversation persists the user brief and its
    // handoff context in separate columns; both survive a round-trip, distinct.
    let mut rec = new_agent_record(
        "rainier".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    rec.instructions = Some("Be terse.".into());
    wm.add_agent(&mut rec).unwrap();
    assert_eq!(wm.agent(&id).unwrap().handoff_context, None);

    // Written once the spawn has summarized, onto the current session.
    wm.set_handoff_context(&id, "Goal: ship the fork UI")
        .unwrap();

    // Single-row path (load_agent → map_agent_row).
    let loaded = wm.agent(&id).unwrap();
    assert_eq!(loaded.instructions.as_deref(), Some("Be terse."));
    assert_eq!(
        loaded.handoff_context.as_deref(),
        Some("Goal: ship the fork UI")
    );

    // Full-list path (query_all_agents → map_agent_row) decodes it too.
    let listed = wm
        .current()
        .unwrap()
        .agents
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    assert_eq!(
        listed.handoff_context.as_deref(),
        Some("Goal: ship the fork UI")
    );

    // A workspace without a session has nowhere to put one.
    assert!(wm.set_handoff_context("nonesuch", "x").is_err());
}

#[test]
fn run_owned_agents_are_hidden_from_the_workspace_list() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "step task".into(),
    );
    let id = rec.id.clone();
    rec.owner_run_id = Some("run-1".into());
    wm.add_agent(&mut rec).unwrap();

    // Hidden from the sidebar list…
    assert!(wm.current().unwrap().agents.iter().all(|a| a.id != id));
    // …but still loadable by id for the workflow engine.
    assert_eq!(
        wm.agent(&id).unwrap().owner_run_id.as_deref(),
        Some("run-1")
    );
}

/// A purpose-tagged workspace (the Roadmap PM chat) is hidden from the sidebar
/// exactly like a run-owned one, stays addressable by id so its chat surface
/// works, and is listed — newest first — by the surface that owns it.
#[test]
fn purpose_tagged_chats_are_hidden_from_the_sidebar_but_listed_by_their_surface() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut chat = new_agent_record(
        "shasta".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "shape the roadmap".into(),
    );
    chat.purpose = Some(PURPOSE_ROADMAP_PM.to_string());
    let chat_id = chat.id.clone();
    wm.add_agent(&mut chat).unwrap();
    let project_id = wm.agent(&chat_id).unwrap().project_id;

    // A second chat, created after the first: the picker opens on the newest.
    let mut newer = new_agent_record(
        "tahoma".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r"),
        "another thread".into(),
    );
    newer.purpose = Some(PURPOSE_ROADMAP_PM.to_string());
    newer.created_at = chrono::Utc::now()
        .checked_add_signed(chrono::Duration::seconds(5))
        .unwrap()
        .to_rfc3339();
    let newer_id = newer.id.clone();
    wm.add_agent(&mut newer).unwrap();

    // An ordinary agent in the same project, which the sidebar does show.
    let mut plain = new_agent_record(
        "rainier".into(),
        "c".into(),
        "claude".into(),
        mk_repo("/r"),
        "build it".into(),
    );
    let plain_id = plain.id.clone();
    wm.add_agent(&mut plain).unwrap();

    let sidebar = wm.current().unwrap().agents;
    assert!(
        sidebar.iter().any(|a| a.id == plain_id),
        "a normal agent still lists"
    );
    assert!(
        sidebar.iter().all(|a| a.id != chat_id && a.id != newer_id),
        "PM chats must not reach the sidebar"
    );

    // Reachable by id — transcripts, sends and resumes all address it this way.
    assert_eq!(
        wm.agent(&chat_id).unwrap().purpose.as_deref(),
        Some(PURPOSE_ROADMAP_PM)
    );

    let listed: Vec<String> = wm
        .chats_for_project(&project_id, PURPOSE_ROADMAP_PM)
        .into_iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(
        listed,
        vec![newer_id, chat_id],
        "the owning surface lists only its own chats, newest first"
    );
}

#[test]
fn skill_and_mcp_snapshots_round_trip() {
    use crate::agent_profile::{McpServerSnapshot, SkillSnapshot};

    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "rainier".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    rec.skills = vec![SkillSnapshot {
        name: "Code Review".into(),
        description: "how we review".into(),
        body: "# Review\nBe thorough.".into(),
    }];
    rec.mcp_servers = vec![McpServerSnapshot {
        name: "GitHub".into(),
        transport: "stdio".into(),
        command: "npx".into(),
        args: vec!["-y".into(), "gh-mcp".into()],
        env: vec![("TOKEN".into(), "t".into())],
        ..Default::default()
    }];
    wm.add_agent(&mut rec).unwrap();

    let loaded = wm.agent(&id).unwrap();
    assert_eq!(loaded.skills, rec.skills);
    assert_eq!(loaded.mcp_servers, rec.mcp_servers);

    // A plain spawn keeps both columns NULL → empty vecs.
    let mut plain = new_agent_record(
        "hood".into(),
        "b".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let plain_id = plain.id.clone();
    wm.add_agent(&mut plain).unwrap();
    let plain_loaded = wm.agent(&plain_id).unwrap();
    assert!(plain_loaded.skills.is_empty());
    assert!(plain_loaded.mcp_servers.is_empty());
}

#[test]
fn pr_number_persists_and_resets_on_name_reuse() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    // Spawn an agent named "denali" and record a PR number for it.
    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    // No PR until one is recorded.
    assert_eq!(wm.agent(&id).unwrap().repos[0].pr_number, None);
    wm.set_repo_pr_number(&id, &subdir, 42, PrOpened::default())
        .unwrap();
    assert_eq!(wm.agent(&id).unwrap().repos[0].pr_number, Some(42));

    // Deleting the agent drops its checkout row. A future agent that reuses
    // the same name (and therefore the same branch) starts with no PR — so
    // it can't resolve to the deleted agent's now-merged PR. This is the
    // crux of binding PR identity to the checkout row, not the branch name.
    wm.remove_agent(&id).unwrap();
    let mut reused = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let reused_id = reused.id.clone();
    wm.add_agent(&mut reused).unwrap();
    assert_eq!(wm.agent(&reused_id).unwrap().repos[0].pr_number, None);
}

/// The base a checkout is reviewed against follows its focused PR: a PR opened
/// against a branch other than the spawn base (a stack) moves every base-keyed
/// reader (ahead/behind, "rebase onto", the `update-branch` fetch) to that
/// branch, a retarget moves it again, and refocusing an earlier PR brings its
/// base back. The spawn base (`parent_branch`) and the fork point (`base_sha`)
/// are never rewritten — they record where the checkout was cut — so the push
/// guard still knows the branch the workspace did not create.
#[test]
fn recorded_base_follows_the_focused_prs_base() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        TrackedRepo {
            parent_branch: Some("main".into()),
            ..mk_repo("/r")
        },
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();
    wm.set_repo_base_sha(&id, &subdir, "cafebabe").unwrap();
    let repo = |wm: &WorkspaceManager| wm.agent(&id).unwrap().repos.remove(0);
    assert_eq!(repo(&wm).recorded_base(), Some("main"));

    // PR 42 targets the spawn base; PR 43 is stacked on 42's branch.
    let opened = |branch: &'static str, base: &'static str| PrOpened {
        url: "",
        title: "",
        branch: Some(branch),
        base: Some(base),
    };
    wm.set_repo_pr_number(&id, &subdir, 42, opened("feat/a", "main"))
        .unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("main"));
    wm.set_repo_pr_number(&id, &subdir, 43, opened("feat/b", "feat/a"))
        .unwrap();
    let stacked = repo(&wm);
    assert_eq!(stacked.recorded_base(), Some("feat/a"));
    assert_eq!(stacked.parent_branch.as_deref(), Some("main"));
    assert_eq!(stacked.base_sha.as_deref(), Some("cafebabe"));

    // A fetch that doesn't report the base keeps the known one; one that does
    // (a retarget made on GitHub, a row from before the column) replaces it.
    let fetched = |base: Option<&str>| crate::github::PrState {
        number: 43,
        url: "u43".into(),
        title: "feat: b".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: None,
        merged_at: None,
        branch: None,
        base: base.map(str::to_string),
    };
    wm.record_repo_pr(&id, &subdir, &fetched(None)).unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("feat/a"));
    wm.record_repo_pr(&id, &subdir, &fetched(Some("staging")))
        .unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("staging"));

    // A `pr_edit` retarget is keyed by number: of a PR other than the focused
    // one it steers nothing; of the focused one it moves the base.
    wm.set_pr_base(&id, &subdir, 42, "release/1").unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("staging"));
    wm.set_pr_base(&id, &subdir, 43, "develop").unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("develop"));

    // Refocusing the first PR brings its base back.
    wm.set_focused_pr(&id, &subdir, 42).unwrap().unwrap();
    assert_eq!(repo(&wm).recorded_base(), Some("release/1"));
}

/// The branches a checkout created on origin accumulate — a later branch does
/// not replace an earlier one the way `worktrees.branch` does — and are
/// recorded once each, per checkout.
#[test]
fn owned_branches_accumulate_per_checkout() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();
    assert!(wm.owned_branches(&id, &subdir).unwrap().is_empty());

    for branch in ["feat/a", "feat/b", "feat/a"] {
        wm.record_owned_branch(&id, &subdir, branch).unwrap();
        wm.set_repo_branch(&id, &subdir, branch).unwrap();
    }
    assert_eq!(
        wm.owned_branches(&id, &subdir).unwrap(),
        ["feat/a", "feat/b"]
    );
    assert_eq!(
        wm.agent(&id).unwrap().repos[0].branch.as_deref(),
        Some("feat/a"),
        "the current branch is still the last one materialized"
    );
    assert!(
        wm.owned_branches(&id, "other").unwrap().is_empty(),
        "another checkout of the workspace owns its own branches"
    );

    // Removing the workspace drops its branches with it.
    wm.remove_agent(&id).unwrap();
    assert!(wm.owned_branches(&id, &subdir).unwrap().is_empty());
}

/// Log `pr` into the checkout's set and bind it — what `create_pr` and an
/// adoption do (`supervisor::bind_pr_snapshot`).
fn bind(wm: &WorkspaceManager, id: &str, subdir: &str, pr: &crate::github::PrState) {
    wm.record_repo_pr(id, subdir, pr).unwrap();
    wm.set_focused_pr(id, subdir, pr.number).unwrap().unwrap();
}

/// A checkout accumulates every PR it has held, not just the current binding:
/// a workspace that keeps working after a merge opens follow-ups, and the
/// merged PR's identity is cleared off the `worktrees` row when the next one
/// binds. The history log is what keeps it — the Git panel's PR switcher and
/// the Pulse "PRs opened" series both read it.
#[test]
fn pr_history_accumulates_across_rebinds() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    assert!(
        wm.repo_pr_history(&id, &subdir).unwrap().is_empty(),
        "a fresh checkout has proposed nothing"
    );

    let first_open = crate::github::PrState {
        number: 42,
        url: "https://github.com/o/r/pull/42".into(),
        title: "feat: first".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Mergeable,
        opened_at: Some(1_000),
        merged_at: None,
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &first_open);

    // The same PR merging updates its row in place rather than adding one.
    let first_merged = crate::github::PrState {
        state: crate::github::PrStatus::Merged,
        opened_at: None, // a payload that omits it must not erase the stamp
        merged_at: Some(2_000),
        ..first_open.clone()
    };
    wm.record_repo_pr(&id, &subdir, &first_merged).unwrap();
    let history = wm.repo_pr_history(&id, &subdir).unwrap();
    assert_eq!(history.len(), 1, "one PR seen twice is one row");
    assert!(matches!(history[0].state, crate::github::PrStatus::Merged));
    assert_eq!(
        history[0].opened_at,
        Some(1_000),
        "COALESCE keeps the stamp"
    );
    assert_eq!(history[0].merged_at, Some(2_000));

    // A follow-up PR binds. The worktrees row moves on; history keeps both.
    let second = crate::github::PrState {
        number: 43,
        url: "https://github.com/o/r/pull/43".into(),
        title: "feat: second".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Mergeable,
        opened_at: Some(3_000),
        merged_at: None,
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &second);

    let history = wm.repo_pr_history(&id, &subdir).unwrap();
    assert_eq!(history.len(), 2);
    // Newest number first, so the panel's strip reads most-recent-first.
    assert_eq!(history[0].number, 43);
    assert_eq!(history[1].number, 42);
    assert_eq!(history[1].title, "feat: first");
    assert!(
        matches!(history[1].state, crate::github::PrStatus::Merged),
        "the merged PR keeps its own state, not the follow-up's"
    );
    assert_eq!(
        history[1].url, "https://github.com/o/r/pull/42",
        "each row keeps its own url — the bug that made a follow-up link to the merged PR"
    );
    // The current binding is unchanged by history-keeping.
    assert_eq!(wm.agent(&id).unwrap().repos[0].pr_number, Some(43));
}

/// History is per checkout: one repo of a multi-repo agent can't see another's
/// PRs, and neither can a different agent.
#[test]
fn pr_history_is_scoped_to_its_checkout() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    let pr = crate::github::PrState {
        number: 42,
        url: "u".into(),
        title: "t".into(),
        state: crate::github::PrStatus::Merged,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: Some(1_000),
        merged_at: Some(2_000),
        branch: None,
        base: None,
    };
    wm.record_repo_pr(&id, &subdir, &pr).unwrap();

    assert_eq!(wm.repo_pr_history(&id, &subdir).unwrap().len(), 1);
    assert!(
        wm.repo_pr_history(&id, "other-repo").unwrap().is_empty(),
        "a sibling checkout has its own history"
    );
    assert!(
        wm.repo_pr_history("ag-other", &subdir).unwrap().is_empty(),
        "another agent's checkout has its own history"
    );
}

/// A checkout holds a set of PRs with one focused. Refreshing a set member
/// must not move the focus (the sweep refreshes every open PR each tick), and
/// focus only moves to a PR already in the set, carrying that PR's own snapshot.
#[test]
fn pr_set_members_refresh_without_stealing_focus() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    let first = crate::github::PrState {
        number: 42,
        url: "https://github.com/o/r/pull/42".into(),
        title: "feat: first".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: Some(1_000),
        merged_at: None,
        branch: Some("feat/first".into()),
        base: None,
    };
    bind(&wm, &id, &subdir, &first);
    // A sub-agent opens a second PR from the same checkout; it takes the focus.
    wm.set_repo_pr_number(
        &id,
        &subdir,
        43,
        PrOpened {
            url: "u43",
            title: "feat: second",
            branch: Some("feat/second"),
            base: None,
        },
    )
    .unwrap();
    assert_eq!(
        wm.focused_pr_branch(&id, &subdir).unwrap().as_deref(),
        Some("feat/second")
    );

    // The sweep refreshes #42 from a payload without a branch: its row moves,
    // the binding doesn't, and the known branch survives.
    let refreshed = crate::github::PrState {
        title: "feat: first (renamed)".into(),
        branch: None,
        ..first.clone()
    };
    wm.record_repo_pr(&id, &subdir, &refreshed).unwrap();
    assert_eq!(wm.agent(&id).unwrap().repos[0].pr_number, Some(43));

    let sets = wm.all_pr_sets().unwrap();
    let set = &sets[&(id.clone(), subdir.clone())];
    assert_eq!(set.iter().map(|p| p.number).collect::<Vec<_>>(), [43, 42]);
    assert_eq!(set[1].title, "feat: first (renamed)");
    assert_eq!(set[1].branch.as_deref(), Some("feat/first"));

    // Focus moves within the set, snapshot and all.
    let focused = wm.set_focused_pr(&id, &subdir, 42).unwrap().unwrap();
    assert_eq!(focused.number, 42);
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(42));
    assert_eq!(repo.pr_title.as_deref(), Some("feat: first (renamed)"));
    assert_eq!(repo.pr_state.as_deref(), Some("open"));
    // A delegation about the focused PR names its branch, which the refresh
    // without one did not erase.
    assert_eq!(
        wm.focused_pr_branch(&id, &subdir).unwrap().as_deref(),
        Some("feat/first")
    );

    // …and never outside it.
    assert!(wm.set_focused_pr(&id, &subdir, 99).unwrap().is_none());
    assert_eq!(wm.agent(&id).unwrap().repos[0].pr_number, Some(42));

    // A fetch of #43 that was in flight across the focus change lands: it
    // refreshes #43's row and leaves the focus — and its snapshot — alone.
    let late = crate::github::PrState {
        number: 43,
        url: "u43".into(),
        title: "feat: second (late)".into(),
        state: crate::github::PrStatus::Closed,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: None,
        merged_at: None,
        branch: None,
        base: None,
    };
    wm.record_repo_pr(&id, &subdir, &late).unwrap();
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(42), "a refresh never moves the focus");
    assert_eq!(repo.pr_title.as_deref(), Some("feat: first (renamed)"));
    assert_eq!(repo.pr_state.as_deref(), Some("open"));

    // A refresh of the focused PR keeps the binding's snapshot current.
    let merged = crate::github::PrState {
        state: crate::github::PrStatus::Merged,
        merged_at: Some(2_000),
        ..refreshed.clone()
    };
    wm.record_repo_pr(&id, &subdir, &merged).unwrap();
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(42));
    assert_eq!(repo.pr_state.as_deref(), Some("merged"));

    // An archived workspace's PRs are nobody's to sweep.
    wm.begin_archive(&id).unwrap();
    assert!(wm.all_pr_sets().unwrap().is_empty());
}

/// A successful PR fetch persists the full snapshot (number, url, title,
/// state, times) and it loads back on the repo record — the database copy
/// the UI falls back to when GitHub or the checkout is unavailable. A
/// later fetch that omits times must not erase the earlier-observed ones.
#[test]
fn pr_snapshot_persists_and_loads() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    let open = crate::github::PrState {
        number: 42,
        url: "https://github.com/o/r/pull/42".into(),
        title: "feat: thing".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Mergeable,
        opened_at: Some(1_000),
        merged_at: None,
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &open);
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(42));
    assert_eq!(
        repo.pr_url.as_deref(),
        Some("https://github.com/o/r/pull/42")
    );
    assert_eq!(repo.pr_title.as_deref(), Some("feat: thing"));
    assert_eq!(repo.pr_state.as_deref(), Some("open"));

    // Merge lands; a payload without opened_at keeps the earlier value.
    let merged = crate::github::PrState {
        state: crate::github::PrStatus::Merged,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: None,
        merged_at: Some(2_000),
        branch: None,
        ..open
    };
    wm.record_repo_pr(&id, &subdir, &merged).unwrap();
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_state.as_deref(), Some("merged"));
    let conn = db.lock();
    let (opened, merged_at): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT pr_opened_at, pr_merged_at FROM worktrees WHERE workspace_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        opened,
        Some(1_000),
        "COALESCE must keep the earlier opened_at"
    );
    assert_eq!(merged_at, Some(2_000));
}

/// A merged PR doesn't end the workspace: the agent keeps working in the same
/// worktree and opens a follow-up PR. Binding that new number must replace the
/// merged PR's display snapshot and stamps with the new PR's own row, or
/// `resolve_pr_state` short-circuits the inherited `merged` state and renders
/// "merged #<new>" — with the previous PR's url and title — with no fetch left
/// to correct it.
#[test]
fn binding_a_follow_up_pr_takes_its_own_snapshot() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    let merged = crate::github::PrState {
        number: 42,
        url: "https://github.com/o/r/pull/42".into(),
        title: "feat: first".into(),
        state: crate::github::PrStatus::Merged,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: Some(1_000),
        merged_at: Some(2_000),
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &merged);

    // Re-binding the SAME number is the ordinary path — it must keep the
    // snapshot, so a poll never blanks a badge it just confirmed.
    wm.set_repo_pr_number(&id, &subdir, 42, PrOpened::default())
        .unwrap();
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_state.as_deref(), Some("merged"));
    assert_eq!(repo.pr_title.as_deref(), Some("feat: first"));

    // The agent opens a follow-up PR (the delegated `open_pr` path, which binds
    // a number and nothing else).
    wm.set_repo_pr_number(
        &id,
        &subdir,
        43,
        PrOpened {
            url: "https://github.com/o/r/pull/43",
            title: "feat: second",
            branch: Some("feat/second"),
            base: None,
        },
    )
    .unwrap();
    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(43));
    // The bind logs the PR into the checkout's set straight away, so the sweep
    // watches it before any fetch has run — and the merged one stays merged.
    let history = wm.repo_pr_history(&id, &subdir).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].number, 43);
    assert_eq!(history[0].state, crate::github::PrStatus::Open);
    assert_eq!(history[0].title, "feat: second");
    assert_eq!(history[0].branch.as_deref(), Some("feat/second"));
    assert_eq!(history[1].state, crate::github::PrStatus::Merged);
    assert_eq!(
        repo.pr_state.as_deref(),
        Some("open"),
        "the new PR must not inherit 'merged' — that state is served with no network"
    );
    assert_eq!(
        repo.pr_url.as_deref(),
        Some("https://github.com/o/r/pull/43"),
        "never the previous PR's url"
    );
    assert_eq!(repo.pr_title.as_deref(), Some("feat: second"));
    let conn = db.lock();
    let (opened, merged_at): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT pr_opened_at, pr_merged_at FROM worktrees WHERE workspace_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(opened, None);
    assert_eq!(
        merged_at, None,
        "an open PR carrying the previous PR's merge stamp reads as already landed"
    );
}

/// The direct in-app path (`create_pr` → `bind_pr_snapshot`) opens a follow-up
/// PR without going through `set_repo_pr_number`, so the times must not carry
/// across the identity change either.
#[test]
fn a_follow_up_snapshot_does_not_inherit_the_previous_merge_stamp() {
    let db = test_db();
    let wm = WorkspaceManager::new(db.clone());
    seed_repo(&db, "/r");

    let mut rec = new_agent_record(
        "denali".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "task".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();
    let subdir = wm.agent(&id).unwrap().repos[0].subdir.clone();

    let merged = crate::github::PrState {
        number: 42,
        url: "https://github.com/o/r/pull/42".into(),
        title: "feat: first".into(),
        state: crate::github::PrStatus::Merged,
        mergeable: crate::github::MergeableState::Unknown,
        opened_at: Some(1_000),
        merged_at: Some(2_000),
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &merged);

    let follow_up = crate::github::PrState {
        number: 43,
        url: "https://github.com/o/r/pull/43".into(),
        title: "feat: second".into(),
        state: crate::github::PrStatus::Open,
        mergeable: crate::github::MergeableState::Mergeable,
        opened_at: Some(3_000),
        merged_at: None,
        branch: None,
        base: None,
    };
    bind(&wm, &id, &subdir, &follow_up);

    let repo = wm.agent(&id).unwrap().repos[0].clone();
    assert_eq!(repo.pr_number, Some(43));
    assert_eq!(repo.pr_state.as_deref(), Some("open"));
    let conn = db.lock();
    let (opened, merged_at): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT pr_opened_at, pr_merged_at FROM worktrees WHERE workspace_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(opened, Some(3_000));
    assert_eq!(merged_at, None, "PR #43 is open, not merged at 2_000");
}

#[test]
fn agent_status_transitions() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo).unwrap();

    seed_repo(&db, "/r");
    let mut rec = new_agent_record(
        "test-id".into(),
        "a".into(),
        "claude".into(),
        mk_repo("/r"),
        "c".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();

    // Fresh agent derives Idle (no durable disposition, no live process).
    assert_eq!(wm.agent(&id).unwrap().status, AgentStatus::Idle);

    // Stopping stamps a durable disposition → derives Stopped.
    wm.update_agent_status(&id, AgentStatus::Stopped, None)
        .unwrap();
    assert_eq!(wm.agent(&id).unwrap().status, AgentStatus::Stopped);

    // Resuming clears the stop disposition → back to Idle.
    wm.update_agent_status(&id, AgentStatus::Running, None)
        .unwrap();
    assert_eq!(wm.agent(&id).unwrap().status, AgentStatus::Idle);

    // Recording an error surfaces as Error (no live process at rest).
    wm.update_agent_status(&id, AgentStatus::Error, Some("boom".into()))
        .unwrap();
    let a = wm.agent(&id).unwrap();
    assert_eq!(a.status, AgentStatus::Error);
    assert_eq!(a.last_error.as_deref(), Some("boom"));

    // Resuming again clears the error → back to Idle.
    wm.update_agent_status(&id, AgentStatus::Spawning, None)
        .unwrap();
    let a = wm.agent(&id).unwrap();
    assert_eq!(a.status, AgentStatus::Idle);
    assert!(a.last_error.is_none());
}

#[test]
fn archive_then_restore_roundtrip() {
    let db = test_db();
    seed_repo(&db, "/some/repo");
    let wm = WorkspaceManager::new(db);

    let mut rec = new_agent_record(
        "yosemite".into(),
        "yosemite".into(),
        "claude".into(),
        mk_repo("/some/repo"),
        "do the thing".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();

    // The mark alone archives the agent: it is hidden from the live list and
    // derives Stopped before any snapshot is written.
    wm.begin_archive(&id).unwrap();
    let marked = wm.agent(&id).unwrap();
    assert!(marked.archive.is_some());
    assert!(marked.repos.is_empty());
    assert_eq!(marked.status, AgentStatus::Stopped);

    let snapshots = vec![ArchivedRepoSnapshot {
        repo_path: PathBuf::from("/some/repo"),
        subdir: "repo".into(),
        branch_name: Some("feat/do-the-thing".into()),
        branch_tip_sha: Some("deadbeef".into()),
        parent_branch: Some("main".into()),
        parent_branch_sha: Some("cafebabe".into()),
        diff_stats: DiffStats {
            additions: 12,
            deletions: 3,
        },
    }];
    wm.finish_archive(&id, &snapshots, None).unwrap();

    let a = wm.agent(&id).unwrap();
    assert!(a.archive.is_some());
    assert!(a.repos.is_empty());
    assert_eq!(a.status, AgentStatus::Stopped);
    // session_id preserved so restore can re-attach claude
    assert!(a.session_id.is_some());

    let arch = a.archive.unwrap();
    assert_eq!(arch.repos.len(), 1);
    assert_eq!(arch.repos[0].branch_tip_sha.as_deref(), Some("deadbeef"));
    assert_eq!(arch.repos[0].diff_stats.additions, 12);
    assert_eq!(arch.repos[0].diff_stats.deletions, 3);
    assert_eq!(arch.diff_stats.additions, 12);
    assert_eq!(arch.diff_stats.deletions, 3);

    // Restore puts repos back and clears the archived/stopped
    // disposition, so the record derives Idle. (The supervisor's
    // restore path then drives the live spawn separately.)
    let restored = vec![TrackedRepo {
        repo_path: PathBuf::from("/some/repo"),
        subdir: "repo".into(),
        branch: Some("feat/do-the-thing".into()),
        parent_branch: Some("main".into()),
        pr_base: None,
        base_sha: None,
        pr_number: None,
        pr_url: None,
        pr_title: None,
        pr_state: None,
        label: None,
        adopted_checkout: None,
    }];
    wm.restore_agent(&id, restored).unwrap();
    let a = wm.agent(&id).unwrap();
    assert!(a.archive.is_none());
    assert_eq!(a.repos.len(), 1);
    assert_eq!(a.status, AgentStatus::Idle);
}

/// The audit trail behind archive's two writes: `begin_archive` leaves the
/// completion columns empty (an archive that never finishes stays visibly
/// unfinished), `finish_archive` stamps the completion time and any cleanup
/// error, and restore wipes both so a later re-archive measures afresh.
#[test]
fn archive_trace_records_completion_and_error() {
    let db = test_db();
    seed_repo(&db, "/some/repo");
    let wm = WorkspaceManager::new(db.clone());

    let mut rec = new_agent_record(
        "yosemite".into(),
        "yosemite".into(),
        "claude".into(),
        mk_repo("/some/repo"),
        "".into(),
    );
    let id = rec.id.clone();
    wm.add_agent(&mut rec).unwrap();

    let trace = |id: &str| -> (Option<i64>, Option<i64>, Option<String>) {
        db.lock()
            .query_row(
                "SELECT archived_at, archive_completed_at, archive_error
                 FROM workspaces WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };

    wm.begin_archive(&id).unwrap();
    let (archived, completed, error) = trace(&id);
    assert!(archived.is_some());
    assert_eq!(completed, None, "the mark alone must not read as finished");
    assert_eq!(error, None);

    wm.finish_archive(&id, &[], Some("repo: teardown: busy"))
        .unwrap();
    let (archived_after, completed, error) = trace(&id);
    assert_eq!(
        archived_after, archived,
        "finish must not move the click time"
    );
    assert!(completed.is_some_and(|c| c >= archived.unwrap()));
    assert_eq!(error.as_deref(), Some("repo: teardown: busy"));
    // A recorded cleanup failure doesn't un-archive anything.
    assert!(wm.agent(&id).unwrap().archive.is_some());

    wm.restore_agent(&id, vec![mk_repo("/some/repo")]).unwrap();
    assert_eq!(trace(&id), (None, None, None));

    // Re-archiving starts a clean measurement.
    wm.begin_archive(&id).unwrap();
    let (_, completed, error) = trace(&id);
    assert_eq!((completed, error), (None, None));
}

#[test]
fn archived_agents_survive_reload_without_reconcile() {
    let db = test_db();
    seed_repo(&db, "/r");

    {
        let wm = WorkspaceManager::new(db.clone());
        let mut rec = new_agent_record(
            "yosemite".into(),
            "yosemite".into(),
            "claude".into(),
            mk_repo("/r"),
            "".into(),
        );
        let id = rec.id.clone();
        wm.add_agent(&mut rec).unwrap();
        wm.begin_archive(&id).unwrap();
    }

    // Second instance — archived agent should stay archived.
    let wm2 = WorkspaceManager::new(db);
    let cur = wm2.current().unwrap();
    assert_eq!(cur.agents.len(), 1);
    assert!(cur.agents[0].archive.is_some());
    assert_eq!(cur.agents[0].status, AgentStatus::Stopped);
}

// ── session event log ─────────────────────────────────────────────────

/// Seed a minimal workspace+session row for a claude agent and return
/// (workspace_id, wm).
pub(crate) fn make_workspace_with_session(
    db: &Arc<Mutex<Connection>>,
) -> (String, WorkspaceManager) {
    make_workspace_with_session_for(db, "claude")
}

/// As [`make_workspace_with_session`], for an agent of a given provider — so a
/// caller can drive the provider's own transcript reader off a stored record.
pub(crate) fn make_workspace_with_session_for(
    db: &Arc<Mutex<Connection>>,
    provider: &str,
) -> (String, WorkspaceManager) {
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let repo_str = repo.to_str().unwrap().to_string();
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo.clone()).unwrap();

    let mut rec = new_agent_record(
        uuid::Uuid::new_v4().to_string(),
        "evt-test".into(),
        provider.into(),
        TrackedRepo {
            repo_path: repo,
            subdir: "repo".into(),
            branch: None,
            parent_branch: None,
            pr_base: None,
            base_sha: None,
            pr_number: None,
            pr_url: None,
            pr_title: None,
            pr_state: None,
            label: None,
            adopted_checkout: None,
        },
        "task".into(),
    );
    // add_agent needs the repo pre-seeded in repos; add_workspace_repo
    // handles that above. But we also need the repo in the repos table
    // for the checkout join — seed it explicitly so the lookup succeeds.
    seed_repo_path(db, &repo_str);
    wm.add_agent(&mut rec).unwrap();
    let id = rec.id.clone();
    (id, wm)
}

fn seed_repo_path(db: &Arc<Mutex<Connection>>, repo_path: &str) {
    // No-op if already there; used to guarantee the row exists for the
    // checkout FK before add_agent runs the lookup.
    let conn = db.lock();
    let path = std::path::Path::new(repo_path);
    let project_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let project_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![project_id, project_name, now_millis()],
    )
    .unwrap();
    let pid: String = conn
        .query_row(
            "SELECT id FROM projects WHERE name = ?1",
            [project_name],
            |row| row.get(0),
        )
        .unwrap();
    let repo_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO repos (id, project_id, path, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![repo_id, pid, repo_path, now_millis()],
    )
    .unwrap();
}

// ── session record store (canonical) ──────────────────────────────────

#[test]
fn append_and_read_session_records_roundtrip() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    let body = serde_json::json!({"role": "user", "content": "hello"});
    let inserted = wm
        .append_session_records(
            &ws_id,
            "claude",
            "transcript",
            Some("1.2.3"),
            &[("uuid-1", &body)],
        )
        .unwrap();
    assert_eq!(inserted, 1);

    let records = wm.read_session_records(&ws_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].provider, "claude");
    assert_eq!(records[0].source, "transcript");
    assert_eq!(records[0].native_id, "uuid-1");
    assert_eq!(records[0].agent_version.as_deref(), Some("1.2.3"));
    assert_eq!(records[0].body, body);
    assert_eq!(records[0].seq, 1);
}

#[test]
fn append_session_record_is_idempotent_on_native_id() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    let first = serde_json::json!({"n": 1});
    let dup = serde_json::json!({"n": 2});
    assert_eq!(
        wm.append_session_records(&ws_id, "pi", "transcript", None, &[("id-a", &first)])
            .unwrap(),
        1
    );
    // Same (session, native_id) — must be ignored, original body retained.
    assert_eq!(
        wm.append_session_records(&ws_id, "pi", "transcript", None, &[("id-a", &dup)])
            .unwrap(),
        0
    );

    let records = wm.read_session_records(&ws_id).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].body, first);
    assert_eq!(records[0].agent_version, None);
}

#[test]
fn append_session_records_batches_in_one_pass_and_is_idempotent() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    let a = serde_json::json!({"n": 1});
    let b = serde_json::json!({"n": 2});
    let c = serde_json::json!({"n": 3});

    // First batch: all three land, seq contiguous in order.
    let inserted = wm
        .append_session_records(
            &ws_id,
            "claude",
            "transcript",
            None,
            &[("id-a", &a), ("id-b", &b), ("id-c", &c)],
        )
        .unwrap();
    assert_eq!(inserted, 3);

    let records = wm.read_session_records(&ws_id).unwrap();
    assert_eq!(
        records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        records
            .iter()
            .map(|r| r.native_id.as_str())
            .collect::<Vec<_>>(),
        vec!["id-a", "id-b", "id-c"],
    );

    // Re-running with two already-stored + one new inserts only the new one,
    // and seq stays contiguous (ignored dups don't burn a seq).
    let d = serde_json::json!({"n": 4});
    let inserted = wm
        .append_session_records(
            &ws_id,
            "claude",
            "transcript",
            None,
            &[("id-b", &b), ("id-c", &c), ("id-d", &d)],
        )
        .unwrap();
    assert_eq!(inserted, 1);

    let records = wm.read_session_records(&ws_id).unwrap();
    assert_eq!(
        records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(records[3].native_id, "id-d");
    assert_eq!(records[3].body, d);
}

#[test]
fn ingest_offset_and_record_count_roundtrip() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    // Defaults before anything is ingested.
    assert_eq!(wm.session_ingest_offset(&ws_id).unwrap(), 0);
    assert_eq!(wm.session_record_count(&ws_id).unwrap(), 0);

    let a = serde_json::json!({"n": 1});
    let b = serde_json::json!({"n": 2});
    wm.append_session_records(
        &ws_id,
        "claude",
        "transcript",
        None,
        &[("x", &a), ("y", &b)],
    )
    .unwrap();
    // record_count tracks MAX(seq) — the start index for the next tail read.
    assert_eq!(wm.session_record_count(&ws_id).unwrap(), 2);

    wm.set_session_ingest_offset(&ws_id, 4096).unwrap();
    assert_eq!(wm.session_ingest_offset(&ws_id).unwrap(), 4096);
}

#[test]
fn session_records_seq_increments_in_order() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    let a = serde_json::json!({"a": 1});
    let b = serde_json::json!({"a": 2});
    wm.append_session_records(&ws_id, "pi", "transcript", None, &[("ln:0", &a)])
        .unwrap();
    wm.append_session_records(&ws_id, "pi", "transcript", None, &[("ln:1", &b)])
        .unwrap();

    let records = wm.read_session_records(&ws_id).unwrap();
    let seqs: Vec<i64> = records.iter().map(|r| r.seq).collect();
    assert_eq!(seqs, vec![1, 2]);
    assert_eq!(records[0].native_id, "ln:0");
    assert_eq!(records[1].native_id, "ln:1");
}

#[test]
fn read_session_records_empty_when_none() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    assert!(wm.read_session_records(&ws_id).unwrap().is_empty());
}

#[test]
fn append_session_record_to_workspace_with_no_session_is_noop() {
    let db = test_db();
    make_workspace_with_session(&db);
    let wm = WorkspaceManager::new(db.clone());
    // Unknown workspace id → no session → nothing inserted, read empty.
    let body = serde_json::json!({});
    let inserted = wm
        .append_session_records("no-such-ws", "claude", "transcript", None, &[("x", &body)])
        .unwrap();
    assert_eq!(inserted, 0);
    assert!(wm.read_session_records("no-such-ws").unwrap().is_empty());
}

// ── the current session ───────────────────────────────────────────────

#[test]
fn a_workspace_has_at_most_one_current_session() {
    let db = test_db();
    let (ws, _wm) = make_workspace_with_session(&db);
    let conn = db.lock();
    let second = conn.execute(
        "INSERT INTO sessions (id, workspace_id, created_at) VALUES ('s2', ?1, 0)",
        [&ws],
    );
    assert!(second.is_err(), "a second current session must be refused");
    conn.execute(
        "INSERT INTO sessions (id, workspace_id, superseded_at, created_at)
         VALUES ('old', ?1, 1, 0)",
        [&ws],
    )
    .expect("a superseded session sits beside the current one");
}

#[test]
fn a_superseded_session_is_invisible_to_current_session_reads() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    // Newer by created_at — the old `ORDER BY created_at DESC LIMIT 1` reads
    // would have picked it.
    db.lock()
        .execute(
            "INSERT INTO sessions (id, workspace_id, provider, superseded_at, created_at)
             VALUES ('old', ?1, 'codex', 1, 9999999999999)",
            [&ws],
        )
        .unwrap();

    let listed: Vec<_> = wm
        .current()
        .unwrap()
        .agents
        .into_iter()
        .filter(|r| r.id == ws)
        .collect();
    assert_eq!(listed.len(), 1, "one row per workspace");
    assert_eq!(listed[0].provider, "claude");
    assert_eq!(wm.agent(&ws).unwrap().provider, "claude");

    let body = serde_json::json!({"n": 1});
    wm.append_session_records(&ws, "claude", "transcript", None, &[("own", &body)])
        .unwrap();
    assert_eq!(wm.read_session_records(&ws).unwrap().len(), 1);
    assert_eq!(wm.session_record_count(&ws).unwrap(), 1);
    let old_records: i64 = db
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM transcripts.session_records WHERE session_id = 'old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old_records, 0, "writes land in the current session");

    wm.update_agent_model(&ws, Some("m")).unwrap();
    let old_model: Option<String> = db
        .lock()
        .query_row("SELECT model FROM sessions WHERE id = 'old'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(old_model, None, "updates touch only the current session");
    assert_eq!(wm.agent(&ws).unwrap().model.as_deref(), Some("m"));
}

#[test]
fn insert_and_read_user_turns_roundtrip() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    assert!(wm
        .insert_user_turn(&ws_id, "turn-1", "hello", &["/tmp/a.png".into()])
        .unwrap());

    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].turn_id, "turn-1");
    assert_eq!(turns[0].seq, 1);
    assert_eq!(turns[0].text, "hello");
    assert_eq!(turns[0].attachments, vec!["/tmp/a.png".to_string()]);
    assert_eq!(turns[0].native_id, None);
    // Timing is unset until the turn starts/ends.
    assert_eq!(turns[0].started_at, None);
    assert_eq!(turns[0].ended_at, None);
}

#[test]
fn user_turn_timing_start_then_end() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();

    // Start stamps started_at; end stamps ended_at on the open turn.
    wm.mark_user_turn_started("turn-1", 1000).unwrap();
    let started = wm.read_history_turns(&ws_id).unwrap()[0].started_at;
    assert_eq!(started, Some(1000));
    assert_eq!(wm.read_history_turns(&ws_id).unwrap()[0].ended_at, None);

    let closed = wm
        .mark_user_turn_ended(&ws_id, TurnOutcome::Completed)
        .unwrap()
        .expect("open turn closed");
    let turn = wm.read_history_turns(&ws_id).unwrap().remove(0);
    assert_eq!(turn.started_at, started, "start clock not reset by end");
    assert!(
        turn.ended_at >= turn.started_at,
        "ended_at after started_at"
    );
    assert_eq!(
        closed.duration_ms,
        turn.ended_at.unwrap() - turn.started_at.unwrap(),
        "duration_ms matches stored ended_at − started_at"
    );
    assert_eq!(closed.record_count, 0, "no records ingested in this test");
    assert_eq!(turn.outcome.as_deref(), Some("completed"));
}

#[test]
fn a_turn_outcome_is_unset_until_the_turn_ends() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();
    assert_eq!(wm.read_history_turns(&ws_id).unwrap()[0].outcome, None);
    wm.mark_user_turn_started("turn-1", 1000).unwrap();
    assert_eq!(wm.read_history_turns(&ws_id).unwrap()[0].outcome, None);
}

/// A row from before outcomes were recorded has a NULL column, the same as
/// one still in flight, and reads back as no outcome.
#[test]
fn a_legacy_turn_reads_with_no_outcome() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();
    db.lock()
        .execute(
            "UPDATE session_user_turns SET started_at = 1, ended_at = 2, outcome = NULL",
            [],
        )
        .unwrap();
    let turn = wm.read_history_turns(&ws_id).unwrap().remove(0);
    assert_eq!(turn.ended_at, Some(2));
    assert_eq!(turn.outcome, None);
}

#[test]
fn each_way_a_turn_ends_is_recorded_on_its_row() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    for (turn_id, outcome) in [
        ("t1", TurnOutcome::Completed),
        ("t2", TurnOutcome::Interrupted),
        ("t3", TurnOutcome::Failed),
    ] {
        wm.insert_user_turn(&ws_id, turn_id, turn_id, &[]).unwrap();
        wm.mark_user_turn_started(turn_id, 1000).unwrap();
        wm.mark_user_turn_ended(&ws_id, outcome).unwrap().unwrap();
    }
    // The next turn's start and end leave the earlier outcomes alone.
    wm.insert_user_turn(&ws_id, "t4", "t4", &[]).unwrap();
    wm.mark_user_turn_started("t4", 2000).unwrap();
    wm.mark_user_turn_ended(&ws_id, TurnOutcome::Completed)
        .unwrap();
    let outcomes: Vec<_> = wm
        .read_history_turns(&ws_id)
        .unwrap()
        .into_iter()
        .map(|t| t.outcome)
        .collect();
    assert_eq!(
        outcomes,
        ["completed", "interrupted", "failed", "completed"].map(|o| Some(o.to_string()))
    );
}

#[test]
fn the_closing_status_decides_the_outcome_unless_the_user_stopped() {
    use TurnOutcome::*;
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Idle, false, false),
        Completed
    );
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Error, false, false),
        Failed
    );
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Stopped, false, false),
        Interrupted
    );
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Idle, true, false),
        Interrupted
    );
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Error, true, false),
        Interrupted
    );
    // The provider's own failure report fails a turn that lands on Idle (codex
    // `turn.failed`, claude's error `result`) — unless the user stopped it.
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Idle, false, true),
        Failed
    );
    assert_eq!(
        TurnOutcome::closing(&AgentStatus::Idle, true, true),
        Interrupted
    );
}

/// Only a message that never ran is marked abandoned: a turn that started
/// gets its outcome when it ends, and an outcome once written stays.
#[test]
fn abandoning_turns_marks_only_those_that_never_ran() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "ran", "ran", &[]).unwrap();
    wm.mark_user_turn_started("ran", 1000).unwrap();
    wm.insert_user_turn(&ws_id, "held", "held", &[]).unwrap();

    wm.mark_user_turns_abandoned(&["ran".into(), "held".into(), "no-row".into()])
        .unwrap();

    let outcomes: Vec<_> = wm
        .read_history_turns(&ws_id)
        .unwrap()
        .into_iter()
        .map(|t| (t.turn_id, t.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("ran".to_string(), None),
            ("held".to_string(), Some("failed".to_string())),
        ]
    );
}

#[test]
fn mark_user_turn_started_is_idempotent() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();

    wm.mark_user_turn_started("turn-1", 1000).unwrap();
    let first = wm.read_history_turns(&ws_id).unwrap()[0].started_at;
    // A delivery retry re-stamps — but the guard keeps the original clock.
    wm.mark_user_turn_started("turn-1", 2000).unwrap();
    assert_eq!(wm.read_history_turns(&ws_id).unwrap()[0].started_at, first);
}

/// A turn handed to the agent again after its first attempt ended (the login
/// it ran on was refused) is open again: the new attempt's start, and its
/// own end and outcome when it closes, not the failed attempt's.
#[test]
fn a_turn_started_again_after_its_attempt_ended_is_open_again() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();
    let turn = || wm.read_history_turns(&ws_id).unwrap().remove(0);
    wm.mark_user_turn_started("turn-1", 1000).unwrap();
    wm.mark_user_turn_ended(&ws_id, TurnOutcome::Failed)
        .unwrap()
        .expect("the first attempt closed");
    assert_eq!(turn().outcome.as_deref(), Some("failed"));

    wm.mark_user_turn_started("turn-1", 5000).unwrap();
    let reopened = turn();
    assert_eq!(reopened.started_at, Some(5000));
    assert_eq!(reopened.ended_at, None);
    assert_eq!(reopened.outcome, None);

    let closed = wm
        .mark_user_turn_ended(&ws_id, TurnOutcome::Completed)
        .unwrap()
        .expect("the second attempt has an open row to close");
    let done = turn();
    assert_eq!(done.outcome.as_deref(), Some("completed"));
    assert_eq!(closed.duration_ms, done.ended_at.unwrap() - 5000);
}

#[test]
fn a_provider_run_adds_up_on_the_latest_turn_that_ran() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    for turn in ["turn-1", "turn-2"] {
        wm.insert_user_turn(&ws_id, turn, "hello", &[]).unwrap();
        wm.mark_user_turn_started(turn, 1000).unwrap();
        wm.mark_user_turn_ended(&ws_id, TurnOutcome::Completed)
            .unwrap();
    }
    // Queued behind them and never run: not what the provider's run followed.
    wm.insert_user_turn(&ws_id, "turn-3", "later", &[]).unwrap();

    let now = chrono::Utc::now().timestamp_millis();
    wm.add_provider_run(&ws_id, now - 2000).unwrap();
    wm.add_provider_run(&ws_id, now - 3000).unwrap();

    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns[0].provider_run_ms, 0);
    assert!(turns[1].provider_run_ms >= 5000);
    assert_eq!(turns[2].provider_run_ms, 0);
}

#[test]
fn a_provider_run_with_no_turn_behind_it_counts_nowhere() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    wm.add_provider_run(&ws_id, 0).unwrap();
    assert!(wm.read_history_turns(&ws_id).unwrap().is_empty());
}

#[test]
fn mark_user_turn_ended_skips_turns_that_never_started() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    // A row with no started_at (e.g. a never-delivered turn, or the resting
    // Idle emitted at spawn) must not get an ended_at.
    wm.insert_user_turn(&ws_id, "turn-1", "hello", &[]).unwrap();
    assert!(
        wm.mark_user_turn_ended(&ws_id, TurnOutcome::Completed)
            .unwrap()
            .is_none(),
        "no open turn to close"
    );
    assert_eq!(wm.read_history_turns(&ws_id).unwrap()[0].ended_at, None);
}

#[test]
fn insert_user_turn_is_idempotent_on_turn_id() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    assert!(wm.insert_user_turn(&ws_id, "turn-1", "first", &[]).unwrap());
    // Same turn_id (a send retry) — ignored, original retained, no new row.
    assert!(!wm
        .insert_user_turn(&ws_id, "turn-1", "second", &[])
        .unwrap());

    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].text, "first");
}

#[test]
fn associate_pending_user_turns_matches_attachment_path_then_text() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    // Two outgoing turns: one with an attachment, one plain.
    wm.insert_user_turn(&ws_id, "t1", "look at this", &["/tmp/diagram.png".into()])
        .unwrap();
    wm.insert_user_turn(&ws_id, "t2", "now refactor", &[])
        .unwrap();

    // Transcript user-message records as the agent logged them (attachment
    // turn carries the injected reference line; plain turn is just text).
    let rec_a = serde_json::json!({"role": "user", "text": "look at this\nAttached file: /tmp/diagram.png"});
    let rec_b = serde_json::json!({"role": "user", "text": "now refactor"});
    wm.append_session_records(
        &ws_id,
        "claude",
        "transcript",
        None,
        &[("rec-A", &rec_a), ("rec-B", &rec_b)],
    )
    .unwrap();

    let n = wm
        .associate_pending_user_turns(&ws_id, test_prompts)
        .unwrap();
    assert_eq!(n, 2);

    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns[0].native_id.as_deref(), Some("rec-A"));
    assert_eq!(turns[1].native_id.as_deref(), Some("rec-B"));

    // Idempotent: re-running associates nothing new.
    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        0
    );
}

#[test]
fn associate_matches_multiline_text() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    // Multi-line message — the transcript stores it JSON-escaped (\n → \\n).
    let text = "Please do this:\n- step one\n- step two";
    wm.insert_user_turn(&ws_id, "t1", text, &[]).unwrap();

    let rec_body = serde_json::json!({"role": "user", "text": text});
    wm.append_session_records(
        &ws_id,
        "claude",
        "transcript",
        None,
        &[("rec-1", &rec_body)],
    )
    .unwrap();

    let n = wm
        .associate_pending_user_turns(&ws_id, test_prompts)
        .unwrap();
    assert_eq!(n, 1);
    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns[0].native_id.as_deref(), Some("rec-1"));
}

#[test]
fn associate_leaves_unmatched_turn_pending() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    // Sent, but the agent never logged it (call failed) — no transcript row.
    wm.insert_user_turn(&ws_id, "t1", "never delivered", &[])
        .unwrap();
    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        0
    );

    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].native_id, None); // still pending → renders standalone
}

fn native_ids_of_turns(wm: &WorkspaceManager, ws: &str) -> Vec<Option<String>> {
    wm.read_history_turns(ws)
        .unwrap()
        .into_iter()
        .map(|t| t.native_id)
        .collect()
}

fn append_records(wm: &WorkspaceManager, ws: &str, records: &[(&str, serde_json::Value)]) {
    let records: Vec<(&str, &serde_json::Value)> = records.iter().map(|(id, b)| (*id, b)).collect();
    wm.append_session_records(ws, "claude", "transcript", None, &records)
        .unwrap();
}

fn said(role: &str, text: &str) -> serde_json::Value {
    serde_json::json!({"type": role, "text": text})
}

#[test]
fn associate_never_matches_a_record_stored_before_the_turn() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    // An earlier answer that happens to quote the next prompt.
    wm.insert_user_turn(&ws_id, "t1", "deploy it", &[]).unwrap();
    append_records(
        &wm,
        &ws_id,
        &[
            ("u1", said("user", "deploy it")),
            ("a1", said("assistant", "Shall I? Reply yes to go on.")),
        ],
    );
    wm.associate_pending_user_turns(&ws_id, test_prompts)
        .unwrap();
    wm.insert_user_turn(&ws_id, "t2", "yes", &[]).unwrap();
    append_records(
        &wm,
        &ws_id,
        &[
            ("u2", said("user", "yes")),
            ("a2", said("assistant", "done")),
        ],
    );
    // All within one millisecond: the order of the rows decides, not time.
    {
        let conn = wm.db.lock();
        conn.execute("UPDATE transcripts.session_records SET created_at = 1", [])
            .unwrap();
        conn.execute("UPDATE session_user_turns SET created_at = 1", [])
            .unwrap();
    }

    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        1
    );

    assert_eq!(
        native_ids_of_turns(&wm, &ws_id),
        [Some("u1".into()), Some("u2".into())]
    );
    // So a rewind to before "yes" keeps the answer that asked for it.
    let cut = wm.resolve_anchor(&ws_id, Anchor::Before("t2")).unwrap();
    assert_eq!(cut.cut_seq, 3);
}

/// Why a turn's row goes in before its message is sent: a prompt record
/// stored before the row can't be told from a quote, and is never matched.
#[test]
fn a_record_stored_before_its_turns_row_is_never_matched() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    append_records(&wm, &ws_id, &[("u1", said("user", "yes"))]);
    wm.insert_user_turn(&ws_id, "t1", "yes", &[]).unwrap();

    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        0
    );
    assert_eq!(native_ids_of_turns(&wm, &ws_id), [None]);
}

#[test]
fn a_re_ingested_record_keeps_its_first_seq() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    let quote = said("assistant", "say yes when ready");
    append_records(&wm, &ws_id, &[("a0", quote.clone())]);

    // The quote comes round again in the batch that carries the prompt (a
    // re-read from the top), still as the row it first landed in.
    wm.insert_user_turn(&ws_id, "t1", "yes", &[]).unwrap();
    append_records(&wm, &ws_id, &[("a0", quote), ("u1", said("user", "yes"))]);
    wm.associate_pending_user_turns(&ws_id, test_prompts)
        .unwrap();

    assert_eq!(native_ids_of_turns(&wm, &ws_id), [Some("u1".into())]);
}

/// A row from before the watermark existed is matched as it always was.
#[test]
fn a_turn_without_a_watermark_matches_any_record() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    append_records(&wm, &ws_id, &[("u1", said("user", "legacy"))]);
    wm.insert_user_turn(&ws_id, "t1", "legacy", &[]).unwrap();
    wm.db
        .lock()
        .execute("UPDATE session_user_turns SET record_watermark = NULL", [])
        .unwrap();

    wm.associate_pending_user_turns(&ws_id, test_prompts)
        .unwrap();

    assert_eq!(native_ids_of_turns(&wm, &ws_id), [Some("u1".into())]);
}

#[test]
fn a_repeated_prompt_matches_each_send_to_its_own_record() {
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);
    for (turn, prompt) in [("t1", "u1"), ("t2", "u2")] {
        wm.insert_user_turn(&ws_id, turn, "yes", &[]).unwrap();
        let body = serde_json::json!({"type": "user", "text": "yes"});
        wm.append_session_records(&ws_id, "claude", "transcript", None, &[(prompt, &body)])
            .unwrap();
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap();
    }
    assert_eq!(
        native_ids_of_turns(&wm, &ws_id),
        [Some("u1".into()), Some("u2".into())]
    );
}

// ── mid-turn follow-up messages (coalesced delivery + live injection) ──

#[test]
fn coalesced_follow_ups_persist_one_row_that_matches_one_record() {
    // Per-turn flush (A5-A): N queued follow-ups coalesce into ONE prompt,
    // delivered as one turn → one transcript record → one user_turn row
    // that matches 1:1. No orphans.
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    wm.insert_user_turn(&ws_id, "t-coalesced", "first\n\nsecond", &[])
        .unwrap();

    let rec = serde_json::json!({"role": "user", "text": "first\n\nsecond"});
    wm.append_session_records(&ws_id, "codex", "transcript", None, &[("rec-1", &rec)])
        .unwrap();

    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        1
    );
    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].native_id.as_deref(), Some("rec-1"));
}

#[test]
fn live_injected_follow_ups_each_match_their_own_record() {
    // Claude live: each injected message is its own transcript user record,
    // so two follow-ups inside one turn window match N→N (no coalescing).
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    wm.insert_user_turn(&ws_id, "t1", "original", &[]).unwrap();
    wm.insert_user_turn(&ws_id, "t2", "actually also do X", &[])
        .unwrap();

    let rec_a = serde_json::json!({"role": "user", "text": "original"});
    let rec_b = serde_json::json!({"role": "user", "text": "actually also do X"});
    wm.append_session_records(
        &ws_id,
        "claude",
        "transcript",
        None,
        &[("rec-A", &rec_a), ("rec-B", &rec_b)],
    )
    .unwrap();

    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        2
    );
    let turns = wm.read_history_turns(&ws_id).unwrap();
    assert_eq!(turns[0].native_id.as_deref(), Some("rec-A"));
    assert_eq!(turns[1].native_id.as_deref(), Some("rec-B"));
}

#[test]
fn per_message_rows_orphan_against_a_coalesced_record() {
    // Guards the A5-A decision: if a coalesced delivery (one merged record)
    // were persisted as N separate rows instead of one, the claim-set lets
    // only the first row match and the rest orphan forever. This is the bug
    // we avoid by persisting a single coalesced row — documented here so a
    // future change back to per-message rows fails loudly.
    let db = test_db();
    let (ws_id, wm) = make_workspace_with_session(&db);

    wm.insert_user_turn(&ws_id, "t1", "first", &[]).unwrap();
    wm.insert_user_turn(&ws_id, "t2", "second", &[]).unwrap();

    let rec = serde_json::json!({"role": "user", "text": "first\n\nsecond"});
    wm.append_session_records(&ws_id, "codex", "transcript", None, &[("rec-1", &rec)])
        .unwrap();

    // Only one row can claim the single record; the other stays pending.
    assert_eq!(
        wm.associate_pending_user_turns(&ws_id, test_prompts)
            .unwrap(),
        1
    );
    let pending = wm
        .read_history_turns(&ws_id)
        .unwrap()
        .into_iter()
        .filter(|t| t.native_id.is_none())
        .count();
    assert_eq!(
        pending, 1,
        "the unclaimed row orphans — hence we coalesce to one row"
    );
}

// ── positional pairing (real claude records, claude's own reader) ──

fn claude_said(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "user", "message": {"role": "user",
        "content": [{"type": "text", "text": text}]}})
}

fn claude_queued(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "attachment", "attachment": {"type": "queued_command",
        "prompt": [{"type": "text", "text": text}], "commandMode": "prompt"}})
}

fn claude_reply(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "assistant", "message": {"role": "assistant",
        "content": [{"type": "text", "text": text}]}})
}

/// One pairing pass with claude's reader, as the turn-end sync runs it.
fn pair_claude(wm: &WorkspaceManager, ws: &str) -> usize {
    let reader = crate::agent::transcript_reader("claude").unwrap();
    wm.associate_pending_user_turns(ws, reader.prompt_texts)
        .unwrap()
}

/// Run `turn` and end it, as a turn the user stopped does.
fn run_and_end(wm: &WorkspaceManager, ws: &str, turn: &str) {
    wm.mark_user_turn_started(turn, 1).unwrap();
    wm.mark_user_turn_ended(ws, TurnOutcome::Interrupted)
        .unwrap();
}

/// `"t2"` was stopped before claude logged it: it has no echo, and the turns
/// around it pair exactly as if it had never been sent.
fn session_with_an_echo_less_turn(wm: &WorkspaceManager, ws: &str) {
    wm.insert_user_turn(ws, "t1", "alpha", &[]).unwrap();
    append_records(
        wm,
        ws,
        &[("u1", claude_said("alpha")), ("a1", claude_reply("one"))],
    );
    pair_claude(wm, ws);
    wm.insert_user_turn(ws, "t2", "stop me", &[]).unwrap();
    run_and_end(wm, ws, "t2");
    wm.insert_user_turn(ws, "t3", "gamma", &[]).unwrap();
    append_records(
        wm,
        ws,
        &[("u3", claude_said("gamma")), ("a3", claude_reply("three"))],
    );
    pair_claude(wm, ws);
}

#[test]
fn an_echo_less_turn_does_not_shift_the_turns_after_it() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    session_with_an_echo_less_turn(&wm, &ws);
    assert_eq!(
        native_ids_of_turns(&wm, &ws),
        [Some("u1".into()), None, Some("u3".into())]
    );
}

#[test]
fn a_turn_reads_with_the_position_a_renderer_places_it_by() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    session_with_an_echo_less_turn(&wm, &ws);
    wm.insert_user_turn(&ws, "t4", "in flight", &[]).unwrap();
    wm.mark_user_turn_started("t4", 1).unwrap();
    let turns = wm.read_history_turns(&ws).unwrap();
    // Records: u1 = 1, a1 = 2, u3 = 3. t2 went out with watermark 2.
    let positions: Vec<_> = turns.iter().map(|t| t.position).collect();
    assert_eq!(positions, [Some(1), Some(3), Some(3), None]);
    let records = wm.read_history_records(&ws).unwrap();
    for turn in &turns {
        assert_eq!(turn.session_id, records[0].session_id);
    }
}

#[test]
fn a_stitched_history_names_each_record_and_turn_by_its_own_session() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    agent(&wm, "a", "/r", None);
    exchange(&wm, "a", "a1", "alpha");
    let end = wm.resolve_anchor("a", Anchor::End).unwrap();
    agent(&wm, "b", "/r", Some(end));
    exchange(&wm, "b", "b1", "beta");
    let (theirs, ours) = (session_of(&wm, "a"), session_of(&wm, "b"));
    let records = wm.read_history_records("b").unwrap();
    let turns = wm.read_history_turns("b").unwrap();
    // Both sessions number their records from 1: only the session tells
    // a1's prompt from b1's.
    assert_eq!((records[0].seq, records[2].seq), (1, 1));
    for r in &records {
        assert_eq!(&r.session_id, if r.inherited { &theirs } else { &ours });
    }
    assert_eq!(turns.len(), 2);
    for t in &turns {
        assert_eq!(&t.session_id, if t.inherited { &theirs } else { &ours });
        assert_eq!(t.position, Some(1));
    }
}

#[test]
fn identical_prompts_sent_together_pair_in_send_order() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    // The second went out before the first one's ingest: same watermark.
    wm.insert_user_turn(&ws, "t1", "yes", &[]).unwrap();
    wm.insert_user_turn(&ws, "t2", "yes", &[]).unwrap();
    append_records(
        &wm,
        &ws,
        &[
            ("u1", claude_said("yes")),
            ("a1", claude_reply("ok")),
            ("u2", claude_said("yes")),
        ],
    );
    assert_eq!(pair_claude(&wm, &ws), 2);
    assert_eq!(
        native_ids_of_turns(&wm, &ws),
        [Some("u1".into()), Some("u2".into())]
    );
}

#[test]
fn a_provider_without_echoes_claims_nothing_and_loses_nothing() {
    fn no_echoes(records: &[serde_json::Value]) -> Vec<Option<String>> {
        vec![None; records.len()]
    }
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "alpha", &[]).unwrap();
    append_records(&wm, &ws, &[("r1", said("user", "alpha"))]);
    assert_eq!(wm.associate_pending_user_turns(&ws, no_echoes).unwrap(), 0);
    let turns = wm.read_history_turns(&ws).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        (turns[0].turn_id.as_str(), turns[0].native_id.as_deref()),
        ("t1", None)
    );
}

#[test]
fn a_sub_agents_prompt_is_never_claimed() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "look at a.rs", &[]).unwrap();
    // The delegated prompt reads the same, but it is the sub-agent's.
    let mut delegated = claude_said("look at a.rs");
    delegated[crate::agent::SUBAGENT_TAG] = serde_json::json!("toolu_1");
    append_records(&wm, &ws, &[("s1", delegated)]);
    assert_eq!(pair_claude(&wm, &ws), 0);
    append_records(&wm, &ws, &[("u1", claude_said("look at a.rs"))]);
    assert_eq!(pair_claude(&wm, &ws), 1);
    assert_eq!(native_ids_of_turns(&wm, &ws), [Some("u1".into())]);
}

#[test]
fn a_prompt_typed_in_the_terminal_is_left_alone() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "fix", &[]).unwrap();
    wm.insert_user_turn(&ws, "t2", "ship it", &[]).unwrap();
    // A native prompt (no row) lands first; it opens with t1's text, but not
    // as a whole line, and claude's own interruption marker is no one's.
    append_records(
        &wm,
        &ws,
        &[
            ("n1", claude_said("fix the build")),
            ("x1", claude_said("[Request interrupted by user]")),
            ("u1", claude_said("fix")),
            ("n2", claude_said("ship it later?")),
            ("u2", claude_said("ship it")),
        ],
    );
    assert_eq!(pair_claude(&wm, &ws), 2);
    assert_eq!(
        native_ids_of_turns(&wm, &ws),
        [Some("u1".into()), Some("u2".into())]
    );
}

#[test]
fn live_injected_turns_sharing_a_watermark_pair_in_order() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "original", &[]).unwrap();
    wm.insert_user_turn(&ws, "t2", "also do X", &[]).unwrap();
    wm.insert_user_turn(&ws, "t3", "and Y", &[]).unwrap();
    // A message sent while claude works is logged as a queued command, and
    // a background task's notification arrives the same way.
    append_records(
        &wm,
        &ws,
        &[
            ("u1", claude_said("original")),
            ("a1", claude_reply("working")),
            ("q2", claude_queued("also do X")),
            (
                "n1",
                claude_queued("<task-notification><status>completed</status></task-notification>"),
            ),
            ("q3", claude_queued("and Y")),
        ],
    );
    assert_eq!(pair_claude(&wm, &ws), 3);
    assert_eq!(
        native_ids_of_turns(&wm, &ws),
        [Some("u1".into()), Some("q2".into()), Some("q3".into())]
    );
}

#[test]
fn an_ended_echo_less_turn_is_cut_at_just_past_its_watermark() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    session_with_an_echo_less_turn(&wm, &ws);
    let cut = |anchor| wm.resolve_anchor(&ws, anchor).unwrap().cut_seq;
    // Records: u1 = 1, a1 = 2, u3 = 3. t2 went out with watermark 2.
    assert_eq!(cut(Anchor::Before("t2")), 3);
    // Nothing of t2's was logged, so through it is where gamma begins, and
    // so is the end of t1's turn and the start of t3's.
    assert_eq!(cut(Anchor::Through("t2")), 3);
    assert_eq!(cut(Anchor::Through("t1")), 3);
    assert_eq!(cut(Anchor::Before("t3")), 3);
}

#[test]
fn an_echo_less_turn_with_records_of_its_own_runs_through_them() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "alpha", &[]).unwrap();
    append_records(&wm, &ws, &[("u1", claude_said("alpha"))]);
    pair_claude(&wm, &ws);
    // Stopped mid-reply: claude logged the reply but not the prompt.
    wm.insert_user_turn(&ws, "t2", "beta", &[]).unwrap();
    run_and_end(&wm, &ws, "t2");
    append_records(&wm, &ws, &[("a2", claude_reply("partial"))]);
    wm.insert_user_turn(&ws, "t3", "gamma", &[]).unwrap();
    append_records(&wm, &ws, &[("u3", claude_said("gamma"))]);
    pair_claude(&wm, &ws);
    let cut = |anchor| wm.resolve_anchor(&ws, anchor).unwrap().cut_seq;
    // Records: u1 = 1, a2 = 2, u3 = 3. t2 went out with watermark 1.
    assert_eq!(cut(Anchor::Before("t2")), 2);
    assert_eq!(cut(Anchor::Through("t2")), 3);
    // t1's turn ends where t2 was sent, not at gamma's prompt.
    assert_eq!(cut(Anchor::Through("t1")), 2);
}

#[test]
fn an_echo_less_turn_still_in_flight_has_no_cut() {
    let db = test_db();
    let (ws, wm) = make_workspace_with_session(&db);
    wm.insert_user_turn(&ws, "t1", "alpha", &[]).unwrap();
    wm.mark_user_turn_started("t1", 1).unwrap();
    for anchor in [Anchor::Before("t1"), Anchor::Through("t1")] {
        let err = wm.resolve_anchor(&ws, anchor).unwrap_err().to_string();
        assert!(err.contains("still syncing"), "{err}");
    }
}

#[test]
fn an_ancestors_ended_echo_less_turn_is_part_of_the_history_below_the_cut() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    agent(&wm, "a", "/r", None);
    exchange(&wm, "a", "a1", "alpha");
    wm.insert_user_turn("a", "a2", "stop me", &[]).unwrap();
    run_and_end(&wm, "a", "a2");
    exchange(&wm, "a", "a3", "gamma");
    // Still running when `b` branches off: no position, so not inherited.
    wm.insert_user_turn("a", "a4", "in flight", &[]).unwrap();
    wm.mark_user_turn_started("a4", 2).unwrap();
    let end = wm.resolve_anchor("a", Anchor::End).unwrap();
    agent(&wm, "b", "/r", Some(end));
    assert_eq!(history_turns(&wm, "b"), inherited(&["a1", "a2", "a3"]));
    // A branch cut before a2 leaves it out.
    let before = wm.resolve_anchor("a", Anchor::Before("a2")).unwrap();
    agent(&wm, "c", "/r", Some(before));
    assert_eq!(history_turns(&wm, "c"), inherited(&["a1"]));
}

#[test]
fn allocate_subdir_handles_collision() {
    let used = vec!["luxembourg".to_string()];
    assert_eq!(
        allocate_repo_subdir(Path::new("/foo/luxembourg"), &used),
        "luxembourg-2"
    );
    let used2 = vec!["luxembourg".to_string(), "luxembourg-2".to_string()];
    assert_eq!(
        allocate_repo_subdir(Path::new("/bar/luxembourg"), &used2),
        "luxembourg-3"
    );
    assert_eq!(
        allocate_repo_subdir(Path::new("/foo/fresh"), &used),
        "fresh"
    );
}

#[test]
fn allocate_repo_subdir_treats_names_differing_by_case_as_one() {
    let used = vec!["app".to_string()];
    assert_eq!(
        allocate_repo_subdir(Path::new("/server/App"), &used),
        "App-2"
    );
    let used = vec!["app".to_string(), "APP-2".to_string()];
    assert_eq!(
        allocate_repo_subdir(Path::new("/server/App"), &used),
        "App-3"
    );
}

#[test]
fn allocate_subdir_never_claims_a_reserved_name() {
    // A repo whose basename matches a Fletch-owned workspace subdir gets a
    // numbered subdir rather than colliding with it, even with nothing else
    // present.
    for reserved in [
        crate::agent_profile::PROFILE_DIR,
        crate::attachments::WORKSPACE_ATTACHMENTS_DIR,
        crate::sandbox::COW_DIR,
    ] {
        assert_eq!(
            allocate_repo_subdir(Path::new(&format!("/foo/{reserved}")), &[]),
            format!("{reserved}-2"),
        );
        // The same folder on a filesystem that ignores case.
        let shouted = reserved.to_uppercase();
        assert_eq!(
            allocate_repo_subdir(Path::new(&format!("/foo/{shouted}")), &[]),
            format!("{shouted}-2"),
        );
    }
}

#[test]
fn override_base_still_gets_the_build_split() {
    // A redirected base (`$FLETCH_WORKSPACES_ROOT`, nested-Fletch Run) must not
    // bypass the per-build split: without it, two different builds sharing the
    // same override would land in one root, allocate the same id from their
    // separate DBs, and provision would clobber the other build's live checkout.
    let base = std::path::Path::new("/tmp/shared-override");
    let root = checkouts_root_in(base);
    assert!(root.starts_with(base));
    assert!(root.ends_with(build_workspaces_subpath()));
    assert_ne!(
        root, base,
        "the build subpath must be appended, not bypassed"
    );
}

#[test]
fn build_workspaces_subpath_splits_debug_from_release() {
    // The per-build split keeps a debug instance's checkouts out of the release
    // install's flat root. Tests compile with debug_assertions on.
    let sub = build_workspaces_subpath();
    if cfg!(debug_assertions) {
        assert_eq!(sub, std::path::PathBuf::from("dev").join("workspaces"));
    } else {
        assert_eq!(sub, std::path::PathBuf::from("workspaces"));
    }
}

/// Mark a workspace archived directly (tests don't go through the full
/// archive flow, which needs live checkouts on disk).
pub(crate) fn mark_archived(db: &Arc<Mutex<Connection>>, id: &str) {
    let conn = db.lock();
    conn.execute(
        "UPDATE workspaces SET archived_at = ?1 WHERE id = ?2",
        rusqlite::params![now_millis(), id],
    )
    .unwrap();
}

/// A name given out again belongs to a new workspace with an id of its own:
/// the archived one that had it keeps its row and its conversation.
#[test]
fn a_reused_name_leaves_the_archived_workspace_as_it_was() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());
    let named = || {
        new_agent_record(
            String::new(),
            "kilimanjaro".into(),
            "claude".into(),
            mk_repo("/r"),
            String::new(),
        )
    };
    let mut first = named();
    wm.add_agent_allocating(&mut first).unwrap();
    exchange(&wm, &first.id, "t1", "first life");
    mark_archived(&db, &first.id);

    let mut second = named();
    wm.add_agent_allocating(&mut second).unwrap();

    assert_eq!(second.name, "kilimanjaro");
    assert_ne!(second.id, first.id);
    assert_ne!(second.id, second.name, "an id is never the name");
    assert!(wm.agent(&first.id).unwrap().archive.is_some());
    assert_eq!(wm.read_session_records(&first.id).unwrap().len(), 2);
    assert!(wm.read_session_records(&second.id).unwrap().is_empty());
}

/// Two drafts can be shown the same name before either spawns (two devices,
/// a stale draft): the second to spawn draws another.
#[test]
fn a_draft_name_taken_since_it_was_drawn_is_replaced_at_spawn() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);
    let named = || {
        new_agent_record(
            String::new(),
            "kilimanjaro".into(),
            "claude".into(),
            mk_repo("/r"),
            String::new(),
        )
    };
    let (mut first, mut second) = (named(), named());

    wm.add_agent_allocating(&mut first).unwrap();
    wm.add_agent_allocating(&mut second).unwrap();

    assert_eq!(first.name, "kilimanjaro");
    assert_ne!(second.name, "kilimanjaro");
    assert!(names::PLACES.contains(&second.name.as_str()));
    assert!(second.id.starts_with(&format!("{}-", second.name)));
    assert_eq!(wm.agent(&second.id).unwrap().name, second.name);
}

/// Restoring a workspace whose name a live one took meanwhile gives the
/// restored one a new name; with the name free it keeps its own.
#[test]
fn a_restored_workspace_is_renamed_only_when_its_name_is_live_elsewhere() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());
    let named = || {
        new_agent_record(
            String::new(),
            "kilimanjaro".into(),
            "claude".into(),
            mk_repo("/r"),
            String::new(),
        )
    };
    let mut first = named();
    wm.add_agent_allocating(&mut first).unwrap();
    mark_archived(&db, &first.id);

    wm.restore_agent(&first.id, vec![mk_repo("/r")]).unwrap();
    assert_eq!(wm.agent(&first.id).unwrap().name, "kilimanjaro");

    mark_archived(&db, &first.id);
    let mut second = named();
    wm.add_agent_allocating(&mut second).unwrap();
    wm.restore_agent(&first.id, vec![mk_repo("/r")]).unwrap();

    let restored = wm.agent(&first.id).unwrap();
    assert!(restored.archive.is_none());
    assert_ne!(restored.name, "kilimanjaro");
    assert!(names::PLACES.contains(&restored.name.as_str()));
    assert_eq!(wm.agent(&second.id).unwrap().name, "kilimanjaro");
}

#[test]
fn add_agent_does_not_evict_a_live_name_clash() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());

    let mut first = new_agent_record(
        "kilimanjaro".into(),
        "first".into(),
        "claude".into(),
        mk_repo("/r"),
        String::new(),
    );
    wm.add_agent(&mut first).unwrap();

    // A *live* id clash is a real bug: the INSERT must fail loudly rather
    // than clobber the running agent.
    let mut clash = new_agent_record(
        "kilimanjaro".into(),
        "second".into(),
        "claude".into(),
        mk_repo("/r"),
        String::new(),
    );
    assert!(wm.add_agent(&mut clash).is_err());

    let conn = db.lock();
    let name: String = conn
        .query_row(
            "SELECT name FROM workspaces WHERE id = 'kilimanjaro'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(name, "first", "the original live agent must survive");
}

#[test]
fn add_agent_allocating_excludes_archived_from_reservation() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());

    // Fill the whole pool with archived agents.
    for place in names::PLACES {
        let mut rec = new_agent_record(
            (*place).into(),
            (*place).into(),
            "claude".into(),
            mk_repo("/r"),
            String::new(),
        );
        wm.add_agent(&mut rec).unwrap();
        mark_archived(&db, place);
    }

    // Every pool name is archived (so all are reusable) — allocation should
    // hand back a bare pool name, never a "-N" exhaustion suffix, under an id
    // that is not the archived workspace's.
    let mut rec = new_agent_record(
        String::new(),
        String::new(),
        "claude".into(),
        mk_repo("/r"),
        String::new(),
    );
    wm.add_agent_allocating(&mut rec).unwrap();
    assert!(
        names::PLACES.contains(&rec.name.as_str()),
        "expected a reusable pool name, got {}",
        rec.name
    );
    assert!(wm.agent(&rec.name).unwrap().archive.is_some());
    assert!(wm.agent(&rec.id).unwrap().archive.is_none());
}

#[test]
fn add_agent_allocating_assigns_distinct_live_names() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);

    // The second allocation sees the first as a live row and must pick another
    // name — allocation and insert happen under one lock, so no two live agents
    // can share a name.
    let mk = || {
        new_agent_record(
            String::new(),
            String::new(),
            "claude".into(),
            mk_repo("/r"),
            String::new(),
        )
    };
    let mut a = mk();
    let mut b = mk();
    wm.add_agent_allocating(&mut a).unwrap();
    wm.add_agent_allocating(&mut b).unwrap();
    assert_ne!(a.id, b.id);
    assert_ne!(
        a.name, b.name,
        "a fresh name is drawn clear of the live ones"
    );
}

/// `live_agent_names` is the single definition of "this name is taken", for the
/// draft-name preview and a new workspace alike; `live_agent_ids` is what the
/// startup sweeps keep. Archiving must free the name: counting archived agents
/// is what saturated the ~300-name pool and pushed new workspaces onto `-2`
/// suffixes.
#[test]
fn live_agents_cover_live_workspaces_and_archiving_frees_the_name() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db);

    for name in ["yosemite", "dolomites"] {
        let mut rec = new_agent_record(
            format!("{name}-k3f9x2ab"),
            name.into(),
            "claude".into(),
            mk_repo("/r"),
            "task".into(),
        );
        wm.add_agent(&mut rec).unwrap();
    }

    assert_eq!(
        wm.live_agent_names().unwrap(),
        HashSet::from(["yosemite".to_string(), "dolomites".to_string()]),
    );
    assert_eq!(
        wm.live_agent_ids().unwrap(),
        HashSet::from([
            "yosemite-k3f9x2ab".to_string(),
            "dolomites-k3f9x2ab".to_string()
        ]),
    );

    wm.begin_archive("dolomites-k3f9x2ab").unwrap();

    assert_eq!(
        wm.live_agent_names().unwrap(),
        HashSet::from(["yosemite".to_string()]),
        "archiving must release the name back to the pool"
    );
    assert_eq!(
        wm.live_agent_ids().unwrap(),
        HashSet::from(["yosemite-k3f9x2ab".to_string()]),
    );
    // The archived agent is still readable (History shows it) — it just no
    // longer reserves its name.
    assert!(wm.agent("dolomites-k3f9x2ab").unwrap().archive.is_some());
}

// ── Transcript rows live in another file: every workspace deletion removes
// them explicitly, where the sessions cascade used to ─────────────────────

fn transcript_rows(db: &Arc<Mutex<Connection>>) -> i64 {
    db.lock()
        .query_row(
            "SELECT COUNT(*) FROM transcripts.session_records",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn remove_agent_deletes_its_transcript_rows() {
    let db = test_db();
    seed_repo(&db, "/r");
    let wm = WorkspaceManager::new(db.clone());
    agent(&wm, "doomed", "/r", None);
    agent(&wm, "kept", "/r", None);
    exchange(&wm, "doomed", "t1", "hello");
    exchange(&wm, "kept", "t2", "hi");
    assert_eq!(transcript_rows(&db), 4);

    wm.remove_agent("doomed").unwrap();

    assert_eq!(transcript_rows(&db), 2);
    assert_eq!(wm.read_session_records("kept").unwrap().len(), 2);
}

#[test]
fn delete_project_deletes_its_agents_transcript_rows() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db.clone());
    wm.add_workspace_repo(repo.clone()).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();
    agent(&wm, "yosemite", repo.to_str().unwrap(), None);
    exchange(&wm, "yosemite", "t1", "hello");
    assert_eq!(transcript_rows(&db), 2);

    wm.delete_project(&pid, &[]).unwrap();

    assert_eq!(transcript_rows(&db), 0);
}

/// What the toolchain cache reclaim keeps: a project is listed until its
/// deletion commits, then not.
#[test]
fn project_ids_lists_projects_until_deleted() {
    let db = test_db();
    let td = tempfile::tempdir().unwrap();
    let repo = init_repo(td.path());
    let wm = WorkspaceManager::new(db);
    wm.add_workspace_repo(repo).unwrap();
    let pid = wm.current().unwrap().projects[0].project_id.clone();
    assert_eq!(wm.project_ids().unwrap(), HashSet::from([pid.clone()]));

    wm.delete_project(&pid, &[]).unwrap();

    assert!(wm.project_ids().unwrap().is_empty());
}

/// The one rule every relaunch (spawn, resume, restore) applies: a provider
/// that mints its id up front must have it; a per-turn provider gets its id
/// from its first turn and launches fresh without one.
#[test]
fn launch_session_requires_an_id_only_from_providers_that_mint_one() {
    let record = |provider: &str, session_id: Option<&str>| {
        let mut record = new_agent_record(
            "denali".into(),
            "denali".into(),
            provider.into(),
            mk_repo("/r"),
            String::new(),
        );
        record.session_id = session_id.map(str::to_string);
        record
    };

    assert_eq!(
        record("claude", Some("sess-1")).launch_session().unwrap(),
        Some("sess-1")
    );
    assert_eq!(
        record("codex", Some("thread-1")).launch_session().unwrap(),
        Some("thread-1")
    );
    assert_eq!(record("codex", None).launch_session().unwrap(), None);
    let err = record("claude", None).launch_session().unwrap_err();
    assert!(err.to_string().contains("no session id"), "got {err}");
}
