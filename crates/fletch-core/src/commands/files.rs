//! File panel — browse the checkout, view & edit file contents — plus the
//! shared agent → repo → checkout resolution helpers the rest of the command
//! modules build on.
//!
//! The engine half: the path-safety guard, the repo → checkout resolution and
//! the read surfaces the remote dispatcher calls. The `#[tauri::command]`
//! wrappers the desktop's file panel invokes live in
//! `src-tauri/src/commands/files.rs` and reach in here.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::git;
use crate::git_state::{self, FileStatus, StatusKind};
use crate::supervisor::{CheckoutHold, Supervisor};
use crate::workspace::{AgentStatus, TrackedRepo};

/// Which ref the Code panel's diff surfaces measure against — the user's
/// persisted base switch. `Fork` is everything the agent changed in this
/// workspace (vs the checkout's fork point — see [`git::resolve_base`]); `Head`
/// is only uncommitted work (vs the checkout's latest commit), matching the base
/// the file lists already use (`git_state::query` reads status/numstat vs HEAD).
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffBaseMode {
    #[default]
    Fork,
    Head,
}

impl DiffBaseMode {
    /// The ref the per-file diff surfaces read against. `Fork` degrades to
    /// `Head` when the fork point can't be resolved in this checkout: showing
    /// only uncommitted work is a true, if partial, answer, where falling back
    /// to a branch name would invent changes the agent never made.
    fn diff_ref(self, base: &git::ResolvedBase) -> String {
        match self {
            DiffBaseMode::Head => "HEAD".to_string(),
            DiffBaseMode::Fork => base
                .fork_point
                .clone()
                .unwrap_or_else(|| "HEAD".to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// File panel — browse the checkout, view & edit file contents.
// ---------------------------------------------------------------------------

/// Largest file the viewer will load. Bigger files report `too_large` so
/// the UI shows a "no preview" notice instead of choking the editor.
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// One entry in an arbitrary directory listing (for the composer's `@`
/// file-mention autocomplete when the user types a filesystem path, and for
/// the folder pickers).
#[derive(Serialize)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    /// Whether this directory is a git repository (it holds a `.git`), so a
    /// folder picker can mark the repositories without opening each one. Always
    /// false for a file — the check is only worth a stat on a directory.
    pub is_repo: bool,
}

/// A directory listing plus the absolute path that was listed, so the
/// caller can build absolute attachment paths from entry names.
#[derive(Serialize)]
pub struct DirListing {
    /// Absolute, tilde-expanded directory that was read.
    pub base: String,
    /// Directories first, then by name — and never more than the cap in
    /// `list_dir_impl`.
    pub entries: Vec<DirEntry>,
    /// Whether the directory held more entries than the cap, so a picker can
    /// say that what it is showing is not all of it.
    pub truncated: bool,
}

/// One entry in the checkout file list. Directories are derived on the
/// frontend from the path segments; only files are sent over IPC.
#[derive(Serialize)]
pub struct CheckoutFile {
    pub path: String,
    /// Git status vs the parent branch: "M" | "A" | "D" | "R" (None = clean).
    pub status: Option<String>,
    pub additions: u32,
    pub deletions: u32,
}

/// A single file's contents plus the metadata the editor needs.
#[derive(Serialize)]
pub struct CheckoutFileContents {
    pub text: String,
    /// File-extension hint (e.g. "ts", "rs", "py"); "" when unknown.
    pub lang: String,
    pub status: Option<String>,
    /// 1-indexed line numbers the agent added / modified (change gutter).
    pub chg_add: Vec<u32>,
    pub chg_mod: Vec<u32>,
    pub binary: bool,
    pub too_large: bool,
    /// The file is not on disk: deleted (its `text` is then what it held), or
    /// never there. An editor's first save of it expects exactly that
    /// ([`Expected::Missing`]).
    pub missing: bool,
    /// The file as an image the webview can draw, when it is one. A raster
    /// image is `binary` with no `text`; an SVG carries both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<CheckoutImage>,
}

/// An image's bytes for an `<img>`: `data:{mime};base64,{data}`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CheckoutImage {
    pub mime: &'static str,
    pub data: String,
}

/// `bytes` as an image to preview, told from the bytes themselves (an ICO as
/// its largest embedded PNG). An SVG is taken only from a `.svg`: its sniff is
/// "text that mentions `<svg`", which a component's source does too.
fn preview_image(lang: &str, bytes: &[u8]) -> Option<CheckoutImage> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let (bytes, mime) = crate::icon_detect::image::normalize(bytes.to_vec())?;
    if mime == "image/svg+xml" && lang != "svg" {
        return None;
    }
    Some(CheckoutImage {
        mime,
        data: STANDARD.encode(bytes),
    })
}

/// Collapse a rich git status into the single-letter code the panel renders.
/// Untracked reads as added; conflicted reads as modified.
fn status_code(kind: &StatusKind) -> &'static str {
    match kind {
        StatusKind::Modified | StatusKind::Conflicted => "M",
        StatusKind::Added | StatusKind::Untracked => "A",
        StatusKind::Deleted => "D",
        StatusKind::Renamed => "R",
    }
}

