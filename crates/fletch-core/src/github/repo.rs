//! Account/discovery for the New Project flow: auth probe, repo listing,
//! clone, and create-and-push.

use std::path::Path;

use serde_json::json;

use crate::error::{Error, Result};

use super::client;
use super::pr::detailed_rest_error;
use super::query::{require_current_branch, require_repo_ref};
use super::types::*;

/// The repository a checkout's origin points at, over REST. `Ok(None)` when
/// GitHub answers anything but success for it (a repository the token
/// cannot see).
pub async fn repo_view(checkout: &Path) -> Result<Option<RepoInfo>> {
    let (owner, repo) = require_repo_ref(checkout).await?;
    let client = client::Client::new()?;
    let (status, body) = client
        .rest_get_conditional(&format!("/repos/{owner}/{repo}"))
        .await?;
    if !status.is_success() {
        return Ok(None);
    }
    Ok(Some(parse_repo_info(&body)))
}

/// The REST repository object → [`RepoInfo`]. Merge-method flags default to
/// permitted when absent, as GitHub's defaults are.
pub(crate) fn parse_repo_info(body: &serde_json::Value) -> RepoInfo {
    let flag = |key: &str, default: bool| body[key].as_bool().unwrap_or(default);
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_string();
    RepoInfo {
        full_name: text("full_name"),
        url: text("html_url"),
        private: flag("private", false),
        archived: flag("archived", false),
        default_branch: text("default_branch"),
        allow_squash_merge: flag("allow_squash_merge", true),
        allow_merge_commit: flag("allow_merge_commit", true),
        allow_rebase_merge: flag("allow_rebase_merge", true),
        delete_branch_on_merge: flag("delete_branch_on_merge", false),
        has_issues: flag("has_issues", true),
        description: body["description"]
            .as_str()
            .filter(|d| !d.is_empty())
            .map(str::to_string),
    }
}

#[cfg(test)]
mod repo_info_tests {
    use super::parse_repo_info;
    use serde_json::json;

    #[test]
    fn repo_info_reads_visibility_default_branch_and_merge_methods() {
        let info = parse_repo_info(&json!({
            "full_name": "fwdai/fletch", "html_url": "https://github.com/fwdai/fletch",
            "private": true, "archived": false, "default_branch": "main",
            "allow_squash_merge": false, "allow_merge_commit": true, "allow_rebase_merge": true,
            "delete_branch_on_merge": true, "has_issues": true, "description": ""
        }));
        assert_eq!(info.full_name, "fwdai/fletch");
        assert!(info.private);
        assert_eq!(info.default_branch, "main");
        assert!(!info.allow_squash_merge);
        assert!(info.delete_branch_on_merge);
        assert_eq!(info.description, None, "a blank description is none");

        let sparse = parse_repo_info(&json!({ "full_name": "o/r" }));
        assert!(
            sparse.allow_squash_merge && sparse.allow_merge_commit && sparse.allow_rebase_merge,
            "absent merge flags read as GitHub's permissive defaults"
        );
        assert!(!sparse.private);
    }
}

/// GitHub connection probe. Never errors — no token, an invalid token, and a
/// network failure all report as not-authenticated fields, not failures.
pub async fn auth_status() -> Result<GhStatus> {
    let disconnected = GhStatus {
        installed: true,
        authenticated: false,
        login: None,
        source: None,
    };
    // The CLI's login is `gh`'s to change: ask it before answering for it.
    super::cli::sync().await;
    let Ok(client) = client::Client::new() else {
        return Ok(disconnected);
    };
    // Read with the client, so the source is the one of the token it probes.
    let source = client::token_source();
    let Ok(data) = client.graphql("query{viewer{login}}", json!({})).await else {
        return Ok(disconnected);
    };
    Ok(match data["viewer"]["login"].as_str() {
        Some(login) => GhStatus {
            installed: true,
            authenticated: true,
            login: Some(login.to_string()),
            source: source.map(client::TokenSource::as_str),
        },
        None => disconnected,
    })
}

