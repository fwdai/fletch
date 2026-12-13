//! GitHub reads and writes shared with the remote dispatcher: connection
//! status, repo clone, and the per-agent PR surfaces (create, state, checks,
//! the fast live tick).

use std::path::Path;
use std::time::Duration;

use crate::error::{Error, Result};
use crate::github::{self as gh, GhRepoSummary, GhStatus, PrState};
use crate::new_project;
use crate::oauth::OAuthProfile;
use crate::supervisor::Supervisor;
use crate::DbState;

/// Ceiling on the profile read that checks a GitHub CLI login before it is
/// adopted: three small requests, so it only trips on a stalled connection.
const PROFILE_TIMEOUT: Duration = Duration::from_secs(30);

use super::files::{agent_repo_checkout, agent_repo_checkout_opt};

/// Whether the app has a working GitHub connection — drives the New Project
/// flow's gating (clone and create both need the API).
pub async fn gh_status_impl() -> Result<GhStatus> {
    gh::auth_status().await
}

/// Whether the GitHub CLI on this machine is signed in — what decides if
/// connecting with its login is offered ahead of the app's own sign-in.
pub async fn gh_cli_login_available_impl() -> bool {
    matches!(gh::cli::login().await, gh::cli::Login::Token(_))
}

/// Connect with the GitHub CLI's login: its token becomes the app's, read from
/// `gh` again at every start and never stored, and a token an earlier sign-in
/// stored is dropped. Returns the profile, as a device-flow sign-in does.
pub async fn github_connect_cli_impl(db: &DbState) -> Result<OAuthProfile> {
    let gh::cli::Login::Token(token) = gh::cli::login().await else {
        return Err(Error::Gh(
            "the GitHub CLI is not signed in — run `gh auth login` in a terminal, or sign in \
             with GitHub here instead"
                .into(),
        ));
    };
    let http = reqwest::Client::builder()
        .user_agent("Fletch")
        .timeout(PROFILE_TIMEOUT)
        .build()
        .map_err(|e| Error::Gh(format!("http client: {e}")))?;
    // Before anything is changed: a login GitHub refuses must not replace a
    // connection that works.
    let profile = crate::oauth::github_profile_for(&http, &token)
        .await
        .map_err(|e| Error::Gh(format!("couldn't use the GitHub CLI's login: {e}")))?;
    {
        let conn = db.lock();
        // The keychain is the write that can refuse; it goes first, so a
        // refusal leaves the connection as it was.
        crate::secrets::delete(&conn, gh::TOKEN_SETTING)?;
        gh::cli::choose(&conn, true)?;
    }
    gh::client::set_token_from(Some(token), gh::client::TokenSource::Cli);
    Ok(profile)
}

/// Drop the GitHub connection — the app returns to local-only mode. A stored
/// token is deleted; the GitHub CLI's own login is `gh`'s and stays.
pub fn github_disconnect_impl(db: &DbState) -> Result<()> {
    {
        let conn = db.lock();
        crate::secrets::delete(&conn, gh::TOKEN_SETTING)?;
        gh::cli::choose(&conn, false)?;
    }
    gh::set_token(None);
    Ok(())
}

/// The authenticated user's GitHub repos, newest first, for the clone picker.
pub async fn gh_repo_list_impl() -> Result<Vec<GhRepoSummary>> {
    gh::repo_list(200).await
}

/// Clone a GitHub repo into `dest_parent/<repo-name>` and register it as a
/// workspace project.
///
/// Shared with the remote dispatcher, so a phone clones and pins through the
/// same path the desktop's New Project dialog uses.
pub async fn clone_repo_impl(
    supervisor: &Supervisor,
    spec: &str,
    dest_parent: &str,
) -> Result<crate::workspace::Workspace> {
    let target = new_project::clone(spec, Path::new(dest_parent)).await?;
    supervisor.add_workspace_repo(target)
}

/// Create a fresh repo locally + on GitHub, then register it as a workspace
/// project. `publish` false keeps it local-only (no GitHub connection yet); the
/// git panel offers "Publish to GitHub" later.
///
/// Shared with the remote dispatcher, so a project created from another machine
/// is seeded, committed and pinned by the same code the desktop runs.
pub async fn create_repo_impl(
    supervisor: &Supervisor,
    name: &str,
    dest_parent: &str,
    private: bool,
    description: Option<&str>,
    publish: bool,
) -> Result<crate::workspace::Workspace> {
    let target =
        new_project::create(name, Path::new(dest_parent), private, description, publish).await?;
    supervisor.add_workspace_repo(target)
}