/// Map a path's extension to a language hint for the highlighter.
fn lang_for(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Join a caller-supplied relative path onto the checkout root, rejecting
/// anything that could escape it — lexically (absolute paths, `..`, drive
/// prefixes) *and* through symlinks.
///
/// The symlink half is the load-bearing one. Every command below runs in the
/// **host** process, unsandboxed, while the checkout's contents belong to the
/// agent — which can plant a symlink at any path it likes. `fs::write`,
/// `fs::rename` and friends all follow symlinks, so a lexically-clean
/// `README.md` that happens to be a link to `~/.zshrc` would let the file
/// panel's Save write outside the workspace (and its viewer read outside it).
/// Same guard `agent_profile` applies to agent-planted links, applied at the
/// seam where a renderer-supplied path becomes a host filesystem operation.
///
/// Symlinks that stay *inside* the checkout are allowed — repos legitimately
/// contain them — so the test is where the path resolves, not whether a link
/// was traversed. Only the existing prefix can be resolved (these commands also
/// create new files), which leaves a narrow window where the agent replaces a
/// not-yet-existing leaf with a link between this check and the caller's write.
/// Closing that needs `O_NOFOLLOW`-per-component `openat` plumbing; the planted
/// trap this does close is persistent and needs no race to spring.
pub fn safe_join(checkout: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    let escapes = p.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    if p.is_absolute() || escapes || rel.is_empty() {
        return Err(Error::InvalidPath(rel.to_string()));
    }
    let joined = checkout.join(p);
    // Compare fully-resolved forms: the checkout path itself reaches us through
    // `~/.fletch/workspaces/…`, which on macOS may sit under a symlinked
    // prefix, so resolving only one side would reject every legitimate path.
    let root = resolve(checkout);
    if !resolve(&joined).starts_with(&root) || escapes_via_symlink(&root, checkout, p) {
        return Err(Error::InvalidPath(rel.to_string()));
    }
    Ok(joined)
}

/// Symlink-resolve the longest existing prefix of `p`, keeping the rest.
fn resolve(p: &Path) -> PathBuf {
    crate::sandbox::policy::resolve_existing_prefix(p)
}

/// Cap on link hops per component, mirroring the kernel's `SYMLOOP_MAX`. A
/// cycle (`x` → `y` → `x`) never terminates on its own; the kernel answers
/// `ELOOP` and so do we, by refusing the path.
const MAX_SYMLINK_HOPS: usize = 32;

/// Whether walking `rel` under `checkout` leaves `root` by way of a symlink.
///
/// This is a second pass because resolving the longest existing prefix alone
/// misses the sharpest case: a **dangling** symlink. `canonicalize` fails on
/// one, so the leaf is re-appended verbatim and the path reads as an ordinary
/// in-checkout file — while `fs::write` would happily follow it and *create*
/// the outside target. Reading the links explicitly catches that, and catches
/// it before the file exists. In-tree links resolve back under `root` and pass.
///
/// Each component's links are followed to the **end of the chain**, not one
/// hop. A single hop is not enough: `a` → `b` → `/outside/nope` has an entirely
/// innocent first hop (`b` is in the checkout), and with a dangling tail
/// `resolve` can't see past it either — it gives up at the missing target and
/// re-anchors the remainder under the checkout. `fs::write` has no such trouble
/// and follows all the way to `/outside/nope`, creating it.
fn escapes_via_symlink(root: &Path, checkout: &Path, rel: &Path) -> bool {
    let mut cur = checkout.to_path_buf();
    for component in rel.components() {
        cur.push(component);
        for hop in 0.. {
            let Ok(meta) = std::fs::symlink_metadata(&cur) else {
                // Nothing here yet, so it isn't a link — and nothing can exist
                // beneath a path that doesn't exist.
                return false;
            };
            if !meta.file_type().is_symlink() {
                break;
            }
            if hop >= MAX_SYMLINK_HOPS {
                return true; // cycle or absurd nesting — fail closed
            }
            let Ok(target) = std::fs::read_link(&cur) else {
                return true; // unreadable link — fail closed
            };
            let absolute = if target.is_absolute() {
                target
            } else {
                cur.parent().unwrap_or(checkout).join(target)
            };
            // `resolve` both collapses a fully-resolvable chain in one step and
            // normalizes any `..` in the target; where it stalls (a dangling
            // hop) the loop reads the next link itself.
            cur = resolve(&absolute);
            if !cur.starts_with(root) {
                return true;
            }
        }
    }
    false
}

// ── Agent → repo → checkout resolution ────────────────────────────
// Nearly every git/PR command operates on the agent's *primary* (first) repo.
// These helpers centralize that resolution — and its error strings — so the
// command bodies stay focused on the git/gh call they actually make.

/// The agent's primary (first) repo, or an error if the agent has no repos.
pub fn primary_repo(supervisor: &Supervisor, agent_id: &str) -> Result<TrackedRepo> {
    supervisor
        .workspace
        .agent(agent_id)?
        .repos
        .into_iter()
        .next()
        .ok_or_else(|| Error::Other("agent has no repos".into()))
}

/// The agent's primary repo paired with its checkout path.
pub fn primary_repo_checkout(
    supervisor: &Supervisor,
    agent_id: &str,
) -> Result<(TrackedRepo, PathBuf)> {
    let repo = primary_repo(supervisor, agent_id)?;
    let checkout = repo.checkout_path(agent_id)?;
    Ok((repo, checkout))
}

/// The tracked repo a panel command targets: the one whose `subdir` matches,
/// or the primary when no subdir is given — which keeps every single-repo
/// caller (and old frontends that don't pass the arg) byte-identical. Every
/// caller acts in the checkout, so it comes held: keep the hold for as long
/// as the action runs, and no move between sandboxes starts under it; while
/// one has the checkouts, or left them unsettled, this refuses
/// (`Supervisor::hold_checkouts`).
pub fn agent_repo_checkout(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<(TrackedRepo, PathBuf, CheckoutHold)> {
    let hold = supervisor.hold_checkouts(agent_id)?;
    let (repo, checkout) = match subdir {
        None => primary_repo_checkout(supervisor, agent_id)?,
        Some(s) => {
            let record = supervisor.workspace.agent(agent_id)?;
            let repo = record
                .repos
                .into_iter()
                .find(|r| r.subdir == s)
                .ok_or_else(|| Error::Other(format!("agent has no tracked repo {s:?}")))?;
            let checkout = repo.checkout_path(agent_id)?;
            (repo, checkout)
        }
    };
    Ok((repo, checkout, hold))
}

/// Best-effort variant for read-only lookups (git / PR state): returns `None`
/// instead of an error when the agent or its repo can't be resolved, so callers
/// can degrade gracefully rather than surfacing a failure.
pub fn agent_repo_checkout_opt(
    supervisor: &Supervisor,
    agent_id: &str,
    subdir: Option<&str>,
) -> Result<Option<(TrackedRepo, PathBuf)>> {
    let Ok(record) = supervisor.workspace.agent(agent_id) else {
        return Ok(None);
    };
    let repo = match subdir {
        None => record.repos.into_iter().next(),
        Some(s) => record.repos.into_iter().find(|r| r.subdir == s),
    };
    let Some(repo) = repo else {
        return Ok(None);
    };
    let checkout = repo.checkout_path(agent_id)?;
    Ok(Some((repo, checkout)))
}

/// Whether `agent`'s checkouts are still being provisioned, and so can't be
/// described yet.
///
/// The spawn path writes the agent row and announces it — so the panels start
/// polling — before the provisioning task has finished cloning (see
/// `supervisor::lifecycle::spawn`). A `git status` inside that window is
/// accurate but meaningless: every file the clone hasn't written yet reads as
/// deleted, and the ones it just wrote read as untracked, so the Git and Code
/// panels would flash a thousand phantom changes before settling. Provisioning
/// is the first phase of `Spawning`, so that status is the readiness signal.
///
/// Read through [`Supervisor::status_of`], never off a stored record: runtime
/// status lives only in the supervisor's in-memory map, and the DB-derived
/// status on a record rests at `Idle` (`workspace::derive_status`), so a
/// record-based check would never see `Spawning`.
///
/// Read-only surfaces only. The git *write* paths (commit / push / PR) resolve
/// their checkouts through [`agent_repo_checkout`] and must keep working
/// throughout a spawn, so they deliberately don't consult this.
pub fn checkout_pending(supervisor: &Supervisor, agent_id: &str) -> bool {
    matches!(supervisor.status_of(agent_id), Some(AgentStatus::Spawning))
}

/// The agent's branch name, or an error if the checkout has no branch yet.
pub fn repo_branch(repo: &TrackedRepo) -> Result<&str> {
    repo.branch
        .as_deref()
        .ok_or_else(|| Error::Other("agent has no branch yet".into()))
}

/// Resolve the agent's primary checkout and its base (the fork point used for
/// file-tree / per-file diffs).
async fn primary_checkout(
    supervisor: &Supervisor,
    agent_id: &str,
) -> Result<(PathBuf, git::ResolvedBase)> {
    let (repo, checkout) = primary_repo_checkout(supervisor, agent_id)?;
    let base = repo.resolve_base(&checkout).await;
    Ok((checkout, base))
}

/// Split a repo-prefixed Code-tab path (`"<subdir>/<rel>"`) into its tracked
/// repo and the checkout-relative remainder. Only ever called for multi-repo
/// agents — a single-repo agent's paths are never prefixed (all prefix logic
/// is gated on `repos.len() > 1`), so a real top-level directory that happens
/// to share a repo's name can't be misrouted here.
fn split_repo_path<'a>(repos: &'a [TrackedRepo], path: &str) -> Result<(&'a TrackedRepo, String)> {
    let (first, rest) = path.split_once('/').unwrap_or((path, ""));
    let repo = repos.iter().find(|r| r.subdir == first).ok_or_else(|| {
        let known: Vec<&str> = repos.iter().map(|r| r.subdir.as_str()).collect();
        Error::InvalidPath(format!(
            "{path:?} must start with one of the agent's repo folders: {}",
            known.join(", ")
        ))
    })?;
    if rest.is_empty() {
        return Err(Error::InvalidPath(format!(
            "{path:?} names a repo folder itself, not a path inside it"
        )));
    }
    Ok((repo, rest.to_string()))
}

/// Resolve a Code-tab path to the checkout it lives in, to act in it:
/// `(checkout root, resolved base, checkout-relative path, hold)`. Handed out
/// held, as [`agent_repo_checkout`] is: keep the hold for as long as the
/// action runs, and no move between sandboxes starts under it; while one has
/// the checkouts, or left them unsettled, this refuses. Reading only, without
/// a hold: [`checkout_scope_for_read`].
pub async fn checkout_scope_for_path(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
) -> Result<(PathBuf, git::ResolvedBase, String, CheckoutHold)> {
    let hold = supervisor.hold_checkouts(agent_id)?;
    let (checkout, base, rel) = checkout_scope_for_read(supervisor, agent_id, path).await?;
    Ok((checkout, base, rel, hold))
}

/// [`checkout_scope_for_path`] for a read, which no move needs to wait for:
/// single-repo agents use the primary checkout with the path unchanged — the
/// exact legacy behavior. For a multi-repo agent every tree path is prefixed
/// with the repo's `subdir` (see `list_checkout_tree`), so the first segment
/// picks the checkout.
pub async fn checkout_scope_for_read(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
) -> Result<(PathBuf, git::ResolvedBase, String)> {
    let record = supervisor.workspace.agent(agent_id)?;
    if record.repos.len() <= 1 {
        let (checkout, base) = primary_checkout(supervisor, agent_id).await?;
        return Ok((checkout, base, path.to_string()));
    }
    let (repo, rel) = split_repo_path(&record.repos, path)?;
    let checkout = repo.checkout_path(agent_id)?;
    let base = repo.resolve_base(&checkout).await;
    Ok((checkout, base, rel))
}

/// One checkout's file list (tracked + untracked, deleted dropped), each
/// tagged with its git status vs `base`. `prefix` (a repo's subdir) is
/// prepended to every path for multi-repo agents' virtual roots.
async fn checkout_tree_files(
    checkout: &Path,
    base: &git::ResolvedBase,
    prefix: Option<&str>,
) -> Vec<CheckoutFile> {
    let state = git_state::query(checkout, base).await.ok();
    let status_for = |path: &str| -> Option<&FileStatus> {
        state.as_ref()?.files.iter().find(|f| f.path == path)
    };

    let mut paths: BTreeSet<String> = git::list_files(checkout)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Some(s) = &state {
        for f in &s.files {
            // A deleted file is gone from disk, so a file tree shouldn't show
            // it — and `ls-files --cached` still lists it (it's in the index),
            // so we must actively remove it. Everything else (untracked adds,
            // modifications) belongs in the tree.
            if matches!(f.kind, StatusKind::Deleted) {
                paths.remove(&f.path);
            } else {
                paths.insert(f.path.clone());
            }
        }
    }

    paths
        .into_iter()
        .map(|path| {
            let st = status_for(&path);
            CheckoutFile {
                status: st.map(|f| status_code(&f.kind).to_string()),
                additions: st.map(|f| f.additions).unwrap_or(0),
                deletions: st.map(|f| f.deletions).unwrap_or(0),
                path: match prefix {
                    Some(p) => format!("{p}/{path}"),
                    None => path,
                },
            }
        })
        .collect()
}

/// Shared with the remote dispatcher.
pub async fn list_checkout_tree_impl(
    supervisor: &Supervisor,
    agent_id: &str,
) -> Result<Vec<CheckoutFile>> {
    let record = supervisor.workspace.agent(agent_id)?;
    // Still cloning: fail rather than list a half-written tree. The explorer
    // treats a failed listing as "keep waiting" and holds its Loading… state.
    if checkout_pending(supervisor, agent_id) {
        return Err(Error::Other("workspace is still being provisioned".into()));
    }
    if record.repos.len() <= 1 {
        let (checkout, base) = primary_checkout(supervisor, agent_id).await?;
        return Ok(checkout_tree_files(&checkout, &base, None).await);
    }
    let mut out = Vec::new();
    for repo in &record.repos {
        // One broken checkout shouldn't blank the whole tree — skip it and
        // keep listing the others.
        let Ok(checkout) = repo.checkout_path(agent_id) else {
            continue;
        };
        let base = repo.resolve_base(&checkout).await;
        out.extend(checkout_tree_files(&checkout, &base, Some(&repo.subdir)).await);
    }
    Ok(out)
}

/// Every file changed in the agent's checkouts as `base_mode` measures it:
/// since the fork point, committed or not (`Fork`), or only uncommitted work
/// (`Head`). `Fork` is an error where no fork point resolves, so the client
/// can say it is showing less than asked rather than pass a HEAD list off as
/// the whole; the client already has the uncommitted list from its git poll.
/// A multi-repo agent's paths carry their checkout's subdir, as
/// [`list_checkout_tree_impl`]'s do.
///
/// Shared with the remote dispatcher.
pub async fn list_changed_files_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    base_mode: Option<DiffBaseMode>,
) -> Result<Vec<FileStatus>> {
    let record = supervisor.workspace.agent(agent_id)?;
    // Still cloning: every file not yet written would read as deleted.
    if checkout_pending(supervisor, agent_id) {
        return Err(Error::Other("workspace is still being provisioned".into()));
    }
    let mode = base_mode.unwrap_or_default();
    if record.repos.len() <= 1 {
        let (checkout, base) = primary_checkout(supervisor, agent_id).await?;
        return changed_files(&checkout, &base, mode).await;
    }
    let mut out = Vec::new();
    for repo in &record.repos {
        // One unreadable checkout shouldn't blank the others' changes.
        let Ok(checkout) = repo.checkout_path(agent_id) else {
            continue;
        };
        let base = repo.resolve_base(&checkout).await;
        // A checkout that can't answer fails the whole list: a partial one
        // would read as complete, where an error lets the client fall back.
        let files = changed_files(&checkout, &base, mode).await?;
        out.extend(files.into_iter().map(|f| FileStatus {
            path: format!("{}/{}", repo.subdir, f.path),
            ..f
        }));
    }
    Ok(out)
}

