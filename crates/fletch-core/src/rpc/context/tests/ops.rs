use super::test_support::*;
use super::*;

use serde_json::json;

use crate::context::{AssertionStatus, AuthorKind, Rel};

#[tokio::test]
async fn an_entity_lands_once_per_slug() {
    let (d, _dir) = dispatcher();

    let resp = call(
        &d,
        "context_record_entity",
        json!({ "slug": "billing", "kind": "feature", "name": "Billing", "summary": "invoices" }),
    )
    .await;
    let p = payload(&resp);
    assert_eq!(p["slug"], "billing");
    let id = p["id"].as_str().unwrap();

    let graph = graph(&d);
    let e = graph.entity(id).unwrap();
    assert_eq!(e.author.agent_id.as_deref(), Some(AGENT));
    assert_eq!(e.source.kind, SourceKind::AgentTurn);
    assert_eq!(e.source.reference.as_deref(), Some("sess-1"));

    let e = error(
        &call(
            &d,
            "context_record_entity",
            json!({ "slug": "billing", "name": "Billing again", "summary": "dupe" }),
        )
        .await,
    );
    assert!(e.contains("already taken") && e.contains("`id`"), "{e}");
}

#[tokio::test]
async fn relates_links_the_new_entity_to_resolved_ones() {
    let (d, _dir) = dispatcher();
    let payments = entity(&d, "payments").await;

    let resp = call(
        &d,
        "context_record_entity",
        json!({
            "slug": "billing", "name": "Billing", "summary": "invoices",
            "relates": [{ "rel": "part_of", "to": "payments" }],
        }),
    )
    .await;
    let billing = payload(&resp)["id"].as_str().unwrap().to_string();

    let graph = graph(&d);
    assert!(graph
        .relations
        .iter()
        .any(|r| r.from == billing && r.to == payments && r.rel == Rel::PartOf));
}

#[tokio::test]
async fn a_decision_about_an_unknown_entity_says_how_to_fix_it() {
    let (d, _dir) = dispatcher();

    let e = error(&call(&d, "context_record_decision", decision("nope", "x")).await);
    assert!(
        e.contains("nope") && e.contains("context_record_entity"),
        "{e}"
    );

    let e = error(&call(&d, "context_record_decision", decision("", "x")).await);
    assert!(e.contains("`about`"), "{e}");
}

#[tokio::test]
async fn a_restatement_is_not_recorded_twice() {
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;

    let first = payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "Invoices are immutable."),
        )
        .await,
    );
    let again = payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "invoices are immutable"),
        )
        .await,
    );
    assert_eq!(again["already_recorded"], first["id"]);
    assert_eq!(graph(&d).assertions.len(), 1);
}

#[tokio::test]
async fn a_conflicting_decision_is_a_two_step() {
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;
    let first = payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "Invoices are immutable"),
        )
        .await,
    );

    // Step one: nothing written, the head named.
    let conflict = payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "Invoices may be voided"),
        )
        .await,
    );
    assert_eq!(conflict["conflict"], "related");
    assert_eq!(conflict["heads"][0]["id"], first["id"]);
    assert_eq!(conflict["heads"][0]["statement"], "Invoices are immutable");
    assert_eq!(conflict["heads"][0]["author_kind"], "agent");
    assert!(conflict["hint"].as_str().unwrap().contains("supersedes"));
    assert_eq!(graph(&d).assertions.len(), 1);

    // Step two: the agent says how the two relate.
    let mut args = decision("billing", "Invoices may be voided");
    args["supersedes"] = json!({ "id": first["id"], "reasoning": "finance asked for voids" });
    let second = payload(&call(&d, "context_record_decision", args).await);
    assert_eq!(second["status"], "provisional");

    let graph = graph(&d);
    assert_eq!(graph.assertions.len(), 2);
    let old = graph.assertion(first["id"].as_str().unwrap()).unwrap();
    assert_eq!(old.superseded_by.as_deref(), second["id"].as_str());
}

/// `coexists` reaches the store as an explicit `New` relation: the same
/// statement is `Related` (nothing written) without it and lands with it.
#[tokio::test]
async fn coexists_records_alongside_the_head() {
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;
    payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "Invoices are immutable"),
        )
        .await,
    );

    let args = decision("billing", "Invoices are numbered per tenant");
    let related = payload(&call(&d, "context_record_decision", args.clone()).await);
    assert_eq!(related["conflict"], "related");
    assert_eq!(graph(&d).assertions.len(), 1);

    let mut args = args;
    args["coexists"] = json!(true);
    let landed = payload(&call(&d, "context_record_decision", args).await);
    assert_eq!(landed["status"], "provisional");
    let graph = graph(&d);
    assert_eq!(graph.assertions.len(), 2);
    let new = graph.assertion(landed["id"].as_str().unwrap()).unwrap();
    assert!(new.supersedes.is_none() && new.contradicts.is_empty());
}

