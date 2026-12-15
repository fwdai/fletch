use super::*;

fn pr() -> FinalizedPr {
    FinalizedPr {
        url: "https://github.com/o/r/pull/7".into(),
        number: Some(7),
    }
}

fn test_conn() -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    crate::database::get_migrations()
        .to_latest(&mut conn)
        .unwrap();
    conn.execute_batch(
        "INSERT INTO projects (id, name, created_at) VALUES ('p1', 'fletch', 0), ('p2', 'other', 0);
         INSERT INTO repos (id, project_id, path, created_at) VALUES ('r1', 'p1', '/repo', 0);",
    )
    .unwrap();
    conn
}

/// Workspace `id` in `project` with a session on `provider`, created at `at`.
fn agent(conn: &Connection, id: &str, project: &str, provider: &str, at: i64) {
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name, created_at) VALUES (?1, ?2, ?1, ?3)",
        rusqlite::params![id, project, at],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions (id, workspace_id, provider, created_at) VALUES (?1, ?1, ?2, ?3)",
        rusqlite::params![id, provider, at],
    )
    .unwrap();
}

#[test]
fn a_bound_pr_puts_the_item_in_review_whatever_became_of_the_agent() {
    assert_eq!(settle(Some(false), Some(&pr())), Settlement::InReview);
    assert_eq!(
        settle(Some(true), Some(&pr())),
        Settlement::InReview,
        "archiving the agent after it opened its PR leaves the PR to merge"
    );
}

#[test]
fn a_live_agent_with_no_pr_is_still_building() {
    assert_eq!(settle(Some(false), None), Settlement::Running);
}

#[test]
fn an_agent_gone_without_a_pr_releases_the_item() {
    assert_eq!(
        settle(Some(true), None),
        Settlement::Released(AGENT_ARCHIVED)
    );
    assert_eq!(settle(None, None), Settlement::Released(AGENT_DELETED));
}

#[test]
fn settlement_reads_the_agent_row_and_its_bound_pr() {
    let conn = test_conn();
    assert_eq!(
        settlement(&conn, "w1"),
        Some((Settlement::Released(AGENT_DELETED), None))
    );

    agent(&conn, "w1", "p1", "claude", 0);
    conn.execute(
        "INSERT INTO worktrees (id, workspace_id, repo_id, subdir, created_at)
         VALUES ('t1', 'w1', 'r1', 'repo', 0)",
        [],
    )
    .unwrap();
    assert_eq!(settlement(&conn, "w1"), Some((Settlement::Running, None)));

    conn.execute(
        "UPDATE worktrees SET pr_number = 7, pr_url = '' WHERE id = 't1'",
        [],
    )
    .unwrap();
    assert_eq!(
        settlement(&conn, "w1"),
        Some((Settlement::Running, None)),
        "a PR whose URL hasn't landed yet waits a tick, as a run's does"
    );

    conn.execute(
        "UPDATE worktrees SET pr_url = 'https://github.com/o/r/pull/7' WHERE id = 't1'",
        [],
    )
    .unwrap();
    assert_eq!(
        settlement(&conn, "w1"),
        Some((Settlement::InReview, Some(pr())))
    );
}

// The board reads an item's PR in the project's primary repo, so a PR the
// agent opened in another of its repos must not become the item's.
#[test]
fn a_pr_in_another_of_the_projects_repos_is_not_the_items() {
    let conn = test_conn();
    agent(&conn, "w1", "p1", "claude", 0);
    conn.execute_batch(
        "INSERT INTO repos (id, project_id, path, created_at) VALUES ('r2', 'p1', '/other', 1);
         INSERT INTO worktrees (id, workspace_id, repo_id, subdir, created_at)
              VALUES ('t1', 'w1', 'r1', 'repo', 0), ('t2', 'w1', 'r2', 'other', 0);
         UPDATE worktrees SET pr_number = 7, pr_url = 'https://github.com/o/other/pull/7'
          WHERE id = 't2';",
    )
    .unwrap();
    assert_eq!(settlement(&conn, "w1"), Some((Settlement::Running, None)));

    conn.execute(
        "UPDATE worktrees SET pr_number = 7, pr_url = 'https://github.com/o/r/pull/7'
          WHERE id = 't1'",
        [],
    )
    .unwrap();
    assert_eq!(
        settlement(&conn, "w1"),
        Some((Settlement::InReview, Some(pr())))
    );
}

#[test]
fn only_active_agent_builds_count_against_the_cap() {
    let conn = test_conn();
    let row = |code: &str, status: &str, agent: Option<&str>, run: Option<&str>| {
        conn.execute(
            "INSERT INTO roadmap_items (id, project_id, code, title, horizon, status, rank,
                                        source, agent_id, run_id, created_at, updated_at)
             VALUES (?1, 'p1', ?1, 't', 'now', ?2, 1, 'user', ?3, ?4, 0, 0)",
            rusqlite::params![code, status, agent, run],
        )
        .unwrap();
    };
    row("FLT-1", "active", Some("w1"), None);
    row("FLT-2", "active", None, Some("run-1"));
    row("FLT-3", "open", Some("w2"), None);
    row("FLT-4", "in_review", Some("w3"), None);
    assert_eq!(
        live_count(&conn, "p1"),
        1,
        "a run counts through `wf_run`; a hand-off and a PR in review don't count"
    );
    assert_eq!(live_count(&conn, "p2"), 0);
}

#[test]
fn the_provider_follows_the_projects_newest_live_ordinary_agent() {
    let conn = test_conn();
    assert_eq!(recent_provider(&conn, "p1"), None);

    agent(&conn, "old", "p1", "claude", 10);
    agent(&conn, "new", "p1", "codex", 20);
    assert_eq!(recent_provider(&conn, "p1"), Some("codex".to_string()));

    agent(&conn, "elsewhere", "p2", "gemini", 30);
    agent(&conn, "pm", "p1", "opencode", 40);
    conn.execute(
        "UPDATE workspaces SET purpose = ?1 WHERE id = 'pm'",
        [crate::workspace::PURPOSE_ROADMAP_PM],
    )
    .unwrap();
    agent(&conn, "step", "p1", "cursor", 50);
    conn.execute(
        "UPDATE workspaces SET owner_run_id = 'run-1' WHERE id = 'step'",
        [],
    )
    .unwrap();
    agent(&conn, "gone", "p1", "pi", 60);
    conn.execute(
        "UPDATE workspaces SET archived_at = 1 WHERE id = 'gone'",
        [],
    )
    .unwrap();
    assert_eq!(
        recent_provider(&conn, "p1"),
        Some("codex".to_string()),
        "another project's agent, a PM chat, a workflow step and an archived agent are not choices made here"
    );
}

#[test]
fn the_brief_asks_the_agent_to_open_the_pull_request() {
    let ticket = "FLT-1: do it\n\nReference [FLT-1] in the pull request title".to_string();
    let brief = brief(ticket.clone());
    assert!(
        brief.starts_with(&ticket),
        "the ticket comes first, unchanged"
    );
    assert!(brief.contains("`open_pr`"));
}