/// One checkout's changed files under `mode`.
async fn changed_files(
    checkout: &Path,
    base: &git::ResolvedBase,
    mode: DiffBaseMode,
) -> Result<Vec<FileStatus>> {
    match (mode, &base.fork_point) {
        (DiffBaseMode::Fork, Some(fork)) => git_state::changed_since(checkout, fork).await,
        (DiffBaseMode::Fork, None) => Err(Error::Other(
            "the checkout's fork point can't be resolved".into(),
        )),
        (DiffBaseMode::Head, _) => Ok(git_state::query(checkout, base).await?.files),
    }
}

/// Expand a leading `~` (or `~/…`) to the user's home directory. Any other
/// path is returned unchanged. Used to resolve filesystem paths the user
/// types into the composer's `@` mention.
pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix('~') {
        if rest.is_empty() || rest.starts_with('/') {
            if let Some(home) = dirs::home_dir() {
                return home.join(rest.strip_prefix('/').unwrap_or(rest));
            }
        }
    }
    PathBuf::from(path)
}

/// The order a listing goes out in — directories first, then by name — as a
/// total order, so the selection below can be a heap rather than a sort of
/// everything the directory holds.
struct Ranked(DirEntry);

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .0
            .is_dir
            .cmp(&self.0.is_dir)
            .then_with(|| self.0.name.cmp(&other.0.name))
    }
}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for Ranked {}