/// List repos the user can clone (most-recently-updated first): owned,
/// collaborator, and org repos. The New Project picker filters client-side.
pub async fn repo_list(limit: u32) -> Result<Vec<GhRepoSummary>> {
    let client = client::Client::new()?;
    let query = r#"query($first:Int!,$after:String){
  viewer{
    repositories(first:$first, after:$after,
                 orderBy:{field:UPDATED_AT,direction:DESC},
                 affiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER]){
      nodes{ nameWithOwner description isPrivate updatedAt }
      pageInfo{ hasNextPage endCursor }
    }
  }
}"#;
    let mut repos = Vec::new();
    let mut cursor: Option<String> = None;
    while (repos.len() as u32) < limit {
        let first = (limit - repos.len() as u32).min(100);
        let data = client
            .graphql(query, json!({ "first": first, "after": cursor }))
            .await?;
        let page = &data["viewer"]["repositories"];
        for n in page["nodes"].as_array().cloned().unwrap_or_default() {
            repos.push(GhRepoSummary {
                name_with_owner: n["nameWithOwner"].as_str().unwrap_or_default().to_string(),
                description: n["description"]
                    .as_str()
                    .filter(|d| !d.is_empty())
                    .map(str::to_string),
                is_private: n["isPrivate"].as_bool().unwrap_or(false),
                updated_at: n["updatedAt"].as_str().unwrap_or_default().to_string(),
            });
        }
        if !page["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false) {
            break;
        }
        cursor = page["pageInfo"]["endCursor"].as_str().map(str::to_string);
    }
    Ok(repos)
}

/// The URL `git clone` should use for a repo spec: `owner/repo` becomes an
/// https github.com URL (authenticated via `git_auth_env`); full https/ssh
/// URLs pass through untouched (ssh uses the user's own keys).
fn clone_url(spec: &str) -> String {
    if spec.contains("://") || spec.starts_with("git@") {
        spec.to_string()
    } else {
        format!("https://github.com/{}.git", spec.trim_end_matches(".git"))
    }
}