/// A workspace with one live session, so the dispatcher can read the user's
/// turns. The rows the lineage reader needs and nothing more.
fn seed_session(d: &ContextDispatcher) {
    let conn = db(d).lock();
    let now = crate::database::now_millis();
    // The fixture already owns the project (`ContextStore::own`).
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, created_at) VALUES (?1, 'p', ?2)",
        rusqlite::params![FLETCH_PROJECT, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name, created_at) VALUES (?1, ?2, ?1, ?3)",
        rusqlite::params![AGENT, FLETCH_PROJECT, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions (id, workspace_id, provider, created_at) VALUES ('sess-1', ?1, 'claude', ?2)",
        rusqlite::params![AGENT, now],
    )
    .unwrap();
}

fn user_said(d: &ContextDispatcher, turn_id: &str, text: &str) {
    assert!(crate::workspace::WorkspaceManager::new(db(d).clone())
        .insert_user_turn(AGENT, turn_id, text, &[])
        .unwrap());
}

#[tokio::test]
async fn the_user_s_word_lands_confirmed_and_the_agent_s_provisional() {
    let (d, _dir) = dispatcher();
    seed_session(&d);
    user_said(
        &d,
        "t1",
        "One rule for billing: never store card numbers, anywhere.",
    );
    entity(&d, "billing").await;

    // The quote is the statement: the agent leaves `statement` out.
    let mut args = decision("billing", "");
    args["kind"] = json!("constraint");
    args["user_quote"] = json!("“Never store card numbers, anywhere.”");
    let user = payload(&call(&d, "context_record_decision", args).await);
    assert_eq!(user["status"], "confirmed");

    let mut args = decision("billing", "Invoices render server-side");
    args["domain"] = json!("implementation");
    let agent = payload(&call(&d, "context_record_decision", args).await);
    assert_eq!(agent["status"], "provisional");

    let graph = graph(&d);
    let user = graph.assertion(user["id"].as_str().unwrap()).unwrap();
    assert_eq!(user.status, AssertionStatus::Confirmed);
    assert_eq!(user.statement, "Never store card numbers, anywhere");
    assert_eq!(user.source.kind, SourceKind::UserTurn);
    assert_eq!(user.source.reference.as_deref(), Some("t1"));
    assert_eq!(
        user.source.quote.as_deref(),
        Some("Never store card numbers, anywhere")
    );
    assert_eq!(user.author.kind, AuthorKind::Agent);
    let agent = graph.assertion(agent["id"].as_str().unwrap()).unwrap();
    assert_eq!(agent.status, AssertionStatus::Provisional);
    assert_eq!(agent.source.kind, SourceKind::AgentTurn);
    assert_eq!(agent.provenance.workspace_id.as_deref(), Some(AGENT));
    assert_eq!(agent.provenance.session_id.as_deref(), Some("sess-1"));
    // The primary checkout, so a merge or an archive can settle it.
    assert_eq!(agent.provenance.repo.as_deref(), Some(REPO));
    assert_eq!(user.provenance.repo.as_deref(), Some(REPO));
}

#[tokio::test]
async fn a_user_quote_the_user_never_wrote_is_refused() {
    let (d, _dir) = dispatcher();
    seed_session(&d);
    user_said(&d, "t1", "Let's keep invoices immutable.");
    entity(&d, "billing").await;

    // A paraphrase, the agent's own words, and no session at all: all refused,
    // nothing written. The claim is never taken from the caller.
    let mut args = decision("billing", "Invoices are immutable");
    args["user_quote"] = json!("invoices can never change");
    let e = error(&call(&d, "context_record_decision", args.clone()).await);
    assert!(e.contains("not found in the user's messages"), "{e}");
    assert!(graph(&d).assertions.is_empty());

    args["user_quote"] = json!("immutable");
    let e = error(&call(&d, "context_record_decision", args).await);
    assert!(e.contains("not found"), "{e}");
}

#[tokio::test]
async fn long_statements_are_refused_with_the_cap() {
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;

    let e = error(
        &call(
            &d,
            "context_record_decision",
            decision("billing", &"x".repeat(301)),
        )
        .await,
    );
    assert!(e.contains("`statement`") && e.contains("300"), "{e}");
    assert_eq!(graph(&d).assertions.len(), 0);
}