/// The first `cap` entries under that order, and whether anything was dropped
/// to get there — without ever holding more than `cap` of them.
///
/// A device can point `list_dir` at any readable directory on the host, so the
/// traversal itself has to be bounded: collecting a directory with a million
/// names and sorting it is memory the caller chooses and the host pays for,
/// several requests at a time. A max-heap capped at `cap` keeps the smallest
/// `cap` entries seen so far — O(n log cap) time, O(cap) memory — and the
/// answer is identical to sorting everything and truncating.
fn top_entries(entries: impl Iterator<Item = DirEntry>, cap: usize) -> (Vec<DirEntry>, bool) {
    let mut heap: std::collections::BinaryHeap<Ranked> =
        std::collections::BinaryHeap::with_capacity(cap.saturating_add(1));
    let mut truncated = false;
    for entry in entries {
        if cap == 0 {
            return (Vec::new(), true);
        }
        heap.push(Ranked(entry));
        if heap.len() > cap {
            // The largest under the order is the one furthest from the front of
            // the listing, so it is the one nobody will miss.
            heap.pop();
            truncated = true;
        }
    }
    // `into_sorted_vec` is ascending under `Ord` — the listing order itself —
    // and sorts at most `cap` entries.
    let kept = heap.into_sorted_vec().into_iter().map(|r| r.0).collect();
    (kept, truncated)
}

/// One entry as the listing reports it, before the `.git` check.
fn dir_entry(entry: &std::fs::DirEntry) -> DirEntry {
    let file_type = entry.file_type().ok();
    let is_dir = match file_type {
        // `file_type` answers about the link itself, so a symlinked directory
        // (`~/Code` -> an external volume) would read as a file and vanish from
        // every folder picker. One stat, and only for the links: a plain entry
        // keeps the answer the read already had.
        Some(t) if t.is_symlink() => std::fs::metadata(entry.path())
            .map(|m| m.is_dir())
            .unwrap_or(false),
        Some(t) => t.is_dir(),
        None => false,
    };
    DirEntry {
        name: entry.file_name().to_string_lossy().to_string(),
        is_dir,
        is_repo: false,
    }
}

/// Shared with the remote dispatcher.
pub async fn list_dir_impl(path: String) -> Result<DirListing> {
    // Keep the payload bounded (the picker filters it down and the composer
    // shows ten), but choose *which* entries by the listing's own order rather
    // than by whatever order the filesystem replied in — which used to drop
    // whichever folder the user was looking for whenever a sibling like
    // node_modules came back first. Hidden entries are kept so typing a leading
    // "." can still reveal dotfiles.
    const MAX_ENTRIES: usize = 1000;

    let dir = expand_tilde(&path);
    let read = std::fs::read_dir(&dir)
        .map_err(|e| Error::Other(format!("read_dir {}: {e}", dir.display())))?;

    // An entry the directory would not hand over is one the listing does not
    // have, which is the same admission `truncated` makes.
    let mut unreadable = false;
    let streamed = read.filter_map(|entry| match entry {
        Ok(entry) => Some(dir_entry(&entry)),
        Err(_) => {
            unreadable = true;
            None
        }
    });
    let (mut entries, dropped) = top_entries(streamed, MAX_ENTRIES);
    let truncated = dropped || unreadable;

    // After the selection, so a huge directory costs at most `MAX_ENTRIES` of
    // these stats however many names it holds. The folders macOS guards with a
    // privacy prompt are skipped: a stat *inside* `~/Downloads` is what raises
    // "Fletch would like to access your Downloads folder", and nobody keeps a
    // `.git` directly in one — the listing of home itself is not guarded.
    let guarded = dirs::home_dir()
        .map(|home| crate::sandbox::policy::macos_privacy_dirs(&home))
        .unwrap_or_default();
    for entry in &mut entries {
        let path = dir.join(&entry.name);
        entry.is_repo = entry.is_dir && !guarded.contains(&path) && path.join(".git").exists();
    }

    Ok(DirListing {
        base: dir.to_string_lossy().to_string(),
        entries,
        truncated,
    })
}

/// Shared with the remote dispatcher.
pub async fn read_checkout_file_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
    base_mode: Option<DiffBaseMode>,
) -> Result<CheckoutFileContents> {
    let (checkout, base, path) = checkout_scope_for_read(supervisor, agent_id, path).await?;
    let diff_ref = base_mode.unwrap_or_default().diff_ref(&base);
    let abs = safe_join(&checkout, &path)?;
    let lang = lang_for(&path);

    let state = git_state::query(&checkout, &base).await.ok();
    let status = state
        .as_ref()
        .and_then(|s| s.files.iter().find(|f| f.path == path))
        .map(|f| status_code(&f.kind).to_string());

    let empty = |text: String, binary: bool, too_large: bool| CheckoutFileContents {
        text,
        lang: lang.clone(),
        status: status.clone(),
        chg_add: vec![],
        chg_mod: vec![],
        binary,
        too_large,
        missing: false,
        image: None,
    };

    let deleted = status.as_deref() == Some("D");
    let bytes = if deleted {
        // Deleted by the agent: the file is gone from disk, so show its prior
        // contents from the parent ref (the design lets you re-create it).
        let bytes = git::show_file(&checkout, &diff_ref, &path)
            .await
            .unwrap_or_default();
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Ok(empty(String::new(), false, true));
        }
        bytes
    } else {
        // Where the checkout lives: a box keeps it in its guest (`crate::exec`).
        let exec = crate::exec::for_path(&checkout);
        let stat = exec.stat_async(&abs).await.ok().flatten();
        let Some(meta) = stat.filter(|m| m.is_file) else {
            return Ok(CheckoutFileContents {
                missing: true,
                ..empty(String::new(), false, false)
            });
        };
        if meta.len > MAX_FILE_BYTES {
            return Ok(empty(String::new(), false, true));
        }
        exec.read_async(&abs).await?
    };

    let binary = bytes.contains(&0);
    // Only a file that could be one is sniffed: every other text file would
    // pay a copy of itself to learn it is not an image.
    let image = (binary || lang == "svg")
        .then(|| preview_image(&lang, &bytes))
        .flatten();
    if binary {
        return Ok(CheckoutFileContents {
            image,
            ..empty(String::new(), true, false)
        });
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();

    let (chg_add, chg_mod) = if matches!(status.as_deref(), Some("M") | Some("R")) {
        git::file_changed_lines(&checkout, &diff_ref, &path)
            .await
            .unwrap_or_default()
    } else {
        (vec![], vec![])
    };

    Ok(CheckoutFileContents {
        text,
        lang,
        status,
        chg_add,
        chg_mod,
        binary: false,
        too_large: false,
        missing: deleted,
        image,
    })
}