/// Create a PR for the agent's current branch. Pass empty title/body to
/// auto-fill from commits.
///
/// Shared with the remote dispatcher, so a PR opened from the phone is bound,
/// snapshotted and cross-linked exactly like a desktop one.
pub async fn create_pr_impl(
    supervisor: &Supervisor,
    agent_id: String,
    title: &str,
    body: &str,
    subdir: Option<&str>,
) -> Result<PrState> {
    let (repo, checkout, _hold) = agent_repo_checkout(supervisor, &agent_id, subdir)?;
    let base = repo.base_branch().await;
    let pr = gh::pr_create(&checkout, title, body, &base).await?;
    crate::telemetry::track("pr_opened", serde_json::json!({ "source": "manual" }));
    // Bind the PR to this agent (number + state snapshot) so later lookups
    // don't rely on the (recyclable) branch name. A failure here isn't fatal —
    // the next idle/push poll re-binds it via guarded discovery once the PR
    // shows OPEN — but the helper logs it so the gap is observable, not silent.
    crate::supervisor::bind_pr_snapshot(&supervisor.workspace, &agent_id, &repo.subdir, &pr);
    // If the agent now has PRs in two or more repos, cross-link the whole set
    // in each PR's body (best-effort, off the command's critical path).
    let workspace = supervisor.workspace.clone();
    crate::host::spawn(async move {
        crate::supervisor::sync_pr_set_links(&workspace, &agent_id).await;
    });
    Ok(pr)
}

/// Merge the targeted repo's focused PR.
///
/// A bound PR is merged by number, whatever branch the checkout is on: the
/// focused PR is the one the panel offers to merge, and it need not be the
/// checked-out branch's (see `get_pr_checks_impl`). Unbound, it is the
/// checked-out branch's open PR.
///
/// Shared with the remote dispatcher.
pub async fn merge_pr_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<()> {
    let (repo, checkout, _hold) = agent_repo_checkout(supervisor, agent_id, subdir)?;
    match repo.pr_number {
        Some(number) => gh::pr_merge_number(&repo.repo_path, number as u32).await,
        None => gh::pr_merge(&checkout).await,
    }
}

/// Focus one of a checkout's PRs: rebind the checkout to PR `number`, which
/// must already be in its set. Local only — no GitHub call; the watcher
/// re-reads the newly focused PR on its next sweep.
///
/// Shared with the remote dispatcher.
pub fn set_focused_pr_impl(
    supervisor: &Supervisor,
    ctx: &crate::host::EngineCtx,
    agent_id: &str,
    subdir: Option<&str>,
    number: u32,
) -> Result<PrState> {
    supervisor.set_focused_pr(ctx, agent_id, subdir, number)
}

/// Check out the head branch of one of a checkout's PRs and focus it
/// (`Supervisor::checkout_pr`): refused while the agent, a delegation or a
/// local review is in the checkout, or while its tree has uncommitted work.
///
/// Shared with the remote dispatcher.
pub async fn checkout_pr_impl(
    supervisor: &Supervisor,
    ctx: &crate::host::EngineCtx,
    agent_id: &str,
    subdir: Option<&str>,
    number: u32,
) -> Result<PrState> {
    supervisor.checkout_pr(ctx, agent_id, subdir, number).await
}

/// Fetch and return the current PR state for the agent's primary repo: by
/// bound number when one is recorded (with the persisted snapshot as the
/// fallback when GitHub is unreachable), else discovered by branch. Unbound
/// merged/closed PRs on a recycled branch are included here for panel
/// display, though the app-wide paths never claim them as the agent's.
///
/// Shared with the remote dispatcher.
pub async fn get_pr_state_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<PrState>> {
    Ok(crate::supervisor::resolve_pr_state(
        &supervisor.workspace,
        agent_id,
        subdir,
        // Called after a user action (create/merge/push, a delegated git op), so
        // a new PR is plausible right now — worth the branch scan immediately.
        crate::supervisor::Discovery::Forced,
    )
    .await
    .map(|(pr, _bound)| pr))
}