#[tokio::test]
async fn context_get_serves_markdown_and_logs_the_misses() {
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;

    let resp = call(
        &d,
        "context_get",
        json!({ "entities": ["billing", "shipping"] }),
    )
    .await;
    assert!(resp.ok, "{:?}", resp.error);
    assert!(resp.stdout.unwrap().contains("billing"));

    let stats = d.service.store().stats(PROJECT).unwrap();
    assert_eq!(stats.reads, 1);
    // The read carries the dispatcher's session id, but this harness has no
    // `sessions` row for it, and only the project's own sessions count.
    assert_eq!(stats.sessions_reading, 0);
    assert_eq!(stats.empty_text_reads, 0);

    // No args is the map, not an error.
    assert!(call(&d, "context_get", serde_json::Value::Null).await.ok);
}

/// Anchors are checked against the workspace's primary checkout: a module
/// whose directory is gone is served with a warning saying so.
#[tokio::test]
async fn context_get_warns_about_an_anchor_the_checkout_lost() {
    let (d, dir) = dispatcher();
    let billing = dir.path().join(REPO).join("src/billing");
    std::fs::create_dir_all(&billing).unwrap();
    payload(
        &call(
            &d,
            "context_record_entity",
            json!({ "slug": "billing", "kind": "module", "name": "Billing",
                    "summary": "Invoices.", "paths": ["src/billing"] }),
        )
        .await,
    );
    let get = || call(&d, "context_get", json!({ "entities": ["billing"] }));

    let served = get().await.stdout.unwrap();
    assert!(served.contains("at `src/billing`"), "{served}");
    assert!(!served.contains("does not exist"), "{served}");

    std::fs::remove_dir_all(&billing).unwrap();
    let served = get().await.stdout.unwrap();
    assert!(
        served.contains("`src/billing` (anchor of `billing`) does not exist in this checkout"),
        "{served}"
    );
}

/// What `context_get` shows is the slug, so that is what a revision may name.
#[tokio::test]
async fn an_entity_is_revised_by_its_slug() {
    let (d, _dir) = dispatcher();
    let id = entity(&d, "billing").await;

    let resp = call(
        &d,
        "context_record_entity",
        json!({ "id": "billing", "slug": "billing", "kind": "module", "name": "Billing",
                "summary": "Invoices and payment runs.", "aliases": ["invoicing"] }),
    )
    .await;

    assert_eq!(payload(&resp)["id"], id.as_str());
    let graph = graph(&d);
    assert_eq!(graph.entities.len(), 1);
    let e = graph.entity(&id).unwrap();
    assert_eq!(e.summary, "Invoices and payment runs.");
    assert_eq!(e.aliases, vec!["invoicing"]);
}

#[tokio::test]
async fn link_and_unlink_resolve_slugs() {
    let (d, _dir) = dispatcher();
    let billing = entity(&d, "billing").await;
    let payments = entity(&d, "payments").await;

    let p = payload(
        &call(
            &d,
            "context_link",
            json!({ "from": "billing", "to": "payments", "rel": "part_of" }),
        )
        .await,
    );
    assert_eq!(p["linked"], true);
    assert!(graph(&d)
        .relations
        .iter()
        .any(|r| r.from == billing && r.to == payments));

    payload(
        &call(
            &d,
            "context_link",
            json!({ "from": "billing", "to": "payments", "rel": "part_of", "remove": true }),
        )
        .await,
    );
    assert!(graph(&d).relations.is_empty());

    let e = error(
        &call(
            &d,
            "context_link",
            json!({ "from": "billing", "to": "nope", "rel": "serves" }),
        )
        .await,
    );
    assert!(
        e.contains("nope") && e.contains("context_record_entity"),
        "{e}"
    );
}