/// Shared with the remote dispatcher.
pub async fn get_file_diff_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
    base_mode: Option<DiffBaseMode>,
) -> Result<String> {
    let (checkout, base, path) = checkout_scope_for_read(supervisor, agent_id, path).await?;
    let diff_ref = base_mode.unwrap_or_default().diff_ref(&base);
    git::file_diff(&checkout, &diff_ref, &path).await
}

/// Resolve a not-yet-existing destination inside the checkout: reject path
/// traversal, refuse to clobber an existing entry, and create its parent
/// directory. The create / rename / copy commands all share this so the
/// no-clobber + path-safety contract lives in exactly one place.
pub async fn resolve_new_path(checkout: &Path, rel: &str) -> Result<PathBuf> {
    let abs = safe_join(checkout, rel)?;
    // Where the checkout lives: a box keeps it in its guest (`crate::exec`).
    let exec = crate::exec::for_path(checkout);
    if exec.exists_async(&abs).await? {
        return Err(Error::Other(format!("\"{rel}\" already exists")));
    }
    if let Some(dir) = abs.parent() {
        exec.create_dir_all_async(dir).await?;
    }
    Ok(abs)
}

/// How a write of the editor's ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WriteOutcome {
    Written,
    /// Nothing was written: the file no longer holds what the writer last saw
    /// there (`expected`), so writing would undo someone else's change.
    Changed,
}

/// What a guarded write expects to find in the file's place: the state the
/// writer last saw. Absence is its own case, not empty text: an empty file
/// that was deleted, or a deleted one that came back empty, has changed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Expected {
    /// A file reading as this text: its bytes as (lossy) UTF-8, which is
    /// what the editor was shown.
    Text { text: String },
    /// No file there (anything else in its place, a directory, is no file).
    Missing,
}

/// Whether the file at `abs` is as `expected`. A file past the editor's size
/// limit never matches a text, and is not read to find out.
async fn is_as(exec: &crate::exec::Executor, abs: &Path, expected: &Expected) -> Result<bool> {
    let file = exec.stat_async(abs).await?.filter(|m| m.is_file);
    match (expected, file) {
        (Expected::Missing, file) => Ok(file.is_none()),
        (Expected::Text { .. }, None) => Ok(false),
        (Expected::Text { text }, Some(meta)) => {
            if meta.len > MAX_FILE_BYTES {
                return Ok(false);
            }
            let bytes = exec.read_async(abs).await?;
            Ok(String::from_utf8_lossy(&bytes) == *text)
        }
    }
}

/// Overwrite a checkout file with new contents (the editor's Save / Revert).
///
/// With `expected` the write is guarded: it happens only if the file is still
/// as the writer last saw it ([`is_as`]), and answers
/// [`WriteOutcome::Changed`] otherwise. The agent, and git, write these files
/// too; an editor that saves its whole buffer would undo their change without
/// this.
///
/// It is a check followed by a write, not a lock: a writer that lands between
/// the two still loses. On the host that is the width of this function; for a
/// checkout in a box each step is its own command in the guest, so it is as
/// wide as their round trips.
pub async fn write_checkout_file_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
    contents: &str,
    expected: Option<&Expected>,
) -> Result<WriteOutcome> {
    let (checkout, _base, path, _held_path) =
        checkout_scope_for_path(supervisor, agent_id, path).await?;
    let abs = safe_join(&checkout, &path)?;
    let exec = crate::exec::for_path(&checkout);
    if let Some(expected) = expected {
        if !is_as(&exec, &abs, expected).await? {
            return Ok(WriteOutcome::Changed);
        }
    }
    if let Some(dir) = abs.parent() {
        exec.create_dir_all_async(dir).await?;
    }
    exec.write_async(&abs, contents.as_bytes()).await?;
    Ok(WriteOutcome::Written)
}

/// Rename/move a checkout path (file or directory). Refuses to clobber an
/// existing destination so a rename can never silently overwrite a sibling.
/// Source and destination resolve their repo scope independently, so a move
/// between a multi-repo agent's checkouts (sibling directories on the same
/// volume, or in the same box) works like any other rename.
pub async fn rename_checkout_path_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    from: &str,
    to: &str,
) -> Result<()> {
    let (checkout_from, _base, from, _held_from) =
        checkout_scope_for_path(supervisor, agent_id, from).await?;
    let (checkout_to, _base, to, _held_to) =
        checkout_scope_for_path(supervisor, agent_id, to).await?;
    let src = safe_join(&checkout_from, &from)?;
    let dst = resolve_new_path(&checkout_to, &to).await?;
    let exec = crate::exec::for_path(&checkout_from);
    exec.rename_async(&src, &dst).await?;
    Ok(())
}

/// Delete a checkout path. Files are removed directly; directories are
/// removed recursively (the UI guards this behind a confirm step). Deleting a
/// path that's already gone is a no-op, so concurrent deletes don't error.
pub async fn delete_checkout_path_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
) -> Result<()> {
    let (checkout, _base, path, _held_path) =
        checkout_scope_for_path(supervisor, agent_id, path).await?;
    let abs = safe_join(&checkout, &path)?;
    let exec = crate::exec::for_path(&checkout);
    exec.remove_async(&abs).await?;
    Ok(())
}

/// Create a new empty file, making parent directories as needed. Refuses to
/// overwrite an existing path.
pub async fn create_checkout_file_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
) -> Result<()> {
    let (checkout, _base, path, _held_path) =
        checkout_scope_for_path(supervisor, agent_id, path).await?;
    let abs = resolve_new_path(&checkout, &path).await?;
    let exec = crate::exec::for_path(&checkout);
    exec.write_async(&abs, b"").await?;
    Ok(())
}

/// Create a new directory. Refuses to clobber an existing path.
pub async fn create_checkout_dir_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    path: &str,
) -> Result<()> {
    let (checkout, _base, path, _held_path) =
        checkout_scope_for_path(supervisor, agent_id, path).await?;
    let abs = resolve_new_path(&checkout, &path).await?;
    let exec = crate::exec::for_path(&checkout);
    exec.create_dir_all_async(&abs).await?;
    Ok(())
}