/// Fetch the PR merge gate + per-check detail (spec §6). Best-effort: any
/// failure (no PR, gh missing, API error) returns `None` and the panel falls
/// back to `mergeable`-only behavior.
///
/// Shared with the remote dispatcher.
pub async fn get_pr_checks_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<gh::PrChecks>> {
    let Some((repo, checkout)) = agent_repo_checkout_opt(supervisor, agent_id, subdir)? else {
        return Ok(None);
    };
    // A bound PR is read by number — the same conditional REST read the panel's
    // fast tick (`get_pr_live_impl`) makes, so it shares that tick's ETag cache
    // — whatever branch the checkout is on or has recorded: the focused PR need
    // not be the checked-out branch's, and an agent that branched on its own
    // records none.
    if let Some(number) = repo.pr_number {
        return Ok(
            gh::pr_checks_live(&checkout, Some(&repo.repo_path), number as u32)
                .await
                .unwrap_or(None),
        );
    }
    // Unbound: the checked-out branch's PR, if any. A detached HEAD (never
    // pushed) answers `None` before any request.
    Ok(gh::pr_checks(&checkout).await.unwrap_or(None))
}

/// The Git panel's fast tick: PR state + CI, both over ETag-conditional REST.
///
/// GitHub does not count a `304 Not Modified` against the primary rate limit, so
/// this poll is free whenever nothing has changed — which lets the panel run a
/// tight cadence without spending the GraphQL points budget that the review
/// threads (`get_pr_threads`) still need.
///
/// State comes from the shared `resolve_pr_state`, not a bespoke read, so this
/// path inherits its policy rather than restating it: **merged** served from the
/// database with no network, a failed fetch **degrading to the last persisted
/// snapshot** instead of erasing a badge GitHub already confirmed, and a
/// discovered OPEN PR **adopted** (bound) so later ticks stop re-discovering it.
///
/// `Ok(None)` therefore means "this repo has no PR" — a real, renderable answer
/// — and is no longer conflated with "the lookup failed". The frontend relies on
/// that distinction to decide whether writing `null` is safe.
///
/// Autopilot polls this, so a sleeping box is not woken for it
/// ([`crate::exec::passive`]): a bound PR is read through the source repo's
/// origin, which the checkout shares; an unbound one waits for the box.
///
/// Shared with the remote dispatcher.
pub async fn get_pr_live_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<gh::PrLive>> {
    crate::exec::passive(pr_live(supervisor, agent_id, subdir)).await
}

async fn pr_live(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<gh::PrLive>> {
    let Some((state, _bound)) = crate::supervisor::resolve_pr_state(
        &supervisor.workspace,
        agent_id,
        subdir,
        // A background poll: an unbound repo scans on an interval rather than
        // paying a point every tick for the same "still no PR".
        crate::supervisor::Discovery::Throttled,
    )
    .await
    else {
        return Ok(None);
    };
    // CI only matters while the PR is open: the panel renders it for no other
    // state, and a settled PR's checks can't change.
    if !matches!(state.state, gh::PrStatus::Open) {
        return Ok(Some(gh::PrLive {
            state,
            checks: None,
        }));
    }
    let Some((repo, checkout)) = agent_repo_checkout_opt(supervisor, agent_id, subdir)? else {
        return Ok(Some(gh::PrLive {
            state,
            checks: None,
        }));
    };
    let checks = gh::pr_checks_live(&checkout, Some(&repo.repo_path), state.number)
        .await
        .unwrap_or(None);
    Ok(Some(gh::PrLive { state, checks }))
}

/// The Git panel's slow tick: every unresolved review thread of the checkout —
/// the local reviewer's findings, then the focused open PR's GitHub threads
/// (Greptile / other bots / humans) flattened to each thread's root comment.
/// One merged set, so the panel, the ladder, autopilot and the agent's
/// `pr_threads` op all read the same threads (`review::threads_for`).
/// Passive like [`get_pr_live_impl`].
///
/// Shared with the remote dispatcher.
pub async fn get_pr_threads_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<gh::PrComments>> {
    crate::exec::passive(crate::review::threads_for(supervisor, agent_id, subdir)).await
}