/// The agent's statement names its subject and stands on its own; the
/// user's words, verified, are kept as its proof, and the record is the
/// user's all the same. What is printed is the statement.
#[tokio::test]
async fn a_self_contained_statement_keeps_the_user_s_quote_as_proof() {
    let (d, _dir) = dispatcher();
    seed_session(&d);
    user_said(&d, "t1", "Honestly? We should just collapse it to an icon.");
    entity(&d, "roadmap").await;

    let mut args = decision("roadmap", "The roadmap's port list collapses to an icon");
    args["domain"] = json!("business");
    args["user_quote"] = json!("We should just collapse it to an icon");
    let ok = payload(&call(&d, "context_record_decision", args).await);
    assert_eq!(ok["status"], "confirmed");
    let g = graph(&d);
    let a = g.assertion(ok["id"].as_str().unwrap()).unwrap();
    assert_eq!(a.statement, "The roadmap's port list collapses to an icon");
    assert_eq!(a.status, AssertionStatus::Confirmed);
    assert_eq!(a.source.kind, SourceKind::UserTurn);
    assert_eq!(a.source.reference.as_deref(), Some("t1"));
    assert_eq!(
        a.source.quote.as_deref(),
        Some("We should just collapse it to an icon")
    );

    let served = call(&d, "context_get", json!({ "entities": ["roadmap"] }))
        .await
        .stdout
        .unwrap();
    assert!(
        served.contains(
            "- [adopted] The roadmap's port list collapses to an icon (about: `roadmap`) — because \
             — the user said: \"We should just collapse it to an icon\" (id: "
        ),
        "{served}"
    );
    let overview = render::render_markdown(&compile::overview(&g, 0));
    assert!(
        overview.contains("The roadmap's port list collapses to an icon (about: `roadmap`) (id: "),
        "{overview}"
    );
    assert!(!overview.contains("collapse it"), "{overview}");

    // The quote is held to the statement's limit, whatever the statement.
    let long = format!("Keep the roadmap {}", "very ".repeat(60));
    user_said(&d, "t2", &long);
    let mut args = decision("roadmap", "The roadmap stays");
    args["user_quote"] = json!(long);
    let e = error(&call(&d, "context_record_decision", args).await);
    assert!(e.contains("`user_quote`") && e.contains("300"), "{e}");
}

#[tokio::test]
async fn a_decision_names_its_checkout_when_there_are_several() {
    let (d, _dir) = dispatcher_with_repos(vec!["frontend".into(), "backend".into()]);
    entity(&d, "billing").await;

    let args = decision("billing", "Invoices render server-side");
    let e = error(&call(&d, "context_record_decision", args.clone()).await);
    assert!(
        e.contains("several checkouts") && e.contains("`repo`"),
        "{e}"
    );
    assert!(graph(&d).assertions.is_empty());

    let mut wrong = args.clone();
    wrong["repo"] = json!("mobile");
    let e = error(&call(&d, "context_record_decision", wrong).await);
    assert!(e.contains("frontend, backend"), "{e}");

    let mut named = args;
    named["repo"] = json!("backend");
    let ok = payload(&call(&d, "context_record_decision", named).await);
    let g = graph(&d);
    assert_eq!(
        g.assertion(ok["id"].as_str().unwrap())
            .unwrap()
            .provenance
            .repo
            .as_deref(),
        Some("backend")
    );

    // With one checkout it is implied.
    let (d, _dir) = dispatcher();
    entity(&d, "billing").await;
    let ok = payload(
        &call(
            &d,
            "context_record_decision",
            decision("billing", "One repo"),
        )
        .await,
    );
    assert_eq!(
        graph(&d)
            .assertion(ok["id"].as_str().unwrap())
            .unwrap()
            .provenance
            .repo
            .as_deref(),
        Some(REPO)
    );
}

#[tokio::test]
async fn a_live_repo_addition_is_seen_and_routes_to_its_own_checkout() {
    fn checkout(path: &std::path::Path, marker: &str) -> String {
        std::fs::create_dir_all(path).unwrap();
        let git = |args: &[&str]| {
            let output = crate::git::testing::git_output(path, args);
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            output
        };
        git(&["init", "-q"]);
        std::fs::write(path.join("marker"), marker).unwrap();
        git(&["add", "marker"]);
        git(&[
            "-c",
            "user.name=Context Test",
            "-c",
            "user.email=context@example.test",
            "commit",
            "-qm",
            "seed",
        ]);
        String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_string()
    }

    let (d, dir, checkouts) = dispatcher_with_checkout_state(vec!["frontend".into()]);
    let frontend_sha = checkout(&dir.path().join("frontend"), "frontend");
    let backend_path = dir.path().join("backend");
    let backend_sha = checkout(&backend_path, "backend");
    entity(&d, "billing").await;

    checkouts.lock().unwrap().push(Checkout {
        repo: "backend".into(),
        path: backend_path.clone(),
    });

    let args = decision("billing", "Invoices render server-side");
    let e = error(&call(&d, "context_record_decision", args.clone()).await);
    assert!(
        e.contains("several checkouts") && e.contains("`repo`"),
        "{e}"
    );

    let mut named = args;
    named["repo"] = json!("backend");
    let selected = d.checkout(Some("backend")).unwrap();
    assert_eq!(selected.path, backend_path);
    let ok = payload(&call(&d, "context_record_decision", named).await);
    let assertion = graph(&d)
        .assertion(ok["id"].as_str().unwrap())
        .unwrap()
        .clone();
    assert_eq!(assertion.provenance.repo.as_deref(), Some("backend"));
    assert_eq!(
        assertion.provenance.commit_sha.as_deref(),
        Some(&*backend_sha)
    );
    assert_ne!(
        assertion.provenance.commit_sha.as_deref(),
        Some(&*frontend_sha)
    );
}