/// Copy a checkout file to a new path (the explorer's "Duplicate"). Refuses
/// to overwrite an existing destination.
pub async fn copy_checkout_file_impl(
    supervisor: &Supervisor,
    agent_id: &str,
    from: &str,
    to: &str,
) -> Result<()> {
    let (checkout_from, _base, from, _held_from) =
        checkout_scope_for_path(supervisor, agent_id, from).await?;
    let (checkout_to, _base, to, _held_to) =
        checkout_scope_for_path(supervisor, agent_id, to).await?;
    let src = safe_join(&checkout_from, &from)?;
    let dst = resolve_new_path(&checkout_to, &to).await?;
    let exec = crate::exec::for_path(&checkout_from);
    let bytes = exec.read_async(&src).await?;
    exec.write_async(&dst, &bytes).await?;
    Ok(())
}

#[cfg(test)]
mod top_entries_tests {
    use super::{top_entries, DirEntry};

    fn entry(name: &str, is_dir: bool) -> DirEntry {
        DirEntry {
            name: name.to_string(),
            is_dir,
            is_repo: false,
        }
    }

    /// The whole point of the heap: a directory far bigger than the cap is
    /// answered with the front of the listing, not with whatever came first off
    /// the filesystem — and without ever holding the 5000 entries at once.
    #[test]
    fn keeps_the_front_of_the_listing_from_a_stream_far_larger_than_the_cap() {
        // Interleaved and in no useful order, as a real `read_dir` is: the
        // directories are the odd numbers, counting down.
        let streamed = (0..5000).map(|i| {
            let n = 4999 - i;
            entry(&format!("{n:04}"), n % 2 == 1)
        });

        let (kept, truncated) = top_entries(streamed, 1000);

        assert!(truncated);
        assert_eq!(kept.len(), 1000);
        // Every directory sorts ahead of every file, so 1000 slots is exactly
        // the 500 lowest-numbered odd names… and then nothing else.
        assert!(kept.iter().all(|e| e.is_dir));
        assert_eq!(kept[0].name, "0001");
        assert_eq!(kept[999].name, "1999");
        // Ties by name, ascending, with no duplicates or gaps.
        let names: Vec<&str> = kept.iter().map(|e| e.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn orders_directories_first_then_by_name_when_everything_fits() {
        let streamed = [
            entry("b.txt", false),
            entry("zeta", true),
            entry("a.txt", false),
            entry("alpha", true),
        ];

        let (kept, truncated) = top_entries(streamed.into_iter(), 1000);

        assert!(!truncated);
        assert_eq!(
            kept.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["alpha", "zeta", "a.txt", "b.txt"]
        );
    }

    #[test]
    fn a_cap_of_zero_keeps_nothing_and_says_so() {
        let (kept, truncated) = top_entries([entry("a", true)].into_iter(), 0);

        assert!(kept.is_empty());
        assert!(truncated);
        // …and an empty directory is not truncated, cap or no cap.
        assert!(!top_entries(std::iter::empty(), 0).1);
    }
}

#[cfg(test)]
mod list_dir_tests {
    use super::list_dir_impl;

    async fn list(dir: &std::path::Path) -> super::DirListing {
        list_dir_impl(dir.to_string_lossy().to_string())
            .await
            .expect("list_dir")
    }

    /// A folder reached through a symlink — `~/Code` pointing at an external
    /// volume is the everyday case — is a folder. `file_type` answers about the
    /// link, so without the extra stat it reads as a file and the picker cannot
    /// walk into it at all.
    #[tokio::test]
    async fn follows_a_symlinked_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(tmp.path().join("file.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(&real, tmp.path().join("link")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("file.txt"), tmp.path().join("flink")).unwrap();

        let listing = list(tmp.path()).await;
        let entry = |name: &str| {
            listing
                .entries
                .iter()
                .find(|e| e.name == name)
                .unwrap_or_else(|| panic!("{name} is listed"))
                .is_dir
        };

        assert!(entry("link"), "a link to a directory lists as one");
        assert!(!entry("flink"), "a link to a file does not");
        assert!(!listing.truncated);
    }

    /// Directories first and then by name, so the cap below takes a slice the
    /// user can predict rather than whatever order the filesystem replied in.
    #[tokio::test]
    async fn sorts_directories_first_then_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["b.txt", "a.txt"] {
            std::fs::write(tmp.path().join(name), b"x").unwrap();
        }
        for name in ["zeta", "alpha"] {
            std::fs::create_dir(tmp.path().join(name)).unwrap();
        }

        let listing = list(tmp.path()).await;
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta", "a.txt", "b.txt"]);
    }

    /// The cap is applied to the sorted list, and the listing says so — a folder
    /// that sorts late must not disappear because a thousand files came first.
    #[tokio::test]
    async fn caps_the_sorted_list_and_says_it_did() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..1100 {
            std::fs::write(tmp.path().join(format!("f{i:05}.txt")), b"x").unwrap();
        }
        std::fs::create_dir(tmp.path().join("zzz-late")).unwrap();

        let listing = list(tmp.path()).await;
        assert_eq!(listing.entries.len(), 1000);
        assert!(listing.truncated);
        assert_eq!(listing.entries[0].name, "zzz-late");
    }
}

#[cfg(test)]
mod split_repo_path_tests {
    use super::split_repo_path;
    use crate::workspace::TrackedRepo;

    fn repo(subdir: &str) -> TrackedRepo {
        TrackedRepo {
            repo_path: std::path::PathBuf::from(format!("/src/{subdir}")),
            subdir: subdir.into(),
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

    #[test]
    fn routes_first_segment_to_the_matching_repo() {
        let repos = [repo("frontend"), repo("backend")];
        let (r, rel) = split_repo_path(&repos, "backend/src/main.rs").unwrap();
        assert_eq!(r.subdir, "backend");
        assert_eq!(rel, "src/main.rs");
    }

    #[test]
    fn rejects_unknown_prefix_listing_tracked_folders() {
        let repos = [repo("frontend"), repo("backend")];
        let err = split_repo_path(&repos, "shared/util.ts").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("frontend"),
            "should list tracked folders: {msg}"
        );
        assert!(
            msg.contains("backend"),
            "should list tracked folders: {msg}"
        );
    }

    #[test]
    fn rejects_a_bare_repo_root() {
        // "frontend" alone names the checkout itself — never a file operation
        // target (renaming/deleting a repo root must not be possible).
        let repos = [repo("frontend"), repo("backend")];
        assert!(split_repo_path(&repos, "frontend").is_err());
        assert!(split_repo_path(&repos, "frontend/").is_err());
    }
}

#[cfg(test)]
mod safe_join_tests {
    use super::safe_join;
    use std::path::Path;

    #[test]
    fn accepts_nested_relative_path() {
        let wt = Path::new("/tmp/wt");
        assert_eq!(
            safe_join(wt, "src/server/checkout.ts").unwrap(),
            wt.join("src/server/checkout.ts")
        );
    }

    #[test]
    fn rejects_parent_traversal() {
        let wt = Path::new("/tmp/wt");
        assert!(safe_join(wt, "../secrets").is_err());
        assert!(safe_join(wt, "src/../../etc/passwd").is_err());
    }

    #[test]
    fn rejects_absolute_and_empty() {
        let wt = Path::new("/tmp/wt");
        assert!(safe_join(wt, "/etc/passwd").is_err());
        assert!(safe_join(wt, "").is_err());
    }