/// Clone `spec` (an `owner/repo`, an https URL, or an ssh URL) into `target`.
/// No timeout — a large repo can legitimately take minutes; the caller
/// (`new_project::clone`) self-heals a wedged partial clone by removing it.
pub async fn repo_clone(spec: &str, target: &Path) -> Result<()> {
    let target = target
        .to_str()
        .ok_or_else(|| Error::InvalidPath(target.display().to_string()))?;
    let mut cmd = crate::git_dist::bare_command();
    cmd.args(["clone", &clone_url(spec), target]);
    for (k, v) in client::git_auth_env() {
        cmd.env(k, v);
    }
    let out = cmd.output().await?;
    if !out.status.success() {
        return Err(Error::Gh(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(())
}

/// Create a GitHub repo from the existing git repo at `target` and push its
/// current branch. `target` must already be a git repo with at least one
/// commit. Serves both the New Project create flow and the git panel's
/// "Publish to GitHub" for a local-only project. Returns the repo's web URL.
pub async fn repo_create_and_push(
    target: &Path,
    name: &str,
    private: bool,
    description: Option<&str>,
) -> Result<String> {
    let client = client::Client::new()?;
    let mut body = json!({ "name": name, "private": private });
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        body["description"] = json!(desc);
    }
    let (status, resp) = client
        .rest(reqwest::Method::POST, "/user/repos", Some(&body))
        .await?;
    if !status.is_success() {
        return Err(Error::Gh(format!(
            "repo create failed: {}",
            detailed_rest_error(&resp),
        )));
    }
    let full_name = resp["full_name"]
        .as_str()
        .ok_or_else(|| Error::Gh("repo created but response had no full_name".into()))?;

    crate::git::remote_add(
        target,
        "origin",
        &format!("https://github.com/{full_name}.git"),
    )
    .await?;
    let branch = require_current_branch(target, "publish").await?;
    // The user's own repo is what is pushed, so it is its own source — which
    // the publication layer publishes as it stands: its history is the user's,
    // other committers and all, and already signed as the user chose.
    crate::git::publish(
        &crate::git::Publication {
            checkout: target,
            source_repo: target,
            branch: &branch,
            force: false,
        },
        crate::git::Tip::Branch,
    )
    .await?;
    Ok(format!("https://github.com/{full_name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{
        pr_checks, pr_checks_live, pr_list, pr_threads_number, pr_view, pr_view_number,
    };

    #[test]
    fn clone_url_forms() {
        assert_eq!(
            clone_url("fwdai/fletch"),
            "https://github.com/fwdai/fletch.git"
        );
        assert_eq!(
            clone_url("https://github.com/fwdai/fletch.git"),
            "https://github.com/fwdai/fletch.git",
        );
        assert_eq!(
            clone_url("git@github.com:fwdai/fletch.git"),
            "git@github.com:fwdai/fletch.git",
        );
    }

    /// Live read-path check against the real GitHub API, using this repo's
    /// own checkout as the fixture. Read-only — never creates or merges
    /// anything. Ignored by default (needs a token + network); run with:
    ///
    ///   FLETCH_GITHUB_TOKEN=$(gh auth token) cargo test github_live -- --ignored
    #[tokio::test]
    #[ignore]
    // The guard must span the awaits — that's its purpose (no other test may
    // touch the token registry while live calls run). Single test, no
    // re-entrancy, so the lint's deadlock scenario can't occur.
    #[allow(clippy::await_holding_lock)]
    async fn github_live_read_ops() {
        let _guard = client::test_token_lock();
        let token =
            std::env::var("FLETCH_GITHUB_TOKEN").expect("set FLETCH_GITHUB_TOKEN to a token");
        client::set_token(Some(token));
        // cargo test runs in crates/fletch-core; the repo root is two up.
        let repo = std::env::current_dir()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();

        let status = auth_status().await.unwrap();
        assert!(status.authenticated, "token must authenticate");
        assert!(status.login.is_some(), "viewer login must resolve");

        let repos = repo_list(3).await.unwrap();
        assert!(!repos.is_empty(), "repo list must return something");
        assert!(repos.iter().all(|r| r.name_with_owner.contains('/')));

        // Branch-PR resolution against whatever branch is checked out: a PR
        // (if one exists) must parse into a coherent state, and the heavier
        // checks/comments lookups for the same branch must not error.
        if let Some(pr) = pr_view(&repo).await.unwrap() {
            assert!(pr.number > 0);
            assert!(pr.url.starts_with("https://github.com/"));
            // By-number state now reads over conditional REST while the branch
            // lookup above stays on GraphQL — so this equality is also the
            // cross-transport parity check on the two state parsers.
            let by_number = pr_view_number(&repo, None, pr.number)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(by_number.number, pr.number);
            assert_eq!(by_number.state, pr.state);
            assert_eq!(by_number.url, pr.url);
            assert_eq!(by_number.title, pr.title);
            // Re-read is served conditionally (304 -> cache) and must be
            // identical — that equality is the whole point of the ETag path.
            let again = pr_view_number(&repo, None, pr.number)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(again.number, by_number.number);
            assert_eq!(again.state, by_number.state);

            let checks = pr_checks(&repo).await.unwrap();
            assert!(checks.is_some(), "checks must resolve for an existing PR");
            // The panel's CI tick over conditional REST. Only meaningful for an
            // open PR; a settled one has no rollup to report.
            if matches!(pr.state, PrStatus::Open) {
                let live = pr_checks_live(&repo, None, pr.number)
                    .await
                    .unwrap()
                    .expect("CI rollup must resolve for an open PR");
                // Same commit, so the REST rollup must agree with the GraphQL
                // one on the totals — the pagination fix is what makes this
                // hold for commits with more than one page of checks.
                let graphql = checks.unwrap();
                assert_eq!(live.total, graphql.total);
                assert_eq!(live.failed, graphql.failed);
                assert_eq!(live.passed, graphql.passed);
                assert_eq!(live.rollup, graphql.rollup);
            }

            // The slow GraphQL tick: review threads must not error.
            let _ = pr_threads_number(&repo, None, pr.number).await.unwrap();
        }

        // A PR number that can't exist maps to None, not an error.
        assert!(pr_view_number(&repo, None, 999_999_999)
            .await
            .unwrap()
            .is_none());

        let prs = pr_list(&repo, 5).await.unwrap();
        assert!(prs.len() <= 5);

        client::set_token(None);
    }
}