    /// A checkout + an "outside" dir standing in for the user's home.
    fn checkout_and_outside() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("checkout");
        let outside = td.path().join("outside");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        (td, checkout, outside)
    }

    /// The agent owns the checkout's contents, so a lexically-clean path can
    /// still be a symlink out of it. `fs::write` would follow it, letting the
    /// editor's Save overwrite (and its viewer read) an arbitrary host file.
    #[test]
    fn rejects_file_symlinked_outside_the_checkout() {
        let (_td, checkout, outside) = checkout_and_outside();
        let secret = outside.join("zshrc");
        std::fs::write(&secret, b"# real user config").unwrap();
        std::os::unix::fs::symlink(&secret, checkout.join("README.md")).unwrap();

        assert!(
            safe_join(&checkout, "README.md").is_err(),
            "a file symlinked out of the checkout must be rejected"
        );
    }

    /// The directory variant: the leaf doesn't exist yet, so only the symlinked
    /// parent gives the escape away — this is the path `create_checkout_file`
    /// and `rename_checkout_path` take.
    #[test]
    fn rejects_path_under_a_symlinked_directory() {
        let (_td, checkout, outside) = checkout_and_outside();
        std::os::unix::fs::symlink(&outside, checkout.join("docs")).unwrap();

        assert!(
            safe_join(&checkout, "docs/new-file.md").is_err(),
            "a new path under a symlinked-out directory must be rejected"
        );
    }

    /// A dangling symlink is the sharpest case: `exists()` is false, so
    /// `resolve_new_path`'s no-clobber guard passes and `fs::write` would
    /// *create* the outside target.
    #[test]
    fn rejects_dangling_symlink_pointing_outside() {
        let (_td, checkout, outside) = checkout_and_outside();
        let not_yet = outside.join("authorized_keys");
        std::os::unix::fs::symlink(&not_yet, checkout.join("notes.txt")).unwrap();
        assert!(!not_yet.exists(), "target must not exist for this case");

        assert!(
            safe_join(&checkout, "notes.txt").is_err(),
            "a dangling symlink out of the checkout must be rejected"
        );
    }

    /// A *chain* of links: the first hop stays in the checkout, so checking one
    /// hop clears it — but the write follows the chain to the end. Compounded
    /// with a dangling tail, since that is what defeats prefix resolution.
    #[test]
    fn rejects_dangling_symlink_chain_out_of_the_checkout() {
        let (_td, checkout, outside) = checkout_and_outside();
        let never = outside.join("nope");
        // a -> b (in-checkout, innocent-looking), b -> outside/nope (missing).
        std::os::unix::fs::symlink("b", checkout.join("a")).unwrap();
        std::os::unix::fs::symlink(&never, checkout.join("b")).unwrap();
        assert!(!never.exists(), "the chain's tail must not exist");

        assert!(
            safe_join(&checkout, "a").is_err(),
            "a symlink chain ending outside the checkout must be rejected"
        );
    }

    /// A longer chain, escaping only on the last hop — guards against the walk
    /// being accidentally bounded at one or two hops.
    #[test]
    fn rejects_long_symlink_chain_escaping_on_the_final_hop() {
        let (_td, checkout, outside) = checkout_and_outside();
        // h0 -> h1 -> h2 -> h3 -> outside/nope (missing)
        for i in 0..3 {
            std::os::unix::fs::symlink(format!("h{}", i + 1), checkout.join(format!("h{i}")))
                .unwrap();
        }
        std::os::unix::fs::symlink(outside.join("nope"), checkout.join("h3")).unwrap();

        assert!(
            safe_join(&checkout, "h0").is_err(),
            "the walk must follow the chain to its end"
        );
    }

    /// The same chain shape, but landing back inside — must still be allowed.
    #[test]
    fn allows_symlink_chain_that_stays_inside_the_checkout() {
        let (_td, checkout, _outside) = checkout_and_outside();
        std::fs::write(checkout.join("real.txt"), b"x").unwrap();
        std::os::unix::fs::symlink("b", checkout.join("a")).unwrap();
        std::os::unix::fs::symlink("real.txt", checkout.join("b")).unwrap();

        assert!(safe_join(&checkout, "a").is_ok(), "in-tree chain must work");
    }

    /// A cycle must not hang the walk, and must fail closed.
    #[test]
    fn rejects_symlink_cycle() {
        let (_td, checkout, _outside) = checkout_and_outside();
        std::os::unix::fs::symlink("y", checkout.join("x")).unwrap();
        std::os::unix::fs::symlink("x", checkout.join("y")).unwrap();

        assert!(
            safe_join(&checkout, "x").is_err(),
            "a cycle must be refused"
        );
    }

    /// A *relative* link target (`../outside`) escapes just as well and takes
    /// the other branch of the target-resolution — it is joined onto the link's
    /// parent rather than used as-is.
    #[test]
    fn rejects_relative_symlink_target_escaping_the_checkout() {
        let (_td, checkout, outside) = checkout_and_outside();
        std::fs::write(outside.join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink("../outside/secret", checkout.join("link.txt")).unwrap();

        assert!(
            safe_join(&checkout, "link.txt").is_err(),
            "a relative symlink target that escapes must be rejected"
        );
    }

    /// Repos legitimately contain symlinks (monorepo links, `node_modules/.bin`).
    /// The test is where a path *lands*, not whether a link was traversed — so
    /// in-tree links must keep working.
    #[test]
    fn allows_symlinks_that_stay_inside_the_checkout() {
        let (_td, checkout, _outside) = checkout_and_outside();
        let real = checkout.join("packages/core");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("index.ts"), b"export {};").unwrap();
        std::os::unix::fs::symlink(&real, checkout.join("linked")).unwrap();

        assert!(
            safe_join(&checkout, "linked/index.ts").is_ok(),
            "an in-tree symlink must remain usable"
        );
        // And a not-yet-existing file beneath one, so Save-as still works.
        assert!(safe_join(&checkout, "linked/new.ts").is_ok());
    }

    /// New files and dirs — the common case — must not be collateral damage.
    #[test]
    fn allows_paths_that_do_not_exist_yet() {
        let (_td, checkout, _outside) = checkout_and_outside();
        assert!(safe_join(&checkout, "src/deeply/nested/new.ts").is_ok());
    }
}

#[cfg(test)]
mod checkout_pending_tests {
    use super::checkout_pending;
    use crate::supervisor::Supervisor;
    use crate::workspace::{new_agent_record, AgentStatus, TrackedRepo, WorkspaceManager};
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A supervisor over a fresh DB holding one agent row. The stored row has no
    /// runtime status: `workspace.agent()` derives it to `Idle` no matter what
    /// the spawn is actually doing — that's what the guard must not rely on.
    fn supervisor_with_agent(id: &str) -> Supervisor {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::database::init(dir.path()).unwrap();
        {
            let conn = db.lock();
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p1', 'r', ?1)",
                [now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO repos (id, project_id, path, created_at) VALUES ('r1', 'p1', '/r', ?1)",
                [now],
            )
            .unwrap();
        }
        let wm = Arc::new(WorkspaceManager::new(db));
        let mut record = new_agent_record(
            id.to_string(),
            id.to_string(),
            "claude".to_string(),
            TrackedRepo {
                repo_path: PathBuf::from("/r"),
                subdir: "r".to_string(),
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
            String::new(),
        );
        wm.add_agent(&mut record).unwrap();
        // Precondition of the regression: the stored record rests at Idle.
        assert_eq!(wm.agent(id).unwrap().status, AgentStatus::Idle);
        Supervisor::new(wm)
    }

    /// The bug this guards: the spawn path records `Spawning` only in the
    /// supervisor's in-memory map, so a guard keyed off the DB-derived record
    /// status never fired and the panels listed the half-written clone.
    #[test]
    fn pending_while_the_live_status_is_spawning() {
        let sup = supervisor_with_agent("yosemite");
        sup.statuses
            .lock()
            .insert("yosemite".to_string(), AgentStatus::Spawning);
        assert!(checkout_pending(&sup, "yosemite"));
    }

    #[test]
    fn not_pending_once_the_live_status_leaves_spawning() {
        let sup = supervisor_with_agent("yosemite");
        sup.statuses
            .lock()
            .insert("yosemite".to_string(), AgentStatus::Idle);
        assert!(!checkout_pending(&sup, "yosemite"));
    }

    /// No live entry (an agent that was never spawned this launch) falls back
    /// to the stored record, which is never `Spawning`.
    #[test]
    fn not_pending_with_no_live_entry_or_unknown_agent() {
        let sup = supervisor_with_agent("yosemite");
        assert!(!checkout_pending(&sup, "yosemite"));
        assert!(!checkout_pending(&sup, "no-such-agent"));
    }
}

#[cfg(test)]
mod held_checkout_tests {
    /// Command modules that may resolve a checkout path themselves rather
    /// than through a resolver: this one, which holds them, and the fleet
    /// polls, which only read. May only shrink.
    const ALLOWED: &[&str] = &["commands/files.rs", "commands/git_state.rs"];

    /// A command acts in a checkout only through a resolver that hands it out
    /// held (`agent_repo_checkout`, `checkout_scope_for_path`), or reads it
    /// through one named for reading, so no command can act in a checkout a
    /// move between sandboxes has (`Supervisor::hold_checkouts`). A command
    /// module that resolves a path itself fails this until it goes through a
    /// resolver; one that stops doing so fails it until struck from
    /// [`ALLOWED`], so the list can't go stale.
    #[test]
    fn commands_reach_checkouts_through_the_resolvers() {
        let found: Vec<String> = crate::source_scan::production_sources()
            .into_iter()
            .filter(|(rel, text)| rel.starts_with("commands/") && text.contains("checkout_path("))
            .map(|(rel, _)| rel)
            .collect();
        let added: Vec<&String> = found
            .iter()
            .filter(|rel| !ALLOWED.contains(&rel.as_str()))
            .collect();
        let gone: Vec<&&str> = ALLOWED
            .iter()
            .filter(|rel| !found.iter().any(|f| f == *rel))
            .collect();
        assert!(
            added.is_empty() && gone.is_empty(),
            "a command reaches a checkout through a resolver that holds it \
             (agent_repo_checkout, checkout_scope_for_path) or one named for reading.\n\
             resolving a checkout path itself: {added:?}\n\
             no longer doing so, strike from ALLOWED: {gone:?}"
        );
    }
}

#[cfg(test)]
mod preview_image_tests {
    use super::preview_image;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn a_raster_image_is_told_from_its_bytes_whatever_its_name() {
        let image = preview_image("bin", PNG).unwrap();
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.data, "iVBORw0KGgoAAAANSUhEUg==");
    }

    #[test]
    fn an_svg_is_an_image_only_under_its_own_extension() {
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        assert_eq!(preview_image("svg", svg).unwrap().mime, "image/svg+xml");
        assert_eq!(preview_image("tsx", b"const a = <svg/>;"), None);
    }

    #[test]
    fn other_bytes_are_no_image() {
        assert_eq!(preview_image("bin", b"\0\x01\x02"), None);
        assert_eq!(preview_image("svg", b"not markup"), None);
    }
}

#[cfg(test)]
mod guarded_write_tests {
    use super::{is_as, Expected, MAX_FILE_BYTES};

    fn text(text: &str) -> Expected {
        Expected::Text {
            text: text.to_string(),
        }
    }

    /// Whether `a.ts` in a fresh directory, written with `on_disk` (or left
    /// absent), is as `expected`.
    async fn check(on_disk: Option<&[u8]>, expected: Expected) -> bool {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.ts");
        if let Some(bytes) = on_disk {
            std::fs::write(&path, bytes).unwrap();
        }
        let exec = crate::exec::for_path(tmp.path());
        is_as(&exec, &path, &expected).await.unwrap()
    }

    #[tokio::test]
    async fn a_file_is_as_its_own_text_and_no_other() {
        assert!(check(Some(b"one\n"), text("one\n")).await);
        assert!(!check(Some(b"one\ntwo\n"), text("one\n")).await);
        assert!(
            !check(Some(b"one"), text("one\n")).await,
            "a trailing newline counts"
        );
    }

    /// Absence is not empty text: an empty file that was deleted has changed,
    /// and so has a deleted one that came back empty.
    #[tokio::test]
    async fn a_missing_file_is_not_an_empty_one() {
        assert!(check(None, Expected::Missing).await);
        assert!(check(Some(b""), text("")).await);
        assert!(!check(None, text("")).await, "the empty file was deleted");
        assert!(
            !check(Some(b""), Expected::Missing).await,
            "the deleted file came back"
        );
        assert!(!check(None, text("one\n")).await);
        assert!(!check(Some(b"one\n"), Expected::Missing).await);
    }

    /// The editor was shown the lossy text, so that is what it expects back.
    #[tokio::test]
    async fn compares_the_text_the_editor_was_shown() {
        let invalid = [b'a', 0xff, b'b'];
        let shown = String::from_utf8_lossy(&invalid).into_owned();
        assert!(check(Some(&invalid), text(&shown)).await);
        assert!(!check(Some(&invalid), text("ab")).await);
    }

    #[tokio::test]
    async fn a_file_past_the_editors_limit_never_matches() {
        let big = vec![b'x'; MAX_FILE_BYTES as usize + 1];
        let same = String::from_utf8(big.clone()).unwrap();
        assert!(!check(Some(&big), text(&same)).await);
    }

    #[tokio::test]
    async fn a_directory_in_the_files_place_is_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.ts");
        std::fs::create_dir(&path).unwrap();
        let exec = crate::exec::for_path(tmp.path());
        assert!(is_as(&exec, &path, &Expected::Missing).await.unwrap());
        assert!(!is_as(&exec, &path, &text("")).await.unwrap());
    }

    #[test]
    fn expected_reads_from_the_wire_shape() {
        let t: Expected = serde_json::from_str(r#"{"kind":"text","text":"one"}"#).unwrap();
        assert_eq!(t, text("one"));
        let m: Expected = serde_json::from_str(r#"{"kind":"missing"}"#).unwrap();
        assert_eq!(m, Expected::Missing);
    }
}
