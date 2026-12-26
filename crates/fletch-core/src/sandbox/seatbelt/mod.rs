//! Per-agent macOS sandbox profile — the single, unified isolation layer for
//! every agent Fletch runs.
//!
//! The app launches each agent (Claude *and* the per-turn agents — codex,
//! cursor, opencode, pi, antigravity) under `sandbox-exec` with this profile,
//! rather than relying on each CLI's own sandbox. `sandbox-exec` is just the
//! process wrapper around the PTY/exec child, so terminal streaming and startup
//! timing are unchanged while *writes* are constrained to the agent's parent dir
//! (under `~/.fletch/workspaces/<id>/`) plus standard state/cache locations and
//! each agent's own on-disk session store. The agent's per-repo checkouts live
//! as subdirs of that parent, so each inherits the writable allowance.
//!
//! Because confinement is by *write* path (reads and network stay open via
//! `allow default`), each agent that the wrapper covers must have its
//! out-of-checkout write locations (session transcripts, config, auth refresh)
//! on the allow-list below — otherwise it can't persist its own state. What
//! goes on that list is *policy*, not a hand-maintained list local to this
//! file: the agent profile's write allowance is exactly the engine-independent
//! [`super::policy`] grants — every provider's host-persistence dirs
//! ([`policy::all_provider_state_dirs`]) plus the host-scratch cache/data dirs a
//! host-FS-sharing engine must additionally allow ([`policy::agent_scratch_dirs`],
//! which cover XDG `~/.cache`/`~/.local/share`/`~/.local/state` and their
//! macOS-native `~/Library/Caches`/`~/Library/Application Support` forms). Those
//! grants deliberately never include a PATH-resolved bin dir (`~/.local/bin`) or
//! a config *root* (`~/.config`) — see the policy module's invariants — which is
//! why this profile grants `~/.local/share`+`~/.local/state` rather than all of
//! `~/.local`, and only `~/.config/opencode` rather than all of `~/.config`. The
//! agent CLIs' own sandboxes are disabled (e.g. codex runs `danger-full-access`)
//! so the two don't fight, leaving `sandbox-exec` as the sole boundary.
//!
//! One region is carved back *out* of the broad `Application Support` grant:
//! the app's own data dir (`~/Library/Application Support/<BUNDLE_ID>`, holding
//! `fletch.db` — transcripts, settings). Both reads (exfiltration) and writes
//! (forging state) are denied there, so a prompt-injected agent can't touch
//! app state even though its parent is writable. The Run profile keeps the same
//! deny but re-allows the `dev` subdir, so a nested *dev* Fletch launched from
//! the Run panel can still open its own database.
//!
//! The same carve-out applies to the data dir *this* engine was configured with
//! ([`super::set_data_dir`], published by `host::boot`), which on a `fletch-host`
//! is `~/Library/Application Support/fletch-host` or wherever `--data-dir`
//! points — a path no `BUNDLE_ID`-derived rule matches, holding a database whose
//! `settings` table carries the GitHub token in plaintext plus the host's Noise
//! identity. Because a host hangs its checkouts and RPC mailboxes off that same
//! directory, that deny is immediately followed by re-allows for the two roots
//! this profile is handed — see [`deny_engine_data_dir`].
//!
//! One thing is given back out of *either* data-dir deny, read-only: Fletch's
//! portable git at `<data dir>/git-dist`. Every engine installs it there, and
//! on a machine with no usable system git it is the `git` the engine puts on the
//! agent's PATH — a read-denied binary can't be stat'ed, so PATH lookup would
//! skip it and fall through to the Xcode CLT shim.

pub(super) mod seed;

use std::path::{Path, PathBuf};

use super::engine::{
    AgentLaunchCtx, EngineKind, EnvDelivery, KillHandle, LaunchPlan, LauncherArgs, SandboxEngine,
};
use super::policy;
use crate::error::{Error, Result};
use crate::workspace::FolderGrant;

pub struct SandboxExecEngine;

impl SandboxEngine for SandboxExecEngine {
    fn kind(&self) -> EngineKind {
        EngineKind::SandboxExec
    }

    fn launch_agent(&self, ctx: &AgentLaunchCtx, agent_bin: &str) -> Result<LaunchPlan> {
        // No account dir is granted: codex runs in its per-agent overlay
        // (`ctx.codex_home`), claude in the shared default config dir with the
        // host-resolved token below. Account dirs are host-only login storage.
        let claude_config_dir = crate::agent::accounts::claude_config_override();
        // The project's toolchain cache, granted below and pointed at by the
        // env, so host toolchains have somewhere legitimate to write
        // (`super::toolchain_cache`).
        let cache = super::ToolchainCache::on_host(ctx.home, ctx.project_id, ctx.cwd)?;
        let profile_text = build_profile(
            ctx.writable_root,
            ctx.rpc_dir,
            ctx.home,
            &cache.root,
            claude_config_dir.as_deref(),
            ctx.blackboard,
            ctx.adopted_workspace(),
            ctx.adopted_read_only,
            ctx.codex_home.filter(|_| ctx.provider == "codex"),
            ctx.source_repos,
            ctx.folder_grants,
        )?;
        let mut env = cache.env;
        // Claude reads it once at start and ranks it above any `/login`
        // credential in the config dir, and it can't refresh it — which is the
        // point: refreshing is the host's job (`agent::host_login::claude`).
        if let Some(token) = ctx.oauth_token.filter(|_| ctx.provider == "claude") {
            env.push((
                "CLAUDE_CODE_OAUTH_TOKEN".to_string(),
                token.secret().to_string(),
            ));
        }
        if ctx.provider == "codex" {
            env.extend(codex_ca_env(
                user_sets_a_ca_bundle(),
                Path::new(SYSTEM_CA_BUNDLE),
            ));
        }
        // A read-only tree has nowhere for git's opportunistic index refresh to
        // write; tell git not to try (`git status`/`diff` then take no lock).
        if ctx.adopted_read_only && ctx.adopted_workspace().is_some() {
            env.push(("GIT_OPTIONAL_LOCKS".to_string(), "0".to_string()));
        }
        // A workflow step agent's blackboard is granted writable in the profile
        // above; also point the agent at it via `WF_BLACKBOARD` (the same host
        // path the sandbox sees — seatbelt shares the host filesystem).
        if let Some(board) = ctx.blackboard {
            env.push((
                crate::workflow::blackboard::WF_BLACKBOARD_ENV.to_string(),
                board.to_string_lossy().into_owned(),
            ));
        }
        // A direct `git fetch`/`push` over https has no credential in the
        // sandbox: fail at once rather than hang on a username prompt. Publishing
        // goes through the host-brokered RPC ops.
        env.push(("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()));
        let mut prefix_args = profile_args(&profile_text).to_vec();
        prefix_args.push(agent_bin.to_string());
        Ok(LaunchPlan {
            program: PathBuf::from(SANDBOX_EXEC),
            // The host binary this launch runs, probed once per path.
            claude_thinking_summaries: ctx.provider == "claude"
                && crate::agent::claude_supports_thinking_display(agent_bin),
            launcher_args: LauncherArgs::Prefix(prefix_args),
            env,
            env_remove: HOST_CREDENTIAL_ENV.iter().map(|v| v.to_string()).collect(),
            env_delivery: EnvDelivery::Process,
            before_turn: None,
            after_exit: None,
            // sandbox-exec is a plain process wrapper — the session's own
            // process-group escalation tears everything down; the trait's
            // default no-op `kill` applies.
            kill: KillHandle::ProcessGroup,
        })
    }
}

/// Inherited env an agent must not get, stripped from the login-shell and
/// process layers before the plan's own env is applied: the user's ssh-agent
/// socket (the profile also denies connecting to the launchd listener — see
/// `deny_host_git_credentials`) and the ambient GitHub tokens `gh` and git's
/// credential helpers honour. Any of these would let the agent publish as the
/// user, skipping the host-brokered ops' capability, branch, identity and
/// approval checks.
const HOST_CREDENTIAL_ENV: &[&str] = &[
    "SSH_AUTH_SOCK",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// The macOS sandbox wrapper. Every confined process (agents *and* the Run
/// panel) is launched as `sandbox-exec -p <profile> <program> …` — the profile
/// travels in argv, never a file; see [`profile_args`].
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Why this host has no macOS sandbox, in the sentence the user sees, or
/// `None` on macOS, where it always has one: the engine's own counterpart to
/// `boxes::runtime_refusal`. The one place the fact "seatbelt exists only on
/// macOS" lives; `sandbox::engine_for`, `sandbox::engine_for_spawn` and
/// `sandbox::workspace_types` all read it, so a host without it neither
/// offers the sandbox, nor stamps an agent with it, nor launches one.
pub fn refusal() -> Option<String> {
    if cfg!(target_os = "macos") {
        None
    } else {
        Some(format!(
            "the macOS sandbox exists only on macOS; this host has no {SANDBOX_EXEC}"
        ))
    }
}

/// PTY / device write rules shared by every profile — terminal programs need
/// these ttys and null/zero devices regardless of what else they may write.
const DEVICE_WRITE_RULES: &str = r#";; PTYs and basic device files are required for terminal programs.
(allow file-write* (literal "/dev/null") (literal "/dev/zero"))
(allow file-write*
  (regex #"^/dev/tty[^/]*$")
  (regex #"^/dev/ptmx$")
  (regex #"^/dev/pts/[0-9]+$"))"#;

/// SBPL rule carving the app's own data dir back *out* of the broad
/// `Application Support` write grant — and out of `allow default` for reads.
/// `fletch.db` (agent transcripts, settings) lives here, so no confined process
/// should read it (exfiltration) or write it (forging state). Emitted as a
/// single multi-operation deny (verified to parse) and MUST follow the
/// `(allow file-write* …)` block: SBPL is last-match-wins, so a later deny
/// overrides the earlier read/write grants. `BUNDLE_ID` must match the folder
/// macOS derives from `tauri.conf.json`'s `identifier`.
fn deny_app_data_dir(home_s: &str) -> String {
    let app_data = sbpl_string(&format!(
        "{home_s}/Library/Application Support/{}",
        crate::BUNDLE_ID
    ));
    format!(
        ";; The app's own data dir (fletch.db: transcripts, settings) must be opaque\n\
         ;; to confined processes: deny reads (exfiltration) and writes (forging\n\
         ;; state), even though the broad Application Support grant above covers its\n\
         ;; parent. Last-match-wins, so this must come after the allow block.\n\
         (deny file-read* file-write* (subpath {app_data}))"
    )
}

/// SBPL deny carving the data dir *this* engine was configured with back out of
/// the broad `Application Support` grant — [`deny_app_data_dir`]'s sibling for a
/// host — immediately followed by the re-allows for `state_roots`.
///
/// [`deny_app_data_dir`] names the desktop's bundle directory, which is the only
/// data dir the desktop has. A `fletch-host` keeps its database (holding the
/// GitHub token in plaintext, since a service has no unlocked keychain), its
/// Noise `remote/host_key` and its `remote/devices.json` under
/// `~/Library/Application Support/fletch-host` or wherever `--data-dir` points.
/// No `BUNDLE_ID`-derived rule matches that, and the broad grant above leaves it
/// not merely readable (exfiltration) but *writable* (forge a device pairing) to
/// every agent the host spawns — so the engine publishes its actual data dir at
/// boot ([`super::set_data_dir`]) and it is denied here. The bundle-id deny is
/// kept alongside: a desktop and a host on one Mac each protect their own state
/// from agents the other spawns.
///
/// Returns empty when no data dir was published (every unit test, and any caller
/// that is not `host::boot`). When the published dir already sits under the
/// bundle-id deny — the desktop, debug (`<BUNDLE_ID>/dev`) and release
/// (`<BUNDLE_ID>`) alike — the deny is not repeated, but the read-only
/// portable-git exception still is: see [`engine_data_dir_rules`].
fn deny_engine_data_dir(home_s: &str, state_roots: &[&Path]) -> String {
    match super::configured_data_dir() {
        Some(dir) => engine_data_dir_rules(&dir, home_s, state_roots),
        None => String::new(),
    }
}

/// Pure core of [`deny_engine_data_dir`], so the desktop's no-op case and the
/// deny-then-allow ordering are testable without the process-global mirror.
///
/// The deny is emitted in **symlink-resolved form only**, unlike
/// [`deny_provider_exec_config`]'s literal+resolved pair: the sandbox checks
/// resolved paths, and a `--data-dir` may be relative or reach the dir through
/// `/tmp` → `/private/tmp`, which makes the literal form both the one that would
/// not match and the one that could be an invalid SBPL subpath.
///
/// Two things are given back after the deny. The first is read-only: Fletch's
/// portable git under `<data dir>/git-dist`, which an engine with no usable
/// system git puts on the agent's own PATH ([`crate::git_dist::child_env`]).
/// Every engine — desktop or `fletch-host` — installs it at that path
/// (`host::boot` points `git_dist::init` at the same `data_dir` it publishes
/// here), so this exception is emitted for the desktop too, where the bundle-id
/// deny would otherwise swallow it. Without it the agent's shell cannot `stat`
/// the binary, PATH lookup skips the directory, and `git` resolves to the Xcode
/// CLT shim on a machine that has no other git. It stays write-denied — the
/// agent executes those binaries, and the engine runs the same ones unsandboxed.
///
/// The second is `state_roots`: the roots this profile was handed — the agent's
/// writable checkout parent, its RPC mailbox and its project's toolchain cache
/// root — which a host derives under its data dir (`<data-dir>/workspaces/<agent>`,
/// `<data-dir>/rpc/<agent>`, `<data-dir>/toolchain-cache/<project>`, with a
/// per-build `dev/` segment; see `fletch_core::build_state_subpath`). Without
/// giving them back, the deny would take the agent's own working tree, its own
/// mailbox and its project's caches with it. They are already granted in the
/// allow block, so these lines re-grant what was granted and add only the read
/// that `allow default` gave anyway. Emitted resolved, like the deny, so a
/// caller can hand over a root as it computed it.
///
/// Position is load-bearing twice over, both following from last-match-wins:
/// this block MUST come after the `(allow file-write* …)` block (or the grants
/// win over the deny), and the re-allows MUST come *before* the invariant-2/3/4
/// denies (or a re-allowed checkout would take `.git/config` back out of
/// invariant 3).
fn engine_data_dir_rules(data_dir: &Path, home_s: &str, state_roots: &[&Path]) -> String {
    let data_dir = policy::resolve_existing_prefix(data_dir);
    let bundle_dir = PathBuf::from(format!(
        "{home_s}/Library/Application Support/{}",
        crate::BUNDLE_ID
    ));
    let git_dist = sbpl_string(
        &data_dir
            .join(crate::git_dist::INSTALL_DIR_NAME)
            .to_string_lossy(),
    );
    // The desktop, whose data dir *is* the bundle dir (or its `dev` subdir under
    // a debug build): the deny is already emitted by `deny_app_data_dir`, and
    // the desktop hangs no agent state off its data dir (checkouts and mailboxes
    // live under `~/.fletch`), so only the portable-git exception applies.
    if data_dir.starts_with(&bundle_dir) {
        return format!(
            ";; Exception, read-only: Fletch's portable git lives inside the bundle-id\n\
             ;; deny above (`<data dir>/git-dist/<dist tag>/bin/git`), and on a machine\n\
             ;; with no usable system git the agent's PATH is pointed at it\n\
             ;; (`git_dist::child_env`). A read-denied binary cannot be stat'ed, so\n\
             ;; PATH lookup skips it and `git` falls through to the Xcode CLT shim.\n\
             ;; Reads only: the agent executes these binaries, so it must not be able\n\
             ;; to rewrite one and have the app run it unsandboxed on the next `git`\n\
             ;; invocation. Nothing secret is under it — it is an unpacked upstream\n\
             ;; tarball. Last-match-wins, so this must follow the deny.\n\
             (allow file-read* (subpath {git_dist}))"
        );
    }
    // Resolved for the same reason as the deny they sit inside: the sandbox
    // matches resolved paths.
    let reallows = state_roots
        .iter()
        .map(|root| {
            format!(
                "(allow file-read* file-write* (subpath {}))",
                sbpl_string(&policy::resolve_existing_prefix(root).to_string_lossy())
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        ";; The same carve-out for the data dir THIS engine was configured with\n\
         ;; (`fletch-host --data-dir`, default `~/Library/Application Support/\n\
         ;; fletch-host`): its database holds the GitHub token in plaintext and\n\
         ;; `remote/host_key` is this host's identity, yet nothing bundle-id-derived\n\
         ;; matches it and the broad grant above leaves it writable. Deny reads and\n\
         ;; writes. Last-match-wins, so this must come after the allow block.\n\
         (deny file-read* file-write* (subpath {}))\n\
         \n\
         ;; Exception, read-only: Fletch's own portable git lives here\n\
         ;; (`<data dir>/git-dist/<dist tag>/bin/git`), and on a host with no usable\n\
         ;; system git the agent's PATH is pointed at it (`git_dist::child_env`) — so\n\
         ;; the deny above would take git away from every agent on such a host.\n\
         ;; Reads only: the agent executes these binaries, so it must not be able to\n\
         ;; rewrite one and have the host run it unsandboxed on the next `git`\n\
         ;; invocation. Nothing secret is under it — it is an unpacked upstream\n\
         ;; tarball. (The desktop emits the same exception against its bundle dir.)\n\
         (allow file-read* (subpath {git_dist}))\n\
         \n\
         ;; Exception: a host derives the checkout, RPC mailbox and toolchain cache\n\
         ;; roots from that same data dir, so the deny above just took this agent's\n\
         ;; own working tree, mailbox and caches with it. Give back exactly the\n\
         ;; roots this profile was handed (last-match-wins again) — and no more: the\n\
         ;; database, `remote/` and the admin socket stay opaque. These re-allows\n\
         ;; precede the invariant-2/3/4 denies below, which therefore still win\n\
         ;; inside the checkout.\n{reallows}",
        sbpl_string(&data_dir.to_string_lossy())
    )
}

/// SBPL deny carving every repository's git-executable configuration back out
/// of the writable checkout grant — policy invariant 3
/// ([`policy::GIT_EXEC_CONFIG_FILES`] / [`policy::GIT_EXEC_CONFIG_DIRS`]).
///
/// A **pattern**, not an enumeration of the agent's repos: a repo can be added
/// to a live workspace, so the rule has to cover checkouts that don't exist yet.
/// `(/.*)?` lets the repo sit at the writable root or any depth beneath it.
///
/// Like [`deny_app_data_dir`] this MUST follow the `(allow file-write* …)`
/// block — SBPL is last-match-wins.
fn deny_git_exec_config(root: &str) -> String {
    let alternation = |names: &[&str]| {
        names
            .iter()
            .map(|n| sbpl_regex_escape(n))
            .collect::<Vec<_>>()
            .join("|")
    };
    let root = sbpl_regex_escape(root);
    let files = alternation(policy::GIT_EXEC_CONFIG_FILES);
    let dirs = alternation(policy::GIT_EXEC_CONFIG_DIRS);
    format!(
        ";; Invariant 3: a repo's own config names programs git executes (hooks,\n\
         ;; clean/smudge filters, textconv, merge drivers), so an agent-writable\n\
         ;; .git/config is host code execution the moment Fletch runs git on the\n\
         ;; checkout. `.gitattributes` stays writable on purpose — it is tracked\n\
         ;; source, and inert while it cannot define the driver it names.\n\
         (deny file-write*\n  \
         (regex #\"^{root}(/.*)?/\\.git/({files})$\")\n  \
         (regex #\"^{root}(/.*)?/\\.git/({dirs})(/|$)\"))"
    )
}

/// SBPL deny carving each non-claude provider's command-defining config back out
/// of its whole-root grant — policy invariant 2 as a *deny-inside-grant*
/// ([`policy::provider_exec_config_denials`]), the same shape as
/// [`deny_git_exec_config`] (invariant 3).
///
/// [`policy::provider_state_dirs`] grants `~/.codex`, `~/.cursor`, `~/.gemini`,
/// `~/.pi` and opencode's config dir *whole*, because the root holds the session
/// store / auth the CLI rewrites every turn. But each root also holds config that
/// names programs the CLI runs on the host (MCP `command`s, hook/notify programs)
/// and dirs it auto-loads as code (plugins/extensions). Writing one is host code
/// execution the next time that CLI runs *outside* the sandbox, so those are
/// denied write here while the rest of the root stays writable. Files are denied
/// exact — a temp-then-`rename` still lands a `file-write*` on the final path;
/// auto-loaded dirs are denied whole.
///
/// Each path is emitted in both its literal and existing-prefix-resolved form,
/// exactly as [`subpath_grants`] emits the grants these sit inside, so the deny
/// lands on the same path the grant re-allowed even when a root is a symlink.
/// MUST follow the `(allow file-write* …)` block — SBPL is last-match-wins.
fn deny_provider_exec_config(
    home: &Path,
    codex_home: Option<&Path>,
    relocated_claude_dir: Option<&Path>,
) -> String {
    let policy::ProviderExecConfig { mut files, dirs } = policy::provider_exec_config_denials(home);
    // The codex overlay is granted whole for this launch, so its `config.toml`
    // is carved out: the shared file is only linked in, and an agent that
    // replaced the link with a file of its own would choose the commands every
    // later codex launch of this agent runs.
    // The link's own path is denied with its dir resolved too: resolving the
    // whole path follows the link to the shared file, and the sandbox checks
    // an unlink of the link at its resolved parent.
    if let Some(dir) = codex_home {
        files.push(dir.join("config.toml"));
        files.push(policy::resolve_existing_prefix(dir).join("config.toml"));
    }
    // A relocated claude dir (a managed account's, or the app env's) is granted
    // by islands, never whole, so its `settings.json` (hooks) is unwritable by
    // omission — as long as no broader grant encloses the dir. Deny it outright
    // too, like codex's `config.toml`: the posture then holds wherever the dir
    // sits (the per-user temp tree is granted whole, which is where the kernel
    // test puts it), and a shared-config link can't be swapped for a file.
    if let Some(dir) = relocated_claude_dir {
        files.push(dir.join("settings.json"));
        files.push(policy::resolve_existing_prefix(dir).join("settings.json"));
    }
    let mut clauses: Vec<String> = Vec::new();
    for (kind, paths) in [("literal", &files), ("subpath", &dirs)] {
        for p in paths {
            for form in [p.to_path_buf(), policy::resolve_existing_prefix(p)] {
                let line = format!("  ({kind} {})", sbpl_string(&form.to_string_lossy()));
                if !clauses.contains(&line) {
                    clauses.push(line);
                }
            }
        }
    }
    // Defensive: an empty clause list would make `(deny file-write*)` match
    // everything and brick the sandbox. `provider_exec_config_denials` is never
    // empty, but fail safe rather than emit a catch-all deny.
    if clauses.is_empty() {
        return String::new();
    }
    format!(
        ";; Invariant 2 (deny-inside-grant): each non-claude provider's config root\n\
         ;; is granted whole for per-turn session/auth state, but the files that\n\
         ;; name programs the CLI runs on the host (MCP command=, hook/notify) and\n\
         ;; the dirs it auto-loads as code (plugins/extensions) must not be\n\
         ;; agent-writable — writing one is host code execution the next time that\n\
         ;; CLI runs outside the sandbox. Files denied exact (a temp-then-rename\n\
         ;; still writes the final path); dirs denied whole. Last-match-wins, so\n\
         ;; this follows the allow block.\n\
         (deny file-write*\n{})",
        clauses.join("\n")
    )
}

/// SBPL deny carving the known macOS **auto-execute** surfaces back out of the
/// broad `~/Library/Application Support` grant — policy invariant 4
/// ([`policy::APP_SUPPORT_EXEC_FILES`] / [`policy::APP_SUPPORT_EXEC_DIRS`]).
///
/// `~/Library/Application Support` is macOS's config/state root (the `~/.config`
/// equivalent invariant 2 narrows). It's granted whole because agents,
/// toolchains, and macOS frameworks legitimately persist per-app state/caches
/// there — narrowing it wholesale would break them. But a few apps auto-run
/// code from files under it on their next launch, so an agent-writable copy is
/// host code execution as the user (the config-poisoning class). This is a
/// **deny-list of the known-dangerous surfaces, not an exhaustive one**: any
/// other app that auto-runs a launch-time config here is a documented residual
/// (see the policy constants).
///
/// Paths are built from the same canonical `home` the broad grant resolves from
/// ([`policy::agent_scratch_dirs`] joins `Library/Application Support` onto it),
/// so these denies land on the exact prefix the grant allowed — required for
/// last-match-wins to override it. Prefers `(literal …)`/`(subpath …)` on the
/// specific files/dirs; it never denies the whole grant or a legitimate
/// state/cache path.
///
/// Like [`deny_app_data_dir`] and [`deny_git_exec_config`] this MUST follow the
/// `(allow file-write* …)` block — SBPL is last-match-wins — and is emitted for
/// the **agent profile only**, matching invariant 3's Run-vs-agent asymmetry
/// (Run executes real project toolchains and is the documented weaker boundary).
fn deny_appsupport_exec(home_s: &str) -> String {
    let app_support = format!("{home_s}/Library/Application Support");
    let mut clauses: Vec<String> = Vec::new();
    // Whole subtrees first, then single files — both scoped to a specific app's
    // dir under the grant, never the grant root.
    for dir in policy::APP_SUPPORT_EXEC_DIRS {
        clauses.push(format!(
            "  (subpath {})",
            sbpl_string(&format!("{app_support}/{dir}"))
        ));
    }
    for file in policy::APP_SUPPORT_EXEC_FILES {
        clauses.push(format!(
            "  (literal {})",
            sbpl_string(&format!("{app_support}/{file}"))
        ));
    }
    format!(
        ";; Invariant 4: `~/Library/Application Support` is macOS's config/state\n\
         ;; root (the `~/.config` equivalent) and is granted whole above, but a\n\
         ;; few apps auto-run code from files under it on their next launch —\n\
         ;; iTerm2 `Scripts/AutoLaunch`, VS Code / Cursor `User/settings.json`\n\
         ;; terminal profiles + `tasks.json` folder-open tasks. An agent-writable\n\
         ;; copy is host code execution as the user, so carve those specific\n\
         ;; surfaces back out. A deny-list of known-dangerous surfaces, not an\n\
         ;; exhaustive one (see policy::APP_SUPPORT_EXEC_FILES). Last-match-wins,\n\
         ;; so this must come after the allow block.\n\
         (deny file-write*\n{})",
        clauses.join("\n")
    )
}

/// SBPL deny over the home folders macOS guards with a privacy prompt
/// ([`policy::MACOS_PRIVACY_DIRS`]), followed by the re-allows for whatever
/// this launch legitimately needs inside one.
///
/// The prompt is raised on the first read by the app or any process it is
/// responsible for, and an agent's first `find ~` is exactly that — so a new
/// user met "Fletch would like to access Downloads / iCloud Drive / data from
/// other apps" on turn one, with nothing in Fletch asking for any of them. A
/// sandbox deny answers `EPERM` without the prompt: the agent skips the folder
/// as it skips any unreadable one, and macOS asks only when the user actually
/// points Fletch at such a folder (attach a file from it, keep a repo in it).
///
/// `writable` are the roots this profile grants read-write (checkout, mailbox,
/// caches, an adopted tree, a blackboard); `readable` the user's own source
/// repositories, which the agent's `--shared` clone borrows objects from and so
/// must keep *reading* — never writing. Only the roots that sit inside a
/// denied folder are given back, so a profile whose roots all live under
/// `~/.fletch` (the desktop's) carries the deny alone.
///
/// Position is load-bearing, like [`engine_data_dir_rules`]: after the
/// `(allow file-write* …)` block (or the grants win over the deny), and the
/// re-allows before the invariant-2/3/4 denies (or a re-allowed checkout would
/// take `.git/config` back out of invariant 3). Agent profile only: the Run
/// panel is the documented weaker boundary, and a dev server never walks home.
fn deny_macos_privacy_dirs(home: &Path, writable: &[&Path], readable: &[&Path]) -> String {
    let denied = policy::macos_privacy_dirs(home);
    let inside = |root: &Path| policy::inside_macos_privacy_dir(home, root);
    let clauses = denied
        .iter()
        .map(|d| format!("  (subpath {})", sbpl_string(&d.to_string_lossy())))
        .collect::<Vec<_>>()
        .join("\n");
    let mut reallows: Vec<String> = Vec::new();
    for root in writable.iter().filter(|r| inside(r)) {
        for line in subpath_grants([root.to_path_buf()]) {
            reallows.push(format!("(allow file-read* file-write*\n{line})"));
        }
    }
    for root in readable.iter().filter(|r| inside(r)) {
        for line in subpath_grants([root.to_path_buf()]) {
            reallows.push(format!("(allow file-read*\n{line})"));
        }
    }
    let reallows = if reallows.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n;; Exceptions, last-match-wins: the roots this launch was handed that sit\n\
             ;; inside a folder denied above — read-write for the agent's own trees,\n\
             ;; read-only for the user's source repositories its clone borrows objects\n\
             ;; from. These precede the invariant-2/3/4 denies, which still win inside.\n\
             {}",
            reallows.join("\n")
        )
    };
    format!(
        ";; macOS asks the user before an app — or any process it spawned — first reads\n\
         ;; Downloads, Desktop, Documents, iCloud Drive or another app's container, and\n\
         ;; an agent's first `find ~` raised every one of those prompts on turn one.\n\
         ;; Deny them by name: a sandbox deny is a plain EPERM, no prompt, and nothing\n\
         ;; an agent is spawned for lives here. Last-match-wins, so this must come after\n\
         ;; the allow block.\n\
         (deny file-read* file-write*\n{clauses}){reallows}"
    )
}

/// Toolchain + broad-state dirs the Run panel additionally grants so real
/// project builds succeed. These hold package caches, downloaded toolchains,
/// and — for some — PATH-resolved binaries (`~/.cargo/bin`, `~/go/bin`,
/// `~/.rbenv/shims`, and everything under `~/.local/bin`). That last part is a
/// residual hijack surface, which is why this superset is **Run-only** and
/// deliberately kept off the agent profile: a running project legitimately
/// needs its toolchain to write here, whereas an agent editing source does not.
///
/// The two broadest entries — the whole of `~/.config` and `~/.local` — are the
/// ones the agent profile pointedly narrows (to `~/.config/opencode` and
/// `~/.local/share`+`~/.local/state`; see [`super::policy`]). Run re-adds them
/// whole because build steps write arbitrary config/state (`~/.config/<tool>`,
/// `~/.local/bin` installs). Note the residual surface is reachable from an
/// agent *indirectly*: an agent can edit e.g. a `package.json` script or a
/// `Makefile` target that a later Run command executes, so Run's looseness can
/// be triggered by agent-authored content. That's an accepted, documented
/// trade-off — the Run panel runs project code the user chose to run, under a
/// weaker boundary by design — not a hole in the agent profile.
const RUN_TOOLCHAIN_DIRS: &[&str] = &[
    ".cargo",         // Rust: registry, git checkouts, installed bins
    ".rustup",        // Rust: downloaded toolchains (rust-toolchain.toml)
    "go",             // Go: GOPATH — module cache (pkg/mod) + installed bins
    ".bun",           // Bun: global install cache
    "Library/pnpm",   // pnpm: content-addressable store (macOS default)
    ".bundle",        // Bundler: config + cache
    ".gem",           // RubyGems: default gem home
    ".rbenv",         // rbenv: shims + installed Ruby versions
    ".rvm",           // rvm: alternative Ruby version manager
    "Library/Python", // pip --user / no-venv user site-packages
    ".config",        // Run-only: whole config root (agent gets only subdirs)
    ".local",         // Run-only: whole ~/.local incl. ~/.local/bin (agent gets share/state)
];

/// Build the SBPL profile for a **Run-panel** process (setup/dev command).
///
/// Same shape as [`build_profile`] — reads and network stay open (`allow
/// default`); only *writes* are confined — but tuned for arbitrary project
/// build toolchains rather than agent CLIs. `writable_root` is the repo
/// checkout the command runs in (build artifacts, `node_modules`, `.venv`,
/// `target` all live inside it). On top of the checkout and the shared cache
/// dirs, it grants [`RUN_TOOLCHAIN_DIRS`] so cargo/go/bundler/pnpm/bun runs
/// don't fail-closed on their out-of-tree writes.
///
/// Unlike the agent profile it needs no rpc mailbox or agent state dirs — a
/// Run process neither speaks RPC nor persists agent transcripts.
///
/// It carries the agent profile's host-login file denies, but not
/// [`KEYCHAIN_MACH_DENY`]: taking the Keychain away also takes the trust roots
/// some TLS stacks read from it (it broke codex until it was pointed at the
/// system bundle), and project builds run arbitrary toolchains — Rust ones
/// among them — that would hit the same wall with no per-tool fix. So Run can
/// still look up a Keychain login; closing that is a separate decision.
///
/// `toolchain_cache` is the project's toolchain cache root
/// ([`super::ToolchainCache::on_host`]), the same one the project's agents get.
///
/// `extra_writable` grants additional out-of-checkout paths the specific Run
/// target needs. The Run panel passes the target's resolved git *common dir*:
/// a project may write its own git metadata (objects, refs, `worktrees/`
/// admin data on `git worktree add`), and when the target is itself a linked
/// worktree that common dir lives outside `writable_root` — so without this a
/// nested Fletch's `git worktree add` (and later commits) fail closed. For a
/// normal repo the common dir is already inside `writable_root`, so it's a
/// harmless duplicate.
pub fn build_run_profile(
    writable_root: &Path,
    home: &Path,
    toolchain_cache: &Path,
    extra_writable: &[PathBuf],
) -> Result<String> {
    let writable_root = canonical(writable_root)?;
    let home = canonical(home)?;
    let writable_root_s = sbpl_string(&writable_root.to_string_lossy());
    let home_s = home.to_string_lossy();

    let subpath = |s: String| format!("  (subpath {s})");
    let mut grants: Vec<String> = [
        writable_root_s,
        sbpl_string("/private/tmp"),
        sbpl_string("/private/var/folders"),
        sbpl_string("/private/var/tmp"),
    ]
    .into_iter()
    .map(subpath)
    .collect();
    // Host-scratch dirs (package/XDG/macOS caches) — the same class the agent
    // profile grants, sourced from the shared policy so the two can't drift.
    grants.extend(
        policy::agent_scratch_dirs(&home)
            .iter()
            .map(|p| subpath(sbpl_string(&p.to_string_lossy()))),
    );
    // The project's toolchain cache root, granted here too so a Run command
    // shares its agents' warm caches. Run also keeps RUN_TOOLCHAIN_DIRS below,
    // so a build that ignores the redirect env still writes its default location
    // — belt and braces, since Run's boundary is deliberately the looser one.
    grants.extend(subpath_grants([toolchain_cache.to_path_buf()]));
    // Run-only toolchain + broad-state dirs, including the whole `~/.config`
    // and `~/.local` the agent profile pointedly withholds (see the const's
    // doc-comment). `~/.local` here supersets the scratch `~/.local/share`/
    // `~/.local/state` above — a harmless redundancy that keeps Run's write set
    // byte-for-byte what it was before the agent-profile narrowing.
    grants.extend(
        RUN_TOOLCHAIN_DIRS
            .iter()
            .map(|d| subpath(sbpl_string(&format!("{home_s}/{d}")))),
    );
    grants.extend(
        extra_writable
            .iter()
            .map(|p| subpath(sbpl_string(&p.to_string_lossy()))),
    );
    let writable_block = grants.join("\n");

    let deny_app_data = deny_app_data_dir(&home_s);
    // …and this engine's own data dir, which no bundle-id rule matches. A Run
    // command's `writable_root` is the checkout it runs in, which on a host is
    // under that data dir, so it is given back here with the project's cache
    // root, which a host keeps there too (a Run process has no mailbox). On the
    // desktop only the read-only portable-git exception is emitted — see
    // `deny_engine_data_dir`.
    let deny_engine_data = block_after(deny_engine_data_dir(
        &home_s,
        &[writable_root.as_path(), toolchain_cache],
    ));
    let app_data_dev = sbpl_string(&format!(
        "{home_s}/Library/Application Support/{}/dev",
        crate::BUNDLE_ID
    ));
    // The host's provider logins, denied exactly as for an agent: nothing a
    // project runs has a use for a refresh token, and Run's env carries the
    // project's shared secrets, so it is the last profile that should read one.
    // Same deny functions, so the two profiles name the same files.
    let deny_claude_logins = deny_host_claude_logins(&home, None);
    let deny_codex_logins = deny_host_codex_logins(&home);

    Ok(format!(
        r#"(version 1)
(allow default)

;; Block writes everywhere by default, then re-allow specific subpaths.
(deny file-write*)
(allow file-write*
{writable_block})

{deny_app_data}{deny_engine_data}
;; Exception: a nested *dev* Fletch launched from the Run panel stores its data
;; under `<data dir>/dev` (see lib.rs setup) and must open its own database, so
;; re-allow just that subtree (last-match-wins). A Run-panel process can thus
;; touch the dev instance's state — acceptable because it's dev-only and the Run
;; panel already runs arbitrary project code the developer chose to run.
(allow file-read* file-write* (subpath {app_data_dev}))

{deny_claude_logins}

{deny_codex_logins}

{DEVICE_WRITE_RULES}
"#
    ))
}

/// Mailbox root (`$FLETCH_RPC_ROOT`) for a **nested** Fletch launched as a Run
/// process. The Run profile denies writes to the host's `~/.fletch/rpc`, so a
/// nested instance can't create its agents' mailboxes there. Redirect it under
/// the system temp dir, which [`build_run_profile`] already grants (macOS
/// `$TMPDIR` resolves under `/private/var/folders`). Keyed by a hash of the
/// checkout path so two nested instances never collide on a shared agent id,
/// and kept off the host's real mailbox root so nested traffic can't touch host
/// channels.
pub fn nested_rpc_root(writable_root: &Path) -> PathBuf {
    nested_state_root("rpc", writable_root)
}

/// Checkouts root (`$FLETCH_WORKSPACES_ROOT`) for a **nested** Fletch launched as
/// a Run process — the sibling of [`nested_rpc_root`] for the same reason: the
/// Run profile denies writes to the host's `~/.fletch/workspaces`, so a nested
/// instance can't create its agents' checkouts there. (The checkout's
/// git *admin* data lands in the source repo's git common dir, which the Run
/// profile grants separately — see `build_run_profile`.)
pub fn nested_checkouts_root(writable_root: &Path) -> PathBuf {
    nested_state_root("worktrees", writable_root)
}

/// Shared builder for a nested instance's redirected state root of a given
/// `kind` (`rpc`, `worktrees`): `<tmp>/fletch-<kind>/<host-pid>/<key>`.
fn nested_state_root(kind: &str, writable_root: &Path) -> PathBuf {
    // Hash the full path, not a char-sanitized form: sanitizing collides
    // (`my-app` vs `my.app` both → `my-app`). A readable last-component prefix
    // keeps the dir eyeball-able when debugging.
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    writable_root.to_string_lossy().hash(&mut hasher);
    let name: String = writable_root
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect()
        })
        .unwrap_or_default();
    let key = format!("{name}-{:016x}", hasher.finish());
    // Scope by host pid so a concurrently-running Fletch (or the nested Fletch
    // itself, which runs the same startup sweep) can tell our live roots from a
    // dead instance's leftovers — see `cleanup_nested_state_roots`.
    nested_state_base(kind)
        .join(std::process::id().to_string())
        .join(key)
}

/// Parent dir holding every host instance's nested `kind` roots (one subdir
/// per host pid).
fn nested_state_base(kind: &str) -> PathBuf {
    std::env::temp_dir().join(format!("fletch-{kind}"))
}

/// Best-effort sweep of nested mailbox roots left by *dead* host instances.
/// Call at app startup. Roots live under `<base>/<host-pid>/`, so we remove
/// only pid-subdirs whose owner is gone — never a live instance's (a second
/// Fletch open side-by-side, or our own), which would break its running nested
/// Fletch mid-read.
pub fn cleanup_nested_rpc_roots() {
    cleanup_nested_state_roots_in(&nested_state_base("rpc"));
}

/// Sibling of [`cleanup_nested_rpc_roots`] for redirected checkout roots — same
/// pid-keyed, dead-only reclamation.
pub fn cleanup_nested_checkouts_roots() {
    cleanup_nested_state_roots_in(&nested_state_base("worktrees"));
}

fn cleanup_nested_state_roots_in(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let dead = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
            .is_some_and(|pid| !pid_alive(pid));
        if dead {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether a process with `pid` currently exists — a signal-0 `kill` probe.
/// `Err` (ESRCH, or EPERM on a reused pid we don't own) is treated as gone,
/// which only ever under-reclaims; a live Fletch we own always probes `Ok`.
/// `pub(crate)` so the box registry's sweep can share the exact liveness
/// semantics instead of duplicating them.
#[cfg(unix)]
pub(crate) fn pid_alive(pid: i32) -> bool {
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
}

#[cfg(not(unix))]
pub(crate) fn pid_alive(_pid: i32) -> bool {
    true // can't probe — never reclaim
}

/// Build the SBPL profile. `writable_root` is the agent's parent dir;
/// `rpc_dir` is its private file-mailbox (`~/.fletch/rpc/<id>/`), which lives
/// outside the checkout tree and so needs its own allow entry.
/// `claude_config_dir` is the value of `CLAUDE_CONFIG_DIR` the agent runs with
/// (`None` = default `~/.claude`) — the app env's, or a managed account's dir;
/// when set elsewhere the agent writes its config/transcripts/auth there, so it
/// must be writable too.
/// `adopted_workspace` is a working tree the agent adopted instead of one under
/// `writable_root` (the workflow kernel's shared run workspace) — its own
/// writable subpath, and its own invariant-3 deny, since the agent's checkout
/// isn't under the root this profile is otherwise built around.
/// `adopted_read_only` makes it the agent's to read only (the local reviewer
/// reading a coder's checkout): no grant, and a write deny over it after every
/// grant, so nothing else in the profile can reopen it.
/// `codex_home` is the per-agent `CODEX_HOME` overlay a codex launch runs in
/// (`agent::codex_home`), granted whole bar its `config.toml` (`None` for
/// every other provider).
/// `toolchain_cache` is the agent's project's toolchain cache root
/// ([`super::ToolchainCache::on_host`]).
/// `source_repos` are the user's own repositories the checkouts were cloned
/// from (`AgentLaunchCtx::source_repos`): read back out of the macOS privacy
/// deny when one lives in Documents or iCloud Drive, since the `--shared`
/// clone borrows its objects — never writable.
/// `folder_grants` are the folders the user granted this workspace
/// (`AgentLaunchCtx::folder_grants`): a read-only one is read back out of the
/// privacy deny (everywhere else reads are open already); a writable one joins
/// the write allow-list, with its own invariant-3 deny so a repository inside
/// it cannot be handed a hook the user's next `git commit` would run.
#[allow(clippy::too_many_arguments)]
pub fn build_profile(
    writable_root: &Path,
    rpc_dir: &Path,
    home: &Path,
    toolchain_cache: &Path,
    claude_config_dir: Option<&Path>,
    blackboard: Option<&Path>,
    adopted_workspace: Option<&Path>,
    adopted_read_only: bool,
    codex_home: Option<&Path>,
    source_repos: &[PathBuf],
    folder_grants: &[FolderGrant],
) -> Result<String> {
    let writable_root = canonical(writable_root)?;
    let rpc_root = canonical(rpc_dir)?;
    let home = canonical(home)?;

    let writable_root_s = sbpl_string(&writable_root.to_string_lossy());
    let rpc_root_s = sbpl_string(&rpc_root.to_string_lossy());
    let home_s = home.to_string_lossy();

    // A workflow step agent's blackboard lives outside the checkout tree (under
    // `~/.fletch/runs/`), so it needs its own writable subpath — the same shape
    // as the rpc mailbox grant. Canonicalized so the SBPL path matches what the
    // sandbox sees at write time; empty for non-workflow agents.
    let blackboard_grant = match blackboard {
        Some(board) => {
            let board = canonical(board)?;
            format!("\n  (subpath {})", sbpl_string(&board.to_string_lossy()))
        }
        None => String::new(),
    };

    // An adopted working tree is the agent's *checkout*, living outside the
    // writable root because the run owns it — so without this grant the agent
    // couldn't write the files it was spawned to change.
    let adopted = match adopted_workspace {
        Some(dir) => Some(canonical(dir)?),
        None => None,
    };
    let adopted_grant = match &adopted {
        Some(dir) if !adopted_read_only => {
            format!("\n  (subpath {})", sbpl_string(&dir.to_string_lossy()))
        }
        _ => String::new(),
    };
    // A read-only adoption is denied outright after the allow block, in its
    // literal and resolved forms like the login denies: later rules win, so no
    // grant above (a tmp dir, a broad state dir) can reopen the tree.
    let deny_adopted_writes = match (&adopted, adopted_workspace) {
        (Some(resolved), Some(given)) if adopted_read_only => {
            let mut deny = LoginDeny::default();
            deny.subpath(given);
            deny.subpath(resolved);
            format!(
                ";; The adopted checkout is this agent's to read, never to write.\n{}",
                deny.write_block()
            )
        }
        _ => String::new(),
    };

    let claude_json = sbpl_string(&format!("{home_s}/.claude.json"));

    // Claude's config dir is NOT granted whole (its `settings.json` defines
    // host-executed hooks, and it holds `plugins`/`skills`/`CLAUDE.md`/MCP
    // config — the config-poisoning surface). Only
    // the writable *islands* beneath it ([`policy::claude_write_island_dirs`])
    // plus the `.credentials.json` file are granted. The default `~/.claude`
    // islands flow through the policy state-dir list (`policy_dirs` below); its
    // credential file needs a *regex* rule (atomic temp-file writes), emitted
    // here.
    let claude_default_dir = home.join(".claude");
    let claude_credentials = claude_credentials_rules(&claude_default_dir).join("\n");

    // A non-default `CLAUDE_CONFIG_DIR` is where claude actually writes its
    // config/transcripts/auth, so grant the same islands + credential file
    // relative to *that* dir. Resolve symlinks first so the SBPL paths match
    // what the sandbox sees at write time (every other entry is canonical);
    // then skip it only when the resolved dir equals the default `{home}/.claude`
    // (whose islands the policy state-dir list already grants below), to avoid
    // redundant entries. `home` is already canonical, but the policy's `.claude`
    // leaf is NOT symlink-resolved — the state-dir grant builds islands under
    // that literal path — so compare against it un-resolved. If `~/.claude` is
    // itself a symlink and the config dir points at its resolved target,
    // resolving the leaf here too would treat it as default and drop the grant,
    // yet the literal state-dir rule's islands wouldn't cover the target,
    // denying claude's writes. The `~/.claude.json` top-level state *file* stays a seatbelt-local
    // literal grant: it's a file, not a dir, so the dir-oriented policy API
    // doesn't model it (see the policy module doc).
    // The relocated claude dir this launch grants, resolved — `None` for the
    // default `~/.claude`. Shared by its island grants below and its
    // `settings.json` deny (`deny_provider_config`), so the two name one dir.
    let relocated_claude_dir = claude_config_dir
        // A bin-resident relocation (`CLAUDE_CONFIG_DIR=$HOME/.local/bin/…`)
        // would put an agent-writable subtree on the user's PATH — the same
        // rejection every env-relocated policy dir gets (invariant 1;
        // fail-closed: claude's config writes are denied, never a hijack).
        .filter(|p| !policy::bin_resident(p))
        .map(policy::resolve_existing_prefix)
        .filter(|resolved| resolved.to_string_lossy() != claude_default_dir.to_string_lossy());
    let claude_config_extra = relocated_claude_dir
        .as_ref()
        .map(|resolved| {
            // Islands flow through `subpath_grants` (bin_resident filter +
            // resolved forms) like every other grant; the credential file gets
            // its own regex rule. A relocated claude also keeps its state file
            // inside the dir (`<dir>/.claude.json`, the twin of the default's
            // `~/.claude.json` literal below), so that file is granted too —
            // without it a managed account can't record its onboarding/login.
            let mut lines = subpath_grants(policy::claude_write_island_dirs(resolved));
            lines.extend(claude_credentials_rules(resolved));
            lines.extend(literal_grants(&resolved.join(".claude.json")));
            format!("\n{}", lines.join("\n"))
        })
        .unwrap_or_default();
    // The codex overlay (`CODEX_HOME` for this launch) is granted whole, with
    // an invariant-2 deny over its `config.toml` (`deny_provider_config`). It
    // usually sits under the writable root already; granting it by name keeps
    // that true wherever it lives. Its shared items are links into the user's
    // codex home, which is not granted, so a write through one is denied.
    let codex_home_grant = codex_home
        .map(|dir| format!("\n{}", subpath_grants([dir.to_path_buf()]).join("\n")))
        .unwrap_or_default();
    // The folders the user granted writable, at their own paths (stored
    // canonical; `subpath_grants` adds nothing else and still drops a
    // bin-resident one).
    let granted_writable: Vec<&Path> = folder_grants
        .iter()
        .filter(|g| g.writable)
        .map(|g| g.path.as_path())
        .collect();
    let folder_grant_lines = subpath_grants(granted_writable.iter().map(|p| p.to_path_buf()));
    let folder_grant_grant = if folder_grant_lines.is_empty() {
        String::new()
    } else {
        format!("\n{}", folder_grant_lines.join("\n"))
    };
    // The write allow-list is the engine-independent policy, not a list local to
    // this file: every provider's host-persistence dirs (claude's config-dir
    // *islands* — see above, NOT the `~/.claude` root — `~/.codex`, `~/.cursor`,
    // `~/.gemini`, `~/.pi`, opencode's XDG data+config subdirs) plus
    // the host-scratch cache/data dirs (`~/.npm`, `~/.cache`, `~/.local/share`,
    // `~/.local/state`, `~/Library/Caches`, `~/Library/Application Support`).
    // Crucially this is *not* the old blanket `~/.local`/`~/.config` grant: the
    // policy withholds every PATH-resolved bin dir (`~/.local/bin`) and config
    // root (`~/.config`), granting only `~/.local/share`+`~/.local/state` and the
    // specific `~/.config/opencode` — see the policy module's invariants.
    // Plus the project's toolchain cache root, the one grant that replaces an
    // open-ended list of per-toolchain default locations (`super::toolchain_cache`).
    let policy_dirs = subpath_grants(
        policy::all_provider_state_dirs(&home)
            .into_iter()
            .chain(policy::agent_scratch_dirs(&home))
            .chain(std::iter::once(toolchain_cache.to_path_buf())),
    )
    .join("\n");

    // No `dev` exception here (unlike the Run profile): agents never legitimately
    // touch any Fletch data dir, dev or otherwise.
    let deny_app_data = deny_app_data_dir(&home_s);
    // …plus the data dir this engine was actually configured with, which nothing
    // bundle-id-derived matches. A host derives its roots below it, so the deny
    // hands back exactly the three this profile was given. On the desktop only
    // the read-only portable-git exception is emitted — see `deny_engine_data_dir`.
    let deny_engine_data = block_after(deny_engine_data_dir(
        &home_s,
        &[writable_root.as_path(), rpc_root.as_path(), toolchain_cache],
    ));

    // The folders macOS guards with a privacy prompt, denied so an agent's
    // first `find ~` can't raise one — with this launch's own roots and the
    // user's source repos given back when one happens to live inside. Agent
    // profile only, like the invariant denies below.
    let blackboard_root = blackboard.map(canonical).transpose()?;
    let adopted_writable = adopted.as_deref().filter(|_| !adopted_read_only);
    let adopted_readable = adopted.as_deref().filter(|_| adopted_read_only);
    let writable_roots: Vec<&Path> = [
        Some(writable_root.as_path()),
        Some(rpc_root.as_path()),
        Some(toolchain_cache),
        adopted_writable,
        blackboard_root.as_deref(),
    ]
    .into_iter()
    .flatten()
    .chain(granted_writable.iter().copied())
    .collect();
    let readable_roots: Vec<&Path> = source_repos
        .iter()
        .map(PathBuf::as_path)
        .chain(adopted_readable)
        .chain(
            folder_grants
                .iter()
                .filter(|g| !g.writable)
                .map(|g| g.path.as_path()),
        )
        .collect();
    let deny_privacy_dirs = deny_macos_privacy_dirs(&home, &writable_roots, &readable_roots);

    // Invariant 3, agent profile only. The Run profile deliberately does NOT
    // carry this: Run executes real project toolchains, and `npm install` on a
    // husky project legitimately writes `core.hooksPath`. Run is already
    // documented as the weaker boundary (see `RUN_TOOLCHAIN_DIRS`), so the
    // asymmetry follows the existing split rather than inventing one.
    // Emitted per writable checkout root: an adopted tree is a repo the app runs
    // git on exactly like a provisioned one, so invariant 3 has to cover it too
    // — its grant above would otherwise leave `.git/config` (hooks, filters,
    // merge drivers) agent-writable.
    // A writable folder grant is often another project's repository: the user
    // runs git there, so the same deny covers it.
    let deny_git_config = std::iter::once(writable_root.to_string_lossy())
        .chain(adopted.iter().map(|dir| dir.to_string_lossy()))
        .chain(granted_writable.iter().map(|dir| dir.to_string_lossy()))
        .map(|root| deny_git_exec_config(&root))
        .collect::<Vec<_>>()
        .join("\n\n");

    // Invariant 2 for the non-claude provider config roots (agent profile only,
    // like `deny_git_config`): deny their command-defining config back out of the
    // whole-root grants in `policy_dirs` above. Run deliberately doesn't carry it,
    // same reasoning as the git deny.
    let deny_provider_config =
        deny_provider_exec_config(&home, codex_home, relocated_claude_dir.as_deref());

    let deny_codex_logins = deny_host_codex_logins(&home);

    // Agent profile only: the Run profile is the documented weaker boundary
    // and a project's toolchain may legitimately pull private deps over SSH.
    let deny_git_credentials = deny_host_git_credentials(&home);

    let deny_claude_logins = deny_host_claude_logins(&home, relocated_claude_dir.as_deref());

    // Invariant 4, agent profile only — same Run-vs-agent asymmetry as invariant
    // 3 above. Carves the known macOS launch-time auto-exec surfaces (iTerm2
    // AutoLaunch, VS Code / Cursor per-user config) back out of the broad
    // `~/Library/Application Support` grant so an agent can't poison one into
    // host code execution. The broad grant stays: agents/toolchains/frameworks
    // legitimately write per-app state/caches there.
    let deny_appsupport = deny_appsupport_exec(&home_s);

    Ok(format!(
        r#"(version 1)
(allow default)

;; Block writes everywhere by default, then re-allow specific subpaths.
(deny file-write*)
(allow file-write*
  (subpath {writable_root_s})
  (subpath {rpc_root_s}){blackboard_grant}{adopted_grant}
  (subpath "/private/tmp")
  (subpath "/private/var/folders")
  (subpath "/private/var/tmp")
  (literal {claude_json})
{claude_credentials}{claude_config_extra}{codex_home_grant}{folder_grant_grant}
{policy_dirs})

{deny_app_data}{deny_engine_data}

{deny_privacy_dirs}

{deny_git_config}

{deny_adopted_writes}

{deny_provider_config}

{deny_claude_logins}

{deny_codex_logins}

{deny_git_credentials}

{KEYCHAIN_MACH_DENY}

{deny_appsupport}

{DEVICE_WRITE_RULES}
"#
    ))
}

/// The Keychain's mach services, denied to every agent. Claude's logins sit in
/// the login keychain under predictable names (`Claude Code-credentials[-…]`),
/// and the file denies below can't reach them: the keychain is served by
/// securityd. `com.apple.SecurityServer` is the one a lookup goes through
/// (measured: denying it alone makes `security find-generic-password` fail at
/// once, with no prompt); the others are its siblings. Trust evaluation runs
/// through `com.apple.trustd`, which stays allowed, so TLS keeps working.
const KEYCHAIN_MACH_DENY: &str = r#";; No Keychain access: logins reach an agent only as the host-resolved token.
(deny mach-lookup
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.securityd")
  (global-name "com.apple.securityd.xpc")
  (global-name "com.apple.security.agent"))"#;

/// The system's PEM bundle of trusted roots.
const SYSTEM_CA_BUNDLE: &str = "/etc/ssl/cert.pem";

/// codex verifies TLS against the roots the Keychain serves, which
/// [`KEYCHAIN_MACH_DENY`] takes away (measured: every request fails with
/// "invalid peer certificate: UnknownIssuer"). Point it at the system bundle
/// instead (`CODEX_CA_CERTIFICATE`, which codex reads ahead of the Keychain),
/// unless the user already chose a bundle of their own. Roots a user added
/// only to the Keychain (a corporate proxy's) are not in the bundle.
fn codex_ca_env(user_set: bool, bundle: &Path) -> Option<(String, String)> {
    (!user_set && bundle.is_file()).then(|| {
        (
            "CODEX_CA_CERTIFICATE".to_string(),
            bundle.to_string_lossy().into_owned(),
        )
    })
}

/// Whether the app's env or the login shell already names a CA bundle codex
/// would use.
fn user_sets_a_ca_bundle() -> bool {
    const VARS: [&str; 2] = ["CODEX_CA_CERTIFICATE", "SSL_CERT_FILE"];
    let shell = crate::bin_resolve::login_shell_env();
    VARS.iter().any(|var| {
        std::env::var_os(var).is_some_and(|v| !v.is_empty())
            || shell.is_some_and(|env| env.get(*var).is_some_and(|v| !v.is_empty()))
    })
}

/// SBPL deny, reads and writes alike, of the host's claude logins on disk:
/// the default config dir's `.credentials.json` (and a relocated dir's), and
/// the temp files the host writes a refreshed login through, and every
/// managed claude account dir. Each can hold a refresh token, and a
/// sandboxed claude signs in with the host-resolved access token instead
/// (`agent::host_login::claude`), so nothing in the sandbox has a use for them.
/// Every agent's profile carries it, whatever its provider, and so does the
/// Run profile; the Keychain items are closed off separately, for agents only
/// ([`KEYCHAIN_MACH_DENY`]). Paths in literal and
/// resolved form, like the grants. MUST follow the `(allow file-write* …)`
/// block.
fn deny_host_claude_logins(home: &Path, relocated_claude_dir: Option<&Path>) -> String {
    let mut deny = LoginDeny::default();
    let temp = crate::agent::credential_file::TEMP_PREFIX;
    deny.literal(&home.join(".claude").join(policy::CLAUDE_CREDENTIALS_FILE));
    deny.prefix(&home.join(".claude"), temp);
    if let Some(dir) = relocated_claude_dir {
        deny.literal(&dir.join(policy::CLAUDE_CREDENTIALS_FILE));
        deny.prefix(dir, temp);
    }
    if let Ok(root) = crate::agent::accounts::accounts_root() {
        deny.subpath(&root.join("claude"));
    }
    deny.block()
}

/// The same deny for the host's codex logins: the default home's `auth.json`,
/// the temp files the host writes a refreshed login through beside it (one
/// a crash left behind included), and every managed codex account dir. A
/// codex launch gets a credential without the refresh token in its overlay
/// (`agent::codex_home`). MUST follow the `(allow file-write* …)` block.
fn deny_host_codex_logins(home: &Path) -> String {
    let codex_home = policy::codex_home_dir(home);
    let mut deny = LoginDeny::default();
    deny.literal(&codex_home.join("auth.json"));
    deny.prefix(&codex_home, crate::agent::credential_file::TEMP_PREFIX);
    if let Ok(root) = crate::agent::accounts::accounts_root() {
        deny.subpath(&root.join("codex"));
    }
    deny.block()
}

/// SBPL deny of the user's own GitHub credentials at every location the tools
/// read them from: the home defaults always, plus any relocation the login
/// shell's env exports (both, never one or the other — see the body):
/// `~/.ssh` (keys, config); the `gh` CLI login (`~/.config/gh`, or
/// `$XDG_CONFIG_HOME/gh`, or `$GH_CONFIG_DIR`); git's `credential.helper=store`
/// file (`~/.git-credentials`, `~/.config/git/credentials`, or
/// `$XDG_CONFIG_HOME/git/credentials`); and connecting to the launchd-held
/// ssh-agent socket (`/private/tmp/com.apple.launchd.*/Listeners` —
/// `SSH_AUTH_SOCK` is dropped from the env too, but the socket path can be
/// globbed). Not covered: a credential store at a path only a git config names
/// (`credential.helper "store --file …"`), or an agent at another socket path
/// (1Password, gpg-agent) — the guarantee text says so.
///
/// The GitHub token stays on the host: an agent publishes only through the
/// host-brokered git RPC ops, which enforce its capabilities, the own-branch
/// rule and the approval prompt. With any of these an agent could push as the
/// user and skip all of that. Agent profile only. MUST follow the
/// `(allow file-write* …)` block.
fn deny_host_git_credentials(home: &Path) -> String {
    // The home defaults are denied unconditionally — an agent can unset or
    // change the XDG variables in its own shell, and whatever a tool wrote at
    // the default path before the user relocated it (or a cache daemon still
    // listening there) would otherwise stay usable. A relocation the login
    // shell exports is denied *in addition*, when it is an absolute path.
    let mut deny = LoginDeny::default();
    deny.subpath(&home.join(".ssh"));
    deny.literal(&home.join(".git-credentials"));
    let env_dir = |name: &str| {
        crate::bin_resolve::effective_env_var(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let config_roots = std::iter::once(home.join(".config")).chain(env_dir("XDG_CONFIG_HOME"));
    for root in config_roots {
        deny.subpath(&root.join("gh"));
        deny.literal(&root.join("git").join("credentials"));
    }
    if let Some(gh_dir) = env_dir("GH_CONFIG_DIR") {
        deny.subpath(&gh_dir);
    }
    // `credential.helper=cache` serves the token over a unix socket at git's
    // documented locations: `$XDG_CACHE_HOME/git/credential/socket` (default
    // `~/.cache/…`) and the legacy `~/.git-credential-cache/socket`. A socket
    // named only by `cache --socket <path>` is not covered.
    let cache_roots = std::iter::once(home.join(".cache")).chain(env_dir("XDG_CACHE_HOME"));
    let cache_sockets = socket_deny(
        cache_roots
            .map(|root| root.join("git").join("credential").join("socket"))
            .chain(std::iter::once(
                home.join(".git-credential-cache").join("socket"),
            )),
    );
    format!(
        ";; The user's ssh keys, ssh-agent, gh login and git credential stores: git in\n\
         ;; the sandbox has no credential path; publishing goes through the host-brokered\n\
         ;; RPC ops.\n\
         {}\n\
         {SSH_AGENT_NETWORK_DENY}\n\
         {cache_sockets}",
        deny.block()
    )
}

/// The launchd-managed ssh-agent listener every login session gets.
const SSH_AGENT_NETWORK_DENY: &str =
    r##"(deny network-outbound (regex #"^/private/tmp/com\.apple\.launchd\.[^/]+/Listeners$"))"##;

/// One `network-outbound` deny over unix sockets at `paths`, each in its
/// literal and resolved form like the file denies — connecting to a socket
/// is a network operation to the sandbox, so a file deny would not stop it.
fn socket_deny(paths: impl IntoIterator<Item = PathBuf>) -> String {
    let mut clauses: Vec<String> = Vec::new();
    for path in paths {
        for form in LoginDeny::forms(&path) {
            let clause = format!("  (literal {})", sbpl_string(&form.to_string_lossy()));
            if !clauses.contains(&clause) {
                clauses.push(clause);
            }
        }
    }
    format!("(deny network-outbound\n{})", clauses.join("\n"))
}

/// The clauses of a login deny, each path in its literal and resolved form,
/// like the grants (the sandbox checks resolved paths).
#[derive(Default)]
struct LoginDeny {
    clauses: Vec<String>,
}

impl LoginDeny {
    fn push(&mut self, line: String) {
        if !self.clauses.contains(&line) {
            self.clauses.push(line);
        }
    }

    fn forms(p: &Path) -> [PathBuf; 2] {
        [p.to_path_buf(), policy::resolve_existing_prefix(p)]
    }

    fn literal(&mut self, p: &Path) {
        for form in Self::forms(p) {
            self.push(format!(
                "  (literal {})",
                sbpl_string(&form.to_string_lossy())
            ));
        }
    }

    fn subpath(&mut self, p: &Path) {
        for form in Self::forms(p) {
            self.push(format!(
                "  (subpath {})",
                sbpl_string(&form.to_string_lossy())
            ));
        }
    }

    /// Every file directly in `dir` whose name starts with `prefix`.
    fn prefix(&mut self, dir: &Path, prefix: &str) {
        for form in Self::forms(dir) {
            let re = format!(
                "^{}/{}[^/]*$",
                sbpl_regex_escape(&form.to_string_lossy()),
                sbpl_regex_escape(prefix)
            );
            self.push(format!("  (regex {})", sbpl_string(&re)));
        }
    }

    fn block(self) -> String {
        format!("(deny file-read* file-write*\n{})", self.clauses.join("\n"))
    }

    /// The same clauses as a write-only deny: readable, never writable.
    fn write_block(self) -> String {
        format!("(deny file-write*\n{})", self.clauses.join("\n"))
    }
}

/// SBPL `(subpath …)` grant lines for the policy dirs, each emitted in its
/// literal form and — when different — its symlink-resolved form (deduped).
/// The sandbox checks *resolved* write paths, so an env-relocated provider dir
/// that passes through a symlink (`CODEX_HOME=/tmp/codex` → writes observed at
/// `/private/tmp/codex`) is denied by the raw grant alone. The literal form is
/// kept alongside: for the default home-relative dirs both forms are equal
/// (home is canonical), and when a leaf like `~/.claude` is itself a symlink
/// the literal path is what the `claude_config_extra` dedup compares against.
///
/// Every candidate — literal and resolved — passes [`policy::bin_resident`]
/// before it's emitted: a default dir whose leaf symlinks into a PATH-style
/// bin dir (`~/.claude` → `~/.local/bin/claude`) must not have its resolved
/// form granted, or writes through the symlink would land agent-controlled
/// files on the user's PATH (invariant 1). Env-relocated dirs are already
/// rejected at resolution time, but the default home-relative dirs never pass
/// through that check, so it's re-applied here at the emission seam. Skipping
/// is fail-closed: with the resolved form denied, the provider's writes
/// through the symlink are refused rather than hijackable.
fn subpath_grants(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for dir in dirs {
        let resolved = policy::resolve_existing_prefix(&dir);
        for p in [dir, resolved] {
            if policy::bin_resident(&p) {
                continue;
            }
            let line = format!("  (subpath {})", sbpl_string(&p.to_string_lossy()));
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// SBPL `(literal …)` grant lines for one file, in its literal and — when
/// different — symlink-resolved form, minus any bin-resident form (invariant 1),
/// the file counterpart of [`subpath_grants`].
fn literal_grants(file: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in [file.to_path_buf(), policy::resolve_existing_prefix(file)] {
        if policy::bin_resident(&p) {
            continue;
        }
        let line = format!("  (literal {})", sbpl_string(&p.to_string_lossy()));
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// The leading `sandbox-exec` argv for a profile: `["-p", <profile text>]`.
///
/// The profile is passed **in argv, never through a file**. `-f <path>` would
/// mean writing it somewhere and having `sandbox-exec` read it back at the
/// child's `exec` — and every temp location we could write it to
/// (`std::env::temp_dir()`, i.e. `/var/folders/…`) is a subpath these very
/// profiles grant confined processes write access to. A already-running agent
/// could then watch for the predictable filename and overwrite the profile in
/// the window between our write and `sandbox-exec`'s read, choosing the policy
/// the *next* agent launches under. Argv closes that window by construction:
/// there is no file to race, and nothing on disk to unlink afterwards (which is
/// why launches no longer carry a `Keepalive`).
///
/// SBPL is whitespace-insensitive and `;;` comments end at the newline, so the
/// multi-line profile survives as a single argv element unchanged. Profiles run
/// a few KB against a 1 MB `ARG_MAX`, so there is no size concern.
pub fn profile_args(text: &str) -> [String; 2] {
    ["-p".to_string(), text.to_string()]
}

/// Splice an optional rule block into a profile template: a blank line and the
/// block, or nothing at all. Keeps a profile that has no such block — any
/// caller that never published a data dir, where [`deny_engine_data_dir`] is a
/// no-op — byte-for-byte what it was before the block existed, rather than
/// gaining a stray blank line.
fn block_after(block: String) -> String {
    if block.is_empty() {
        block
    } else {
        format!("\n\n{block}")
    }
}

fn sbpl_string(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// SBPL `file-write*` filter clauses for a claude config dir's
/// `.credentials.json` — the one file under the config dir that must stay
/// writable (claude's OAuth refresh persists the rotated token here). Emitted as
/// filters for the enclosing `(allow file-write* …)` block, alongside the island
/// `(subpath …)` grants.
///
/// It's a *regex*, not a `(literal …)`: claude rewrites the file atomically via
/// the `write-file-atomic` pattern — write a sibling temp file (`<path>.<pid>
/// <rand>`) in the same dir, then `rename` it over the target — so a literal on
/// the final name alone would deny the temp write and break the refresh. The
/// anchored `^<dir>/\.credentials\.json.*$` matches the target *and* its
/// atomic-temp siblings (both share the `.credentials.json` prefix) while
/// granting nothing else under the config dir.
///
/// Emitted in the dir's literal form and — when different — its symlink-resolved
/// form (the sandbox checks resolved write paths), same as [`subpath_grants`]; a
/// bin-resident form is dropped (invariant 1) so a config dir symlinked into a
/// PATH bin dir can't smuggle a writable on-PATH file. The dir path is
/// regex-escaped ([`sbpl_regex_escape`]) before interpolation — `sbpl_string`
/// only escapes for string literals, and a home dir can contain regex
/// metacharacters (`.`, `+`, `(`, …) that would otherwise change the match.
///
/// The pattern is emitted as a *string* argument — `(regex "…")` via
/// [`sbpl_string`] — never as a raw `#"…"` regex literal: raw literals have no
/// reliable in-literal quote escaping, so a `"` in the dir path would terminate
/// the literal early and let the path's remainder parse as profile text
/// (policy injection via path contents) or fail the profile outright. The
/// string form composes correctly: `sbpl_string` doubles the regex escapes'
/// backslashes and escapes any quote, and the Scheme string reader undoes
/// exactly that before the regex engine sees the pattern.
fn claude_credentials_rules(config_dir: &Path) -> Vec<String> {
    let resolved = policy::resolve_existing_prefix(config_dir);
    let mut out: Vec<String> = Vec::new();
    for dir in [config_dir.to_path_buf(), resolved] {
        if policy::bin_resident(&dir) {
            continue;
        }
        let re = format!(
            "^{}/{}.*$",
            sbpl_regex_escape(&dir.to_string_lossy()),
            sbpl_regex_escape(policy::CLAUDE_CREDENTIALS_FILE),
        );
        let line = format!("  (regex {})", sbpl_string(&re));
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// Backslash-escape the regex metacharacters in `s` so it can be embedded as a
/// literal fragment inside an SBPL `#"…"` regex. The set covers the POSIX/ERE
/// metacharacters SBPL's regex engine recognizes; `/` is not special and is left
/// as-is. Distinct from [`sbpl_string`], which escapes for *string* literals
/// (only `"`/`\`) and would leave a `.` in a path matching any character.
fn sbpl_regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '^' | '$' | '.' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn canonical(p: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(p).map_err(|e| Error::Other(format!("canonicalize {}: {e}", p.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The project every test launch is for.
    const PROJECT: &str = "project-a";

    /// The launcher argv a seatbelt plan puts ahead of the agent's own.
    fn prefix_of(plan: &LaunchPlan) -> &[String] {
        let LauncherArgs::Prefix(prefix) = &plan.launcher_args else {
            panic!("seatbelt plans carry a prefix");
        };
        prefix
    }

    /// The toolchain cache root a test profile grants. The builders take it as
    /// computed, so any path will do; the layout is pinned in
    /// `sandbox::toolchain_cache`.
    static CACHE: std::sync::LazyLock<PathBuf> =
        std::sync::LazyLock::new(|| PathBuf::from("/Users/u/.fletch/toolchain-cache/project-a"));

    #[test]
    fn profile_includes_writable_root_and_denies_writes_by_default() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("agent-parent");
        let rpc = td.path().join("rpc");
        let home = td.path().join("home");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&rpc).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let canonical_rpc = std::fs::canonicalize(&rpc).unwrap();

        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains(&format!("\"{}\"", canonical_root.display())));
        // The mailbox lives outside the checkout tree, so it needs its own entry.
        assert!(profile.contains(&format!("\"{}\"", canonical_rpc.display())));
        // macOS-native per-user state dirs, needed by the agents' toolchains.
        assert!(profile.contains("/Library/Caches"));
        assert!(profile.contains("/Library/Application Support"));
    }

    /// Policy invariant 3: the agent profile carves every repo's git-executable
    /// config back out of the writable checkout — and does so as a *pattern*, so
    /// a repo added to a live workspace is covered too. `.gitattributes` stays
    /// writable: it is tracked source, and inert while it cannot define the
    /// driver it names.
    #[test]
    fn agent_profile_denies_git_exec_config_but_not_gitattributes() {
        let td = tempfile::tempdir().unwrap();
        let (root, rpc, home) = (
            td.path().join("agent-parent"),
            td.path().join("rpc"),
            td.path().join("home"),
        );
        for d in [&root, &rpc, &home] {
            std::fs::create_dir_all(d).unwrap();
        }
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let escaped = sbpl_regex_escape(&canonical_root.to_string_lossy());

        // Scoped to this agent's writable root, never a bare `.git` pattern that
        // would also deny the user's own repositories.
        assert!(
            profile.contains(&format!(
                r#"^{escaped}(/.*)?/\.git/(config|config\.worktree)$"#
            )),
            "profile must deny the git config files under the writable root"
        );
        assert!(
            profile.contains(&format!(r#"^{escaped}(/.*)?/\.git/(hooks|info)(/|$)"#)),
            "profile must deny the git hook/info subtrees under the writable root"
        );
        // The deny must follow the allow block — SBPL is last-match-wins, so an
        // earlier deny would simply be overridden by the checkout grant.
        let allow = profile
            .find("(allow file-write*")
            .expect("write allow block");
        let deny = profile.find(r"/\.git/(config").expect("git config deny");
        assert!(
            allow < deny,
            "the deny must come after the write allow block"
        );
        // Both patterns stay scoped *inside* a `.git/` dir. The trailing slash is
        // load-bearing: `\.git` alone would prefix-match the tracked
        // `.gitattributes`, which must stay writable.
        for scoped in [r"/\.git/(config", r"/\.git/(hooks"] {
            assert!(profile.contains(scoped), "{scoped} must stay .git/-scoped");
        }
    }

    /// Manual/local acceptance check (macOS-only, `#[ignore]`d so it's off the
    /// Linux CI path — and it cannot run inside Fletch's own sandbox, where a
    /// nested `sandbox_apply` is refused). The test above proves the profile
    /// *text*; only this proves the kernel enforces it. Run with:
    ///   cargo test --lib seatbelt_denies_writing_git_config -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_denies_writing_git_config() {
        let td = tempfile::tempdir().unwrap();
        let (root, rpc, home) = (
            td.path().join("agent-parent"),
            td.path().join("rpc"),
            td.path().join("home"),
        );
        let repo = root.join("repo");
        for d in [&rpc, &home, &repo.join(".git/hooks")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();

        // `sh -c 'printf x > <path>'` under the profile: exit 0 means the write
        // landed, non-zero means the sandbox refused it. The path is single-quoted
        // so a space in it (`Library/Application Support`) can't split the
        // redirect and land the write on a different, allowed path.
        let write_allowed = |path: &std::path::Path| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(&profile))
                .args(["/bin/sh", "-c", &format!("printf x > '{}'", path.display())])
                .status()
                .expect("sandbox-exec")
                .success()
        };

        assert!(
            write_allowed(&repo.join("src.rs")),
            "the checkout itself must stay writable — the profile is broken, not strict"
        );
        for denied in [
            repo.join(".git/config"),
            repo.join(".git/config.worktree"),
            repo.join(".git/hooks/post-commit"),
            repo.join(".git/info/attributes"),
        ] {
            assert!(!write_allowed(&denied), "{} was writable", denied.display());
        }
        // The tracked attributes file is working-tree source: still writable.
        assert!(
            write_allowed(&repo.join(".gitattributes")),
            ".gitattributes is tracked source and must stay writable"
        );
        // A repo created *after* launch is covered too — the rule is a pattern,
        // not an enumeration of the workspace's repos.
        let late = root.join("added-later");
        std::fs::create_dir_all(late.join(".git")).unwrap();
        assert!(!write_allowed(&late.join(".git/config")));
    }

    /// The kernel half of the account-dir grants (same caveats as
    /// `seatbelt_denies_writing_git_config`): a codex account's home takes its
    /// session writes but not a `config.toml` — neither a fresh one nor one
    /// replacing the shared link — and a claude account's dir takes its islands
    /// and `.claude.json` but not `settings.json`. The dirs live under the
    /// per-user temp tree, which the profile grants whole, so every denial here
    /// is proven by an explicit deny clause, not by the absence of a grant.
    /// Run with:
    ///   cargo test --lib seatbelt_enforces_account_dir_grants -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_enforces_account_dir_grants() {
        let (td, root, rpc, home) = sandbox_dirs();
        let codex = td.path().join("accounts/codex/work");
        let claude = td.path().join("accounts/claude/work");
        std::fs::create_dir_all(codex.join("sessions")).unwrap();
        std::fs::create_dir_all(claude.join("projects")).unwrap();
        let shared = td.path().join("shared-config.toml");
        std::fs::write(&shared, "").unwrap();
        std::os::unix::fs::symlink(&shared, codex.join("config.toml")).unwrap();

        let run = |profile: &str, script: String| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(profile))
                .args(["/bin/sh", "-c", &script])
                .status()
                .expect("sandbox-exec")
                .success()
        };

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            Some(codex.as_path()),
            &[],
            &[],
        )
        .unwrap();
        let rollout = codex.join("sessions/rollout.jsonl");
        assert!(run(&profile, format!("printf x > '{}'", rollout.display())));
        let config = codex.join("config.toml");
        assert!(!run(
            &profile,
            format!("rm -f '{0}' && printf x > '{0}'", config.display())
        ));
        assert!(config.symlink_metadata().unwrap().file_type().is_symlink());

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(claude.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let transcript = claude.join("projects/s.jsonl");
        assert!(run(
            &profile,
            format!("printf x > '{}'", transcript.display())
        ));
        let state = claude.join(".claude.json");
        assert!(run(&profile, format!("printf x > '{}'", state.display())));
        let settings = claude.join("settings.json");
        assert!(!run(
            &profile,
            format!("printf x > '{}'", settings.display())
        ));
    }

    /// The kernel half of `profile_denies_reading_the_hosts_codex_logins`:
    /// under the profile a process can read the overlay's launch credential
    /// but neither the default home's `auth.json` nor an account's. Run with:
    ///   cargo test --lib seatbelt_hides_the_hosts_codex_logins -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_hides_the_hosts_codex_logins() {
        crate::agent::accounts::with_test_root(|accounts| {
            let (_td, root, rpc, home) = sandbox_dirs();
            let default_auth = policy::codex_home_dir(&home).join("auth.json");
            let account_auth = accounts.join("codex/work/auth.json");
            let leftover = policy::codex_home_dir(&home).join(".fletch-auth-crashed");
            let neighbour = policy::codex_home_dir(&home).join("history.jsonl");
            let overlay = root.join(".fletch-codex-home");
            for file in [
                &default_auth,
                &account_auth,
                &leftover,
                &neighbour,
                &overlay.join("auth.json"),
            ] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "{}").unwrap();
            }
            let profile = build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                None,
                None,
                None,
                false,
                Some(overlay.as_path()),
                &[],
                &[],
            )
            .unwrap();
            let reads = |file: &Path| {
                std::process::Command::new(SANDBOX_EXEC)
                    .args(profile_args(&profile))
                    .args(["/bin/cat", &file.to_string_lossy()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .expect("sandbox-exec")
                    .success()
            };
            assert!(reads(&overlay.join("auth.json")));
            assert!(!reads(&default_auth));
            assert!(!reads(&account_auth));
            assert!(!reads(&leftover));
            assert!(reads(&neighbour));
        });
    }

    /// Invariant 2's deny-inside-grant, at the profile level: each non-claude
    /// provider's command-defining config is denied write while its root stays
    /// granted. Without it, an agent poisons e.g. `~/.gemini/settings.json`
    /// (`mcpServers`) and gets host code execution the next time gemini runs
    /// outside the sandbox.
    #[test]
    fn agent_profile_denies_provider_exec_config_but_keeps_roots_writable() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("agent-parent");
        let rpc = td.path().join("rpc");
        let home = td.path().join("home");
        for d in [&root, &rpc, &home] {
            std::fs::create_dir_all(d).unwrap();
        }
        let home = std::fs::canonicalize(&home).unwrap();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();

        let denied = policy::provider_exec_config_denials(&home);
        assert!(!denied.files.is_empty() && !denied.dirs.is_empty());
        // Every command-defining file/dir is denied write in the emitted profile.
        for p in denied.files.iter().chain(denied.dirs.iter()) {
            let s = sbpl_string(&p.to_string_lossy());
            assert!(
                profile.contains(&format!("(literal {s})"))
                    || profile.contains(&format!("(subpath {s})")),
                "profile must deny provider exec-config {}",
                p.display()
            );
        }
        // …while the provider roots themselves stay granted (deny-inside-grant, not
        // a root withdrawal), so per-turn session/auth state writes keep working.
        for root_dir in [home.join(".gemini"), home.join(".cursor"), home.join(".pi")] {
            let s = sbpl_string(&root_dir.to_string_lossy());
            assert!(
                profile.contains(&format!("(subpath {s})")),
                "provider root {} must stay granted",
                root_dir.display()
            );
        }
    }

    /// Both profiles grant the project's toolchain cache root the same way, in
    /// its literal and resolved forms, and never the directory above it. If the
    /// agent profile ever loses its root, every package-manager write fails
    /// closed again and agents go back to improvising a cache dir inside the
    /// checkout; if Run loses it, the two halves silently maintain separate
    /// caches. If either grants the directory, which holds every project's
    /// root, any project can plant what another project's Run executes.
    #[test]
    fn both_profiles_grant_the_toolchain_cache_root_and_never_its_dir() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("agent-parent");
        let rpc = td.path().join("rpc");
        let real_home = td.path().join("real-home");
        for d in [&root, &rpc, &real_home] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Reached through a link, so the literal and resolved forms differ.
        let home = td.path().join("home");
        std::os::unix::fs::symlink(&real_home, &home).unwrap();
        let cache = home.join(".fletch/toolchain-cache").join(PROJECT);
        let resolved = policy::resolve_existing_prefix(&cache);
        assert_ne!(cache, resolved);
        let subpath = |p: &Path| format!("(subpath \"{}\")", p.display());

        let agent = build_profile(
            &root,
            &rpc,
            &home,
            &cache,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let run = build_run_profile(&root, &home, &cache, &[]).unwrap();
        for (name, profile) in [("agent", &agent), ("run", &run)] {
            for form in [&cache, &resolved] {
                assert!(
                    profile.contains(&subpath(form)),
                    "{name} profile is missing the toolchain cache root {}",
                    form.display()
                );
                let dir = form.parent().unwrap();
                assert!(
                    !profile.contains(&subpath(dir)),
                    "{name} profile grants every project's cache: {}",
                    dir.display()
                );
            }
        }
    }

    /// Run gets the agent's host-login file denies: it runs with the project's
    /// shared env and executes whatever the project's agents left in its cache,
    /// so it must not be the profile that can read a refresh token from disk.
    /// After the allow block, since SBPL is last-match-wins.
    #[test]
    fn run_profile_denies_the_hosts_claude_and_codex_logins() {
        crate::agent::accounts::with_test_root(|accounts| {
            let td = tempfile::tempdir().unwrap();
            let checkout = td.path().join("checkout");
            let home = td.path().join("home");
            for d in [&checkout, &home] {
                std::fs::create_dir_all(d).unwrap();
            }
            let home = std::fs::canonicalize(&home).unwrap();
            let profile = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
            let allow_at = profile.find("(allow file-write*").unwrap();
            let denied_at = |clause: String| {
                profile
                    .find(&clause)
                    .unwrap_or_else(|| panic!("{clause} not in {profile}"))
            };
            for clause in [
                format!(
                    "(literal \"{}\")",
                    home.join(".claude")
                        .join(policy::CLAUDE_CREDENTIALS_FILE)
                        .display()
                ),
                format!("(subpath \"{}\")", accounts.join("claude").display()),
                format!(
                    "(literal \"{}\")",
                    policy::codex_home_dir(&home).join("auth.json").display()
                ),
                format!("(subpath \"{}\")", accounts.join("codex").display()),
            ] {
                assert!(denied_at(clause) > allow_at);
            }
            assert!(
                !profile.contains("com.apple.SecurityServer"),
                "the Keychain deny is an agent-only decision for now"
            );
        });
    }

    #[test]
    fn agent_profile_narrows_local_and_config_away_from_bin_and_root() {
        // The security fix: the agent profile must NOT grant blanket `~/.local`
        // (it contains `~/.local/bin`, a PATH dir → host-command hijack) or
        // blanket `~/.config` (config poisoning: git core.hooksPath, fish, gh).
        // It grants the narrow replacements instead, and every provider dot-dir
        // and cache dir stays exactly as before.
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let h = canonical_home.display();

        // Blanket roots ABSENT (the whole point of the fix).
        assert!(
            !profile.contains(&format!("(subpath \"{h}/.local\")")),
            "blanket ~/.local must not be on the agent allow-list"
        );
        assert!(
            !profile.contains(&format!("(subpath \"{h}/.config\")")),
            "blanket ~/.config must not be on the agent allow-list"
        );
        // No `~/.local/bin` grant may appear in any form.
        assert!(
            !profile.contains(&format!("{h}/.local/bin")),
            "no ~/.local/bin grant may appear"
        );

        // Narrow replacements PRESENT. The scratch dirs are fixed
        // home-relative paths; opencode's config dir is env-dependent
        // (`$XDG_CONFIG_HOME` — CI runners export their own), so assert it via
        // the same policy resolution the profile builder uses.
        for narrow in [".local/share", ".local/state"] {
            assert!(
                profile.contains(&format!("(subpath \"{h}/{narrow}\")")),
                "agent profile should grant the narrow {narrow}"
            );
        }
        let opencode_config = policy::opencode_config_dir(&canonical_home);
        assert!(
            profile.contains(&format!("(subpath \"{}\")", opencode_config.display())),
            "agent profile should grant the narrow opencode config dir"
        );
        // The user's codex home is not granted: codex runs in a per-agent
        // overlay, and its login lives here.
        let codex_home = policy::codex_home_dir(&canonical_home);
        assert!(
            !profile.contains(&format!("(subpath \"{}\")", codex_home.display())),
            "agent profile must not grant the codex home dir"
        );
        // Everything else unchanged: provider dot-dirs, caches, macOS-native.
        // (`.claude` is deliberately NOT here — its root is no longer granted;
        // see `agent_profile_grants_claude_islands_not_the_config_root`.)
        for dir in [
            ".cursor",
            ".gemini",
            ".pi",
            ".npm",
            ".cache",
            "Library/Caches",
            "Library/Application Support",
        ] {
            assert!(
                profile.contains(&format!("(subpath \"{h}/{dir}\")")),
                "agent profile should still grant {dir}"
            );
        }
        // The `~/.claude.json` top-level state file stays a literal grant.
        assert!(
            profile.contains(&format!("(literal \"{h}/.claude.json\")")),
            "agent profile should keep the ~/.claude.json literal grant"
        );
    }

    #[test]
    fn subpath_grants_emit_resolved_form_for_symlinked_dirs() {
        // The sandbox checks resolved write paths: an env-relocated dir behind
        // a symlink (CODEX_HOME=/tmp/codex → /private/tmp/codex) must be
        // granted in resolved form too, or its writes are denied.
        let td = tempfile::tempdir().unwrap();
        let real = td.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = td.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let grants = subpath_grants([link.clone()]);
        let canonical_real = std::fs::canonicalize(&real).unwrap();
        assert!(
            grants.contains(&format!("  (subpath \"{}\")", link.display())),
            "literal form kept"
        );
        assert!(
            grants.contains(&format!("  (subpath \"{}\")", canonical_real.display())),
            "resolved form added"
        );

        // A dir that resolves to itself yields exactly one grant — no
        // duplicate lines for the common (canonical) case.
        assert_eq!(subpath_grants([canonical_real]).len(), 1);
    }

    #[test]
    fn subpath_grants_never_emit_bin_resident_paths() {
        // A default provider dir whose leaf symlinks into a PATH-style bin dir
        // (~/.claude → ~/.local/bin/claude) must not have its resolved form
        // emitted — that would grant an agent-writable subtree on the user's
        // PATH through the symlink (invariant 1). Fail closed instead.
        let td = tempfile::tempdir().unwrap();
        let target = td.path().join(".local/bin/claude");
        std::fs::create_dir_all(&target).unwrap();
        let link = td.path().join(".claude");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let grants = subpath_grants([link]);
        assert!(
            grants.is_empty(),
            "no grant may be emitted for a bin-resident dir, got: {grants:?}"
        );
    }

    #[test]
    fn profile_omits_provider_dirs_symlinked_into_bin() {
        // End-to-end through build_profile: with ~/.claude symlinked into
        // ~/.local/bin, neither the resolved bin subtree nor any other
        // .local/bin path may appear on the allow-list, while the remaining
        // provider dirs stay granted.
        let (_td, root, rpc, home) = sandbox_dirs();
        let target = home.join(".local/bin/claude");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, home.join(".claude")).unwrap();

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        // The login read-deny names the credentials file through the link
        // too (the sandbox checks resolved paths); only the grants matter.
        let grants = &profile[..profile
            .find("(deny file-read* file-write*")
            .unwrap_or(profile.len())];
        assert!(
            !grants.contains(".local/bin"),
            "a symlinked ~/.claude must not smuggle a bin subtree onto the allow-list"
        );
        assert!(
            profile.contains(&format!(
                "(subpath \"{}/.cursor\")",
                canonical_home.display()
            )),
            "other provider dirs stay granted"
        );
    }

    #[test]
    fn profile_rejects_bin_resident_claude_config_dir() {
        // CLAUDE_CONFIG_DIR pointed into a PATH-style bin dir must not become
        // a write grant (invariant 1) — claude fails closed instead.
        let (_td, root, rpc, home) = sandbox_dirs();
        let cfg = home.join(".local/bin/claude-cfg");
        std::fs::create_dir_all(&cfg).unwrap();

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(cfg.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            !profile.contains(".local/bin"),
            "bin-resident CLAUDE_CONFIG_DIR must not appear on the allow-list"
        );
    }

    #[test]
    fn agent_profile_grants_blackboard_only_when_present_and_not_its_parent() {
        let (td, root, rpc, home) = sandbox_dirs();
        // A run blackboard living outside the checkout tree, like the mailbox.
        let board = td.path().join("runs/run-1/blackboard");
        std::fs::create_dir_all(&board).unwrap();
        let canonical_board = std::fs::canonicalize(&board).unwrap();

        // Absent by default: an ordinary (non-workflow) agent gets no grant.
        let plain = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            !plain.contains(&canonical_board.to_string_lossy().to_string()),
            "no blackboard grant without a blackboard"
        );

        // Granted: the *exact* blackboard dir is a writable subpath.
        let granted = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            Some(board.as_path()),
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            granted.contains(&format!("(subpath \"{}\")", canonical_board.display())),
            "granted profile must allow writing inside the blackboard"
        );
        // …but not its parent — a process can't write *beside* the blackboard
        // (a sibling run's dir stays unwritable). Mirrors the seatbelt
        // acceptance: write inside the grant, not next to it.
        let parent = canonical_board.parent().unwrap();
        assert!(
            !granted.contains(&format!("(subpath \"{}\")", parent.display())),
            "the blackboard's parent must not be granted"
        );
    }

    /// The folders macOS guards with a privacy prompt are denied by name so an
    /// agent's first `find ~` can't raise one, and only what this launch was
    /// handed inside one comes back: a source repo in `~/Documents` read-only
    /// (the clone borrows its objects), after the deny, and never a repo that
    /// sits elsewhere, which needs no exception.
    #[test]
    fn agent_profile_denies_macos_privacy_dirs_and_gives_back_a_source_repo_inside() {
        let (td, root, rpc, home) = sandbox_dirs();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let in_documents = home.join("Documents/repo");
        let elsewhere = td.path().join("code/repo");
        for d in [&in_documents, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }

        let plain = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let deny_at = plain
            .find("(deny file-read* file-write*\n  (subpath \"")
            .expect("the guarded folders are denied in one block");
        let block = &plain[deny_at..];
        for d in policy::MACOS_PRIVACY_DIRS {
            let line = format!("  (subpath \"{}/{d}\")", canonical_home.display());
            assert!(block.contains(&line), "{d} must be denied: {block}");
        }
        assert!(
            !plain.contains("(allow file-read*\n  (subpath"),
            "nothing is given back when no root sits inside a guarded folder"
        );

        let granted = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[in_documents.clone(), elsewhere.clone()],
            &[],
        )
        .unwrap();
        let repo = std::fs::canonicalize(&in_documents).unwrap();
        let reallow = format!("(allow file-read*\n  (subpath \"{}\"))", repo.display());
        let reallow_at = granted
            .find(&reallow)
            .expect("the repo in Documents is readable again");
        assert!(
            reallow_at > deny_at,
            "the re-allow must follow the deny (last-match-wins)"
        );
        assert!(
            !granted.contains(&format!("file-write*\n  (subpath \"{}\")", repo.display())),
            "a source repository is never writable"
        );
        let other = std::fs::canonicalize(&elsewhere).unwrap();
        assert!(
            !granted.contains(&other.to_string_lossy().to_string()),
            "a repo outside the guarded folders needs no exception"
        );
        // The re-allow precedes invariant 3's deny, which must still win inside.
        assert!(reallow_at < granted.find("\\.git/(config|config\\.worktree)$").unwrap());
    }

    /// A folder the user granted read-only is read back out of the privacy deny
    /// and never written; one granted writable joins the write allow-list, is
    /// re-allowed read-write inside the guarded folder, and carries invariant 3
    /// so a repository in it cannot be handed a hook.
    #[test]
    fn agent_profile_applies_folder_grants_by_mode() {
        let (td, root, rpc, home) = sandbox_dirs();
        let specs = home.join("Documents/specs");
        let out = home.join("Desktop/out");
        let elsewhere = td.path().join("code/lib");
        for d in [&specs, &out, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        let grants = [
            FolderGrant {
                path: canon(&specs),
                writable: false,
            },
            FolderGrant {
                path: canon(&out),
                writable: true,
            },
            FolderGrant {
                path: canon(&elsewhere),
                writable: false,
            },
        ];

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &grants,
        )
        .unwrap();
        let (specs, out, elsewhere) = (canon(&specs), canon(&out), canon(&elsewhere));
        let allow_block = {
            let start = profile.find("(allow file-write*").unwrap();
            &profile[start..start + profile[start..].find("\n\n").unwrap()]
        };
        assert!(
            allow_block.contains(&format!("(subpath \"{}\")", out.display())),
            "a writable grant is on the write allow-list: {allow_block}"
        );
        assert!(
            !allow_block.contains(&specs.to_string_lossy().to_string()),
            "a read-only grant is not: {allow_block}"
        );
        let deny_at = profile
            .find("(deny file-read* file-write*\n  (subpath \"")
            .unwrap();
        let read_back = format!("(allow file-read*\n  (subpath \"{}\"))", specs.display());
        assert!(profile.find(&read_back).unwrap() > deny_at);
        let write_back = format!(
            "(allow file-read* file-write*\n  (subpath \"{}\"))",
            out.display()
        );
        assert!(profile.find(&write_back).unwrap() > deny_at);
        assert!(
            !profile.contains(&elsewhere.to_string_lossy().to_string()),
            "a read-only grant outside the guarded folders needs no rule"
        );
        let git_deny = format!(
            "(regex #\"^{}(/.*)?/\\.git/",
            sbpl_regex_escape(&out.to_string_lossy())
        );
        assert!(
            profile.find(&git_deny).unwrap() > profile.find(&write_back).unwrap(),
            "invariant 3 covers a writable grant and wins over its re-allow"
        );
    }

    /// The kernel half of a folder grant inside a guarded folder (same caveats
    /// as `seatbelt_denies_writing_git_config`), for a name with spaces and a
    /// character outside ASCII: the granted folder reads, the read-only one
    /// takes no write, the writable one does, and the rest of Downloads stays
    /// closed. Run with:
    ///   cargo test --lib seatbelt_reads_a_granted_folder_inside_downloads -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_reads_a_granted_folder_inside_downloads() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let downloads = home.join("Downloads");
        let prototype = downloads.join("V2 prototype · press play-html");
        let out = downloads.join("out dir");
        let other = downloads.join("other");
        for d in [&prototype, &out, &other] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("README.md"), "hi").unwrap();
        }
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        let (prototype, out, other) = (canon(&prototype), canon(&out), canon(&other));
        let grants = [
            FolderGrant {
                path: prototype.clone(),
                writable: false,
            },
            FolderGrant {
                path: out.clone(),
                writable: true,
            },
        ];
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &grants,
        )
        .unwrap();
        let run = |script: String| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(&profile))
                .args(["/bin/sh", "-c", &script])
                .status()
                .expect("sandbox-exec")
                .success()
        };
        let reads = |dir: &Path| {
            run(format!(
                "ls '{0}' >/dev/null && cat '{0}/README.md' >/dev/null",
                dir.display()
            ))
        };
        let writes = |dir: &Path| run(format!("printf x > '{}/new.txt'", dir.display()));

        assert!(
            run("true".into()),
            "sandbox-exec did not apply the profile (it cannot nest inside another sandbox)"
        );
        assert!(reads(&prototype), "a granted folder must read");
        assert!(!writes(&prototype), "a read-only grant takes no write");
        assert!(reads(&out) && writes(&out), "a writable grant does both");
        assert!(!reads(&other), "the rest of Downloads stays closed");
        assert!(!run(format!(
            "ls '{}' >/dev/null",
            canon(&downloads).display()
        )));
    }

    /// A kernel step's checkout is the run's shared tree, outside the writable
    /// root — so the profile has to grant it (or the agent can't edit the code
    /// it was spawned for) *and* carry invariant 3 into it (or `.git/config`
    /// becomes host code execution the next time Fletch runs git there).
    #[test]
    fn agent_profile_grants_an_adopted_tree_and_keeps_invariant_3_over_it() {
        let (td, root, rpc, home) = sandbox_dirs();
        let tree = td.path().join("runs/run-1/repo");
        std::fs::create_dir_all(&tree).unwrap();
        let canonical_tree = std::fs::canonicalize(&tree).unwrap();

        let plain = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            !plain.contains(&canonical_tree.to_string_lossy().to_string()),
            "no adoption grant for an agent that owns its checkout"
        );

        let granted = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            Some(tree.as_path()),
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            granted.contains(&format!("(subpath \"{}\")", canonical_tree.display())),
            "the adopted tree must be writable: it is the agent's checkout"
        );
        // Its parent (the run dir, holding the blackboard and export area) is
        // not swept in by the grant.
        let parent = canonical_tree.parent().unwrap();
        assert!(
            !granted.contains(&format!("(subpath \"{}\")", parent.display())),
            "the run dir itself must not be granted"
        );
        // Invariant 3 follows the grant: one deny block per writable checkout
        // root, so `.git/config` is unwritable in the adopted tree too.
        let escaped = sbpl_regex_escape(&canonical_tree.to_string_lossy());
        assert!(
            granted.contains(&format!("^{escaped}(/.*)?/\\.git/")),
            "invariant 3 must cover the adopted tree: {granted}"
        );
    }

    /// The local reviewer adopts a coder's checkout to read it: the tree gets
    /// no grant, and a write deny over it — literal and resolved — comes after
    /// the allow block, so no other grant reopens it. A read-write adoption
    /// (a workflow step) is unchanged.
    #[test]
    fn a_read_only_adoption_is_denied_writes_and_granted_none() {
        let (td, root, rpc, home) = sandbox_dirs();
        let tree = td.path().join("agents/coder/repo");
        std::fs::create_dir_all(&tree).unwrap();
        let canonical_tree = std::fs::canonicalize(&tree).unwrap();
        let profile = |read_only| {
            build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                None,
                None,
                Some(tree.as_path()),
                read_only,
                None,
                &[],
                &[],
            )
            .unwrap()
        };
        let allow_block = |p: &str| {
            let start = p.find("(allow file-write*").unwrap();
            p[start..start + p[start..].find("\n\n").unwrap()].to_string()
        };
        let clause = |path: &Path| format!("(subpath \"{}\")", path.display());

        let read_only = profile(true);
        assert!(
            !allow_block(&read_only).contains(&clause(&canonical_tree)),
            "a read-only tree must not be granted: {read_only}"
        );
        let deny_at = read_only
            .find(&format!("(deny file-write*\n  {}", clause(&tree)))
            .unwrap_or_else(|| panic!("the literal form must be denied: {read_only}"));
        assert!(
            read_only[deny_at..].contains(&clause(&canonical_tree)),
            "the resolved form must be denied too"
        );
        assert!(
            deny_at > read_only.find("(allow file-write*").unwrap(),
            "the deny must follow the allow block, which it overrides"
        );
        // The rest of the agent's own surface stays writable.
        let rpc_root = std::fs::canonicalize(&rpc).unwrap();
        assert!(allow_block(&read_only).contains(&clause(&rpc_root)));
        assert!(allow_block(&read_only).contains("(subpath \"/private/tmp\")"));

        let read_write = profile(false);
        assert!(allow_block(&read_write).contains(&clause(&canonical_tree)));
        assert!(
            !read_write.contains("never to write"),
            "a read-write adoption carries no write deny"
        );
    }

    fn sandbox_dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("agent-parent");
        let rpc = td.path().join("rpc");
        let home = td.path().join("home");
        for p in [&root, &rpc, &home] {
            std::fs::create_dir_all(p).unwrap();
        }
        (td, root, rpc, home)
    }

    #[test]
    fn profile_grants_custom_claude_config_dir_islands_not_the_root() {
        // Regression: a sandboxed agent running with CLAUDE_CONFIG_DIR outside
        // ~/.claude couldn't write its config/transcripts/auth. It gets the same
        // writable *islands* (not the config-dir root — config-poisoning
        // narrowing) plus the credential file, relative to the custom dir.
        let (_td, root, rpc, home) = sandbox_dirs();
        let cfg = home.join(".claude-eve");
        std::fs::create_dir_all(&cfg).unwrap();

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(cfg.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        // The emitted paths must be canonical (symlink-resolved) so they match
        // what the sandbox resolves at write time — e.g. on macOS the tempdir
        // lives under /var → /private/var.
        let canonical_cfg = std::fs::canonicalize(&cfg).unwrap();

        // The config-dir ROOT is never granted.
        assert!(
            !profile.contains(&format!("(subpath \"{}\")", canonical_cfg.display())),
            "the custom config-dir root must not be granted, only its islands"
        );
        // Every island under the custom dir is granted.
        for island in policy::claude_write_island_dirs(&canonical_cfg) {
            assert!(
                profile.contains(&format!("(subpath \"{}\")", island.display())),
                "custom config dir should grant island {}",
                island.display()
            );
        }
        // The credential file gets its anchored regex rule under the custom
        // dir — asserted via the emitter itself; its exact escaping is covered
        // by `credentials_rules_escape_quotes_via_string_literals`.
        for rule in claude_credentials_rules(&canonical_cfg) {
            assert!(
                profile.contains(rule.trim_start()),
                "custom config dir should grant the .credentials.json rule {rule}"
            );
        }
    }

    /// A relocated claude keeps `.claude.json` inside its config dir, so the
    /// dir's own state file is granted alongside its islands — still never the
    /// root, which holds the linked `settings.json` (host hooks).
    #[test]
    fn profile_grants_a_relocated_claude_dirs_state_file() {
        let (td, root, rpc, home) = sandbox_dirs();
        let cfg = td.path().join("accounts/claude/work");
        std::fs::create_dir_all(&cfg).unwrap();
        let canonical_cfg = std::fs::canonicalize(&cfg).unwrap();

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(cfg.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(
            profile.contains(&format!(
                "(literal \"{}\")",
                canonical_cfg.join(".claude.json").display()
            )),
            "{profile}"
        );
        assert!(!profile.contains(&format!("(subpath \"{}\")", canonical_cfg.display())));
    }

    /// A relocated claude dir's `settings.json` (hooks) is denied outright,
    /// after the allow block, so the posture holds even when a broader grant
    /// encloses the dir — the default dir, granted by omission, gets no deny.
    #[test]
    fn profile_denies_a_relocated_claude_dirs_settings_file() {
        let (td, root, rpc, home) = sandbox_dirs();
        let cfg = td.path().join("accounts/claude/work");
        std::fs::create_dir_all(&cfg).unwrap();
        let canonical_cfg = std::fs::canonicalize(&cfg).unwrap();
        let deny = format!(
            "(literal \"{}\")",
            canonical_cfg.join("settings.json").display()
        );

        let plain = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(!plain.contains(&deny));

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(cfg.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let grant = format!(
            "(literal \"{}\")",
            canonical_cfg.join(".claude.json").display()
        );
        let grant_at = profile
            .find(&grant)
            .expect("the state file must be granted");
        let deny_at = profile.find(&deny).expect("settings.json must be denied");
        assert!(
            deny_at > grant_at,
            "the deny must follow the grant: {profile}"
        );
    }

    /// The codex overlay is granted whole and carries an invariant-2 deny
    /// over its `config.toml`, after the allow block, so last-match-wins makes
    /// the deny stick.
    #[test]
    fn profile_grants_the_codex_overlay_and_denies_its_config() {
        let (td, root, rpc, home) = sandbox_dirs();
        let account = td.path().join("elsewhere/.fletch-codex-home");
        std::fs::create_dir_all(&account).unwrap();
        let canonical_account = std::fs::canonicalize(&account).unwrap();

        let plain = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(!plain.contains(&canonical_account.to_string_lossy().to_string()));

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            Some(account.as_path()),
            &[],
            &[],
        )
        .unwrap();
        let grant = format!("(subpath \"{}\")", canonical_account.display());
        let deny = format!(
            "(literal \"{}\")",
            canonical_account.join("config.toml").display()
        );
        let grant_at = profile.find(&grant).expect("the overlay must be granted");
        let deny_at = profile.find(&deny).expect("its config.toml must be denied");
        assert!(
            deny_at > grant_at,
            "the deny must follow the grant: {profile}"
        );
        let parent = canonical_account.parent().unwrap();
        assert!(!profile.contains(&format!("(subpath \"{}\")", parent.display())));
    }

    /// Every agent's profile hides the host's codex logins, reads included:
    /// the default home's `auth.json` and every managed codex account dir.
    #[test]
    fn profile_denies_reading_the_hosts_codex_logins() {
        crate::agent::accounts::with_test_root(|accounts| {
            let (_td, root, rpc, home) = sandbox_dirs();
            let home = std::fs::canonicalize(&home).unwrap();
            let profile = build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                None,
                None,
                None,
                false,
                None,
                &[],
                &[],
            )
            .unwrap();
            let deny_at = profile
                .find("(deny file-read* file-write*\n")
                .expect("a read deny block");
            let denied = &profile[deny_at..];
            let auth = policy::codex_home_dir(&home).join("auth.json");
            assert!(
                denied.contains(&format!("(literal \"{}\")", auth.display())),
                "{denied}"
            );
            let account_root = accounts.join("codex");
            assert!(
                denied.contains(&format!("(subpath \"{}\")", account_root.display())),
                "{denied}"
            );
            let temp = format!(
                "(regex \"^{}/\\\\.fletch-auth-[^/]*$\")",
                sbpl_regex_escape(&policy::codex_home_dir(&home).to_string_lossy())
                    .replace('\\', "\\\\")
            );
            assert!(denied.contains(&temp), "{temp} not in {denied}");
            assert!(deny_at > profile.find("(allow file-write*").unwrap());
        });
    }

    /// A limits read's temporary codex home is made inside the codex accounts
    /// dir, which every agent's profile denies whole, so no agent can read
    /// the login in it or swap a link before the host's app-server starts.
    #[test]
    fn profile_denies_the_limits_reads_temporary_home() {
        crate::agent::accounts::with_test_root(|_| {
            let (_td, root, rpc, home) = sandbox_dirs();
            let profile = build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                None,
                None,
                None,
                false,
                None,
                &[],
                &[],
            )
            .unwrap();
            let parent = crate::agent::limits::app_server::limits_parent().unwrap();
            let deny_at = profile
                .find("(deny file-read* file-write*\n")
                .expect("a read deny block");
            assert!(
                profile[deny_at..].contains(&format!("(subpath \"{}\")", parent.display())),
                "{profile}"
            );
            assert!(parent.join(".limits-x").starts_with(&parent));
        });
    }

    /// No launch relocates into an account dir: codex runs in its overlay,
    /// claude accounts are a token source, and providers without accounts
    /// never do.
    #[test]
    fn no_launch_grants_an_account_dir_whatever_its_provider() {
        let (td, root, rpc, home) = sandbox_dirs();
        let account = td.path().join("accounts/x/work");
        std::fs::create_dir_all(&account).unwrap();
        let canonical_account = std::fs::canonicalize(&account).unwrap();
        let profile_for = |provider: &str| {
            let ctx = AgentLaunchCtx {
                agent_id: "a1",
                project_id: PROJECT,
                provider,
                writable_root: &root,
                source_repos: &[],
                rpc_dir: &rpc,
                cwd: &root,
                home: &home,
                blackboard: None,
                account_dir: Some(&account),
                oauth_token: None,
                codex_home: None,
                adopted_read_only: false,
                folder_grants: &[],
            };
            let plan = SandboxExecEngine
                .launch_agent(&ctx, "/usr/local/bin/agent")
                .unwrap();
            prefix_of(&plan)[1].clone()
        };
        let whole = format!("(subpath \"{}\")", canonical_account.display());

        let codex = profile_for("codex");
        assert!(
            !codex.contains(&whole),
            "codex runs in its overlay, never the account dir: {codex}"
        );

        for provider in ["claude", "cursor"] {
            let profile = profile_for(provider);
            assert!(
                !profile.contains(&canonical_account.to_string_lossy().to_string()),
                "{provider}: {profile}"
            );
        }
    }

    /// Every agent's profile hides the host's claude logins on disk, reads
    /// included: the default dir's `.credentials.json`, a relocated dir's, and
    /// every managed claude account dir — after the allow block.
    #[test]
    fn profile_denies_reading_the_hosts_claude_logins() {
        crate::agent::accounts::with_test_root(|accounts| {
            let (td, root, rpc, home) = sandbox_dirs();
            let home = std::fs::canonicalize(&home).unwrap();
            let relocated = std::fs::canonicalize(td.path()).unwrap().join("cfg");
            let profile = build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                Some(&relocated),
                None,
                None,
                false,
                None,
                &[],
                &[],
            )
            .unwrap();
            let deny_at = profile
                .find("(deny file-read* file-write*\n")
                .expect("a read deny block");
            let denied = &profile[deny_at..];
            for literal in [
                home.join(".claude/.credentials.json"),
                relocated.join(".credentials.json"),
            ] {
                assert!(
                    denied.contains(&format!("(literal \"{}\")", literal.display())),
                    "{denied}"
                );
            }
            assert!(
                denied.contains(&format!(
                    "(subpath \"{}\")",
                    accounts.join("claude").display()
                )),
                "{denied}"
            );
            assert!(deny_at > profile.find("(allow file-write*").unwrap());
        });
    }

    /// The kernel half of `profile_denies_reading_the_hosts_claude_logins`:
    /// under the profile a process can read an ordinary file but neither the
    /// default dir's credentials file nor anything in a claude account dir.
    /// Run with:
    ///   cargo test --lib seatbelt_hides_the_hosts_claude_logins -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_hides_the_hosts_claude_logins() {
        crate::agent::accounts::with_test_root(|accounts| {
            let (_td, root, rpc, home) = sandbox_dirs();
            let default_creds = home.join(".claude/.credentials.json");
            let account_creds = accounts.join("claude/work/.credentials.json");
            let account_state = accounts.join("claude/work/.claude.json");
            let ordinary = root.join("notes.txt");
            for file in [&default_creds, &account_creds, &account_state, &ordinary] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "{}").unwrap();
            }
            let profile = build_profile(
                &root,
                &rpc,
                &home,
                &CACHE,
                None,
                None,
                None,
                false,
                None,
                &[],
                &[],
            )
            .unwrap();
            let reads = |file: &Path| {
                std::process::Command::new(SANDBOX_EXEC)
                    .args(profile_args(&profile))
                    .args(["/bin/cat", &file.to_string_lossy()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .expect("sandbox-exec")
                    .success()
            };
            assert!(reads(&ordinary));
            assert!(!reads(&default_creds));
            assert!(!reads(&account_creds));
            assert!(!reads(&account_state));

            // The Keychain too: a throwaway item named like claude's, readable
            // outside the profile, can't be found inside it, and the refusal
            // is immediate (no prompt waiting for an answer).
            let service = format!("Claude Code-credentials-fletchtest{}", std::process::id());
            let user = std::env::var("USER").unwrap();
            crate::keychain::write_password(&service, &user, "{\"probe\":true}").unwrap();
            let finds = |sandboxed: bool| {
                let mut command = if sandboxed {
                    let mut c = std::process::Command::new(SANDBOX_EXEC);
                    c.args(profile_args(&profile)).arg("/usr/bin/security");
                    c
                } else {
                    std::process::Command::new("/usr/bin/security")
                };
                let started = std::time::Instant::now();
                let found = command
                    .args(["find-generic-password", "-s", &service, "-w"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .expect("security")
                    .success();
                (found, started.elapsed())
            };
            let outside = finds(false);
            let inside = finds(true);
            crate::keychain::delete_item(&service).unwrap();
            assert!(outside.0, "the probe item must be readable outside");
            assert!(!inside.0, "the Keychain must be closed to the sandbox");
            assert!(
                inside.1 < std::time::Duration::from_secs(5),
                "{:?}",
                inside.1
            );
        });
    }

    /// HTTPS still works under the Keychain deny (trust evaluation goes
    /// through trustd): the API answers 401 JSON, not a TLS failure. Needs the
    /// network; run with
    ///   cargo test --lib seatbelt_keeps_https_working -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_keeps_https_working_under_the_keychain_deny() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let out = std::process::Command::new(SANDBOX_EXEC)
            .args(profile_args(&profile))
            .args([
                "/usr/bin/curl",
                "-sS",
                "-w",
                "\nHTTP %{http_code}",
                "https://api.anthropic.com/v1/models",
            ])
            .output()
            .expect("sandbox-exec");
        let text = String::from_utf8_lossy(&out.stdout);
        println!("{text}");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(text.ends_with("HTTP 401"), "{text}");
        assert!(text.contains("authentication_error"), "{text}");
    }

    /// codex, signed in by a file login, still runs a turn under the launch
    /// plan a codex agent gets: the Keychain deny, plus the CA bundle that
    /// stands in for the Keychain's roots. Works on a temporary copy of
    /// `~/.codex/auth.json` as the account home; spends one real codex turn.
    /// `FLETCH_LIVE_WITHOUT_KEYCHAIN_DENY=1` runs the control without the
    /// deny, `FLETCH_LIVE_WITHOUT_CA_BUNDLE=1` without the bundle. Run with
    ///   cargo test --lib live_codex_turn_runs_under_the_keychain_deny -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn live_codex_turn_runs_under_the_keychain_deny() {
        let (td, root, rpc, _home) = sandbox_dirs();
        let home = dirs::home_dir().unwrap();
        let codex_home = td.path().join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::copy(home.join(".codex/auth.json"), codex_home.join("auth.json")).unwrap();
        let cwd = root.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let codex = crate::agent::resolve_agent_bin("codex", "codex", "Codex", &home).unwrap();
        let ctx = AgentLaunchCtx {
            agent_id: "live",
            project_id: PROJECT,
            provider: "codex",
            writable_root: &root,
            source_repos: &[],
            rpc_dir: &rpc,
            cwd: &cwd,
            home: &home,
            blackboard: None,
            account_dir: Some(&codex_home),
            oauth_token: None,
            codex_home: Some(&codex_home),
            adopted_read_only: false,
            folder_grants: &[],
        };
        let mut plan = SandboxExecEngine.launch_agent(&ctx, &codex).unwrap();
        if std::env::var_os("FLETCH_LIVE_WITHOUT_KEYCHAIN_DENY").is_some() {
            let LauncherArgs::Prefix(prefix) = &mut plan.launcher_args else {
                panic!("seatbelt plans carry a prefix");
            };
            prefix[1] = prefix[1].replace(KEYCHAIN_MACH_DENY, "");
        }
        if std::env::var_os("FLETCH_LIVE_WITHOUT_CA_BUNDLE").is_some() {
            plan.env.retain(|(k, _)| k != "CODEX_CA_CERTIFICATE");
        }
        // What a real session layers in from the user's env: a bundle they
        // chose themselves, which the plan then leaves alone.
        let user_ca: Vec<(&str, String)> = ["SSL_CERT_FILE", "CODEX_CA_CERTIFICATE"]
            .into_iter()
            .filter_map(|var| std::env::var(var).ok().map(|v| (var, v)))
            .collect();
        println!(
            "CA source: plan={:?} user={:?}",
            plan.env
                .iter()
                .find(|(k, _)| k == "CODEX_CA_CERTIFICATE")
                .map(|(_, v)| v),
            user_ca.iter().map(|(k, _)| *k).collect::<Vec<_>>()
        );
        let log = td.path().join("codex.stderr");
        let stdout = td.path().join("codex.stdout");
        let mut child = std::process::Command::new(&plan.program)
            .args(prefix_of(&plan))
            .args([
                "exec",
                "--skip-git-repo-check",
                "Reply with exactly the word: pong",
            ])
            .current_dir(&cwd)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", std::env::var("PATH").unwrap())
            .env("USER", std::env::var("USER").unwrap())
            .env("CODEX_HOME", &codex_home)
            .envs(user_ca)
            .envs(plan.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(&stdout).unwrap())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("sandbox-exec");
        let started = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > std::time::Duration::from_secs(120) {
                let _ = std::process::Command::new("/usr/bin/pkill")
                    .args(["-f", &codex_home.to_string_lossy()])
                    .status();
                let _ = child.kill();
                let tail: String = std::fs::read_to_string(&log)
                    .unwrap_or_default()
                    .lines()
                    .rev()
                    .take(6)
                    .collect::<Vec<_>>()
                    .join("\n");
                panic!("codex hung for 120 s; last stderr lines (newest first):\n{tail}");
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let status = child.wait().unwrap();
        let text = std::fs::read_to_string(&stdout).unwrap_or_default();
        println!(
            "exit={:?} stdout={:?}",
            status.code(),
            text.trim().lines().last()
        );
        assert!(
            status.success(),
            "{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        assert!(text.to_lowercase().contains("pong"), "{text}");
    }

    #[test]
    fn codex_gets_the_system_bundle_unless_the_user_chose_one() {
        let td = tempfile::tempdir().unwrap();
        let bundle = td.path().join("cert.pem");
        assert_eq!(codex_ca_env(false, &bundle), None, "no bundle on disk");
        std::fs::write(&bundle, "pem").unwrap();
        assert_eq!(
            codex_ca_env(false, &bundle),
            Some((
                "CODEX_CA_CERTIFICATE".to_string(),
                bundle.to_string_lossy().into_owned()
            ))
        );
        assert_eq!(codex_ca_env(true, &bundle), None);
    }

    #[test]
    fn agent_profile_denies_the_keychain_services() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        assert!(profile.contains(KEYCHAIN_MACH_DENY));
        assert!(
            !profile.contains("com.apple.trustd"),
            "TLS trust stays reachable"
        );
    }

    /// The agent profile withholds the user's ssh keys, `gh` login and
    /// ssh-agent socket, after the write allow-list (last match wins); the Run
    /// profile keeps them, since project toolchains may fetch private deps.
    #[test]
    fn agent_profile_denies_the_users_git_credentials() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let home = std::fs::canonicalize(&home).unwrap();
        // The deny follows XDG_CONFIG_HOME / GH_CONFIG_DIR, and CI runners
        // export the former: blank both so the defaults are what is asserted.
        let (profile, block) = crate::bin_resolve::with_login_shell_env(
            &[
                ("XDG_CONFIG_HOME", ""),
                ("GH_CONFIG_DIR", ""),
                ("XDG_CACHE_HOME", ""),
            ],
            || {
                (
                    build_profile(
                        &root,
                        &rpc,
                        &home,
                        &CACHE,
                        None,
                        None,
                        None,
                        false,
                        None,
                        &[],
                        &[],
                    )
                    .unwrap(),
                    deny_host_git_credentials(&home),
                )
            },
        );
        let deny_at = profile.find(&block).expect("the git credentials deny");
        assert!(deny_at > profile.find("(allow file-write*").unwrap());
        for dir in [".ssh", ".config/gh"] {
            let clause = format!("(subpath \"{}/{dir}\")", home.display());
            assert!(block.contains(&clause), "{clause} not in {block}");
        }
        for file in [".git-credentials", ".config/git/credentials"] {
            let clause = format!("(literal \"{}/{file}\")", home.display());
            assert!(block.contains(&clause), "{clause} not in {block}");
        }
        let sockets = socket_deny([
            home.join(".cache/git/credential/socket"),
            home.join(".git-credential-cache/socket"),
        ]);
        assert!(block.contains(&sockets), "{sockets} not in {block}");
        assert!(sockets.starts_with("(deny network-outbound\n"));
        for sock in [
            ".cache/git/credential/socket",
            ".git-credential-cache/socket",
        ] {
            let clause = format!("(literal \"{}/{sock}\")", home.display());
            assert!(sockets.contains(&clause), "{clause} not in {sockets}");
        }
        assert!(block.contains("(deny file-read* file-write*\n"), "{block}");
        assert!(block.contains(SSH_AGENT_NETWORK_DENY));
        assert!(SSH_AGENT_NETWORK_DENY.contains(
            r#"(deny network-outbound (regex #"^/private/tmp/com\.apple\.launchd\.[^/]+/Listeners$"))"#
        ));

        let checkout = root.join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        let run = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
        assert!(!run.contains(&format!("{}/.ssh", home.display())), "{run}");
        assert!(!run.contains("network-outbound"), "{run}");
    }

    /// A `gh` login or git credential store relocated by the login shell's env
    /// is denied where it actually is, not only at the default path.
    #[test]
    fn relocated_gh_and_git_credentials_are_denied_too() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let home = std::fs::canonicalize(&home).unwrap();
        let xdg = home.join("xdg");
        let gh_dir = home.join("gh-elsewhere");
        let xdg_s = xdg.to_string_lossy().into_owned();
        let gh_s = gh_dir.to_string_lossy().into_owned();
        let cache = home.join("xdg-cache");
        let cache_s = cache.to_string_lossy().into_owned();
        let block = crate::bin_resolve::with_login_shell_env(
            &[
                ("XDG_CONFIG_HOME", &xdg_s),
                ("GH_CONFIG_DIR", &gh_s),
                ("XDG_CACHE_HOME", &cache_s),
            ],
            || {
                let _ = build_profile(
                    &root,
                    &rpc,
                    &home,
                    &CACHE,
                    None,
                    None,
                    None,
                    false,
                    None,
                    &[],
                    &[],
                )
                .unwrap();
                deny_host_git_credentials(&home)
            },
        );
        for clause in [
            format!("(subpath \"{xdg_s}/gh\")"),
            format!("(literal \"{xdg_s}/git/credentials\")"),
            format!("(subpath \"{gh_s}\")"),
            format!("(subpath \"{}/.ssh\")", home.display()),
            format!("(literal \"{}/.git-credentials\")", home.display()),
            format!("(literal \"{cache_s}/git/credential/socket\")"),
            format!(
                "(literal \"{}/.git-credential-cache/socket\")",
                home.display()
            ),
            // The defaults stay denied alongside the relocations: an agent can
            // unset the variables, and old files at the defaults still work.
            format!("(subpath \"{}/.config/gh\")", home.display()),
            format!("(literal \"{}/.config/git/credentials\")", home.display()),
            format!(
                "(literal \"{}/.cache/git/credential/socket\")",
                home.display()
            ),
        ] {
            assert!(block.contains(&clause), "{clause} not in {block}");
        }
        // A relative XDG root relocates nothing: the defaults stay denied.
        let block = crate::bin_resolve::with_login_shell_env(
            &[
                ("XDG_CONFIG_HOME", "relative/config"),
                ("GH_CONFIG_DIR", ""),
                ("XDG_CACHE_HOME", "relative/cache"),
            ],
            || deny_host_git_credentials(&home),
        );
        assert!(block.contains(&format!("(subpath \"{}/.config/gh\")", home.display())));
        assert!(block.contains(&format!(
            "(literal \"{}/.cache/git/credential/socket\")",
            home.display()
        )));
    }

    /// An agent's env drops the inherited ssh-agent socket and the ambient
    /// GitHub tokens, and turns off git's credential prompt, whatever the
    /// provider.
    #[test]
    fn agent_launch_drops_the_ssh_agent_and_git_prompt() {
        let (_td, root, rpc, home) = sandbox_dirs();
        for provider in ["claude", "codex"] {
            let ctx = AgentLaunchCtx {
                agent_id: "a1",
                provider,
                project_id: PROJECT,
                writable_root: &root,
                source_repos: &[],
                rpc_dir: &rpc,
                cwd: &root,
                home: &home,
                blackboard: None,
                account_dir: None,
                oauth_token: None,
                codex_home: None,
                adopted_read_only: false,
                folder_grants: &[],
            };
            let plan = SandboxExecEngine
                .launch_agent(&ctx, "/usr/local/bin/agent")
                .unwrap();
            for var in ["SSH_AUTH_SOCK", "GH_TOKEN", "GITHUB_TOKEN"] {
                assert!(plan.env_remove.iter().any(|v| v == var), "{var}");
                assert!(!plan.env.iter().any(|(k, _)| k == var), "{var}");
            }
            assert!(plan
                .env
                .iter()
                .any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v == "0"));
        }
    }

    /// The kernel half of `agent_profile_denies_the_users_git_credentials`
    /// (same caveats as `seatbelt_denies_writing_git_config`): the profile
    /// parses, `~/.ssh` and `~/.config/gh` are unreadable, and a socket at the
    /// launchd ssh-agent path can't be connected to, while a control profile
    /// without the deny can. Run with:
    ///   cargo test --lib seatbelt_hides_the_users_git_credentials -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_hides_the_users_git_credentials() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let key = home.join(".ssh/id_ed25519");
        let gh = home.join(".config/gh/hosts.yml");
        let store = home.join(".git-credentials");
        for file in [&key, &gh, &store] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "secret").unwrap();
        }
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let run = |profile: &str, args: &[&str]| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(profile))
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .expect("sandbox-exec")
                .success()
        };
        assert!(run(&profile, &["/usr/bin/true"]), "the profile must parse");
        assert!(!run(&profile, &["/bin/cat", &key.to_string_lossy()]));
        assert!(!run(&profile, &["/bin/cat", &gh.to_string_lossy()]));
        assert!(!run(&profile, &["/bin/cat", &store.to_string_lossy()]));

        let dir = PathBuf::from(format!(
            "/private/tmp/com.apple.launchd.fletch-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("Listeners");
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        listener.set_nonblocking(true).unwrap();
        let control = "(version 1)\n(allow default)";
        let control_ok = reaches_socket(control, &sock, &listener);
        let denied_ok = reaches_socket(&profile, &sock, &listener);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(control_ok, "the control must reach the socket");
        assert!(!denied_ok, "the agent profile must not reach the ssh-agent");

        // git's credential-cache daemon, at its legacy socket under the home
        // this profile was built for.
        let cache_sock = home.join(".git-credential-cache/socket");
        std::fs::create_dir_all(cache_sock.parent().unwrap()).unwrap();
        let cache_listener = std::os::unix::net::UnixListener::bind(&cache_sock).unwrap();
        cache_listener.set_nonblocking(true).unwrap();
        assert!(reaches_socket(control, &cache_sock, &cache_listener));
        assert!(
            !reaches_socket(&profile, &cache_sock, &cache_listener),
            "the agent profile must not reach git's credential cache"
        );
    }

    /// Whether `nc -U sock` run under `profile` gets as far as connecting,
    /// observed from the listener's side: macOS `nc -z` exits 1 against a unix
    /// socket even when the connect succeeded, so its status says nothing.
    /// Without `-z` nc connects and waits on stdin, so it is killed once the
    /// listener has (or, within the deadline, has not) seen it.
    #[cfg(target_os = "macos")]
    fn reaches_socket(
        profile: &str,
        sock: &Path,
        listener: &std::os::unix::net::UnixListener,
    ) -> bool {
        let mut child = std::process::Command::new(SANDBOX_EXEC)
            .args(profile_args(profile))
            .args(["/usr/bin/nc", "-U", &sock.to_string_lossy()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sandbox-exec");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut connected = false;
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok(_) => {
                    connected = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("accept: {e}"),
            }
            // A denied connect makes nc exit at once; stop waiting on it.
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        connected
    }

    /// A claude launch carries the host-resolved token as
    /// `CLAUDE_CODE_OAUTH_TOKEN` in the plan's env (never argv), and nothing
    /// pointing claude at another config dir.
    #[test]
    fn a_claude_launch_carries_the_host_token_and_no_config_dir() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let token = crate::agent::host_login::claude::AccessToken::for_test("sk-ant-oat-test", 1);
        let ctx = AgentLaunchCtx {
            agent_id: "a1",
            project_id: PROJECT,
            provider: "claude",
            writable_root: &root,
            source_repos: &[],
            rpc_dir: &rpc,
            cwd: &root,
            home: &home,
            blackboard: None,
            account_dir: None,
            oauth_token: Some(&token),
            codex_home: None,
            adopted_read_only: false,
            folder_grants: &[],
        };
        let plan = SandboxExecEngine
            .launch_agent(&ctx, "/usr/local/bin/claude")
            .unwrap();
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "CLAUDE_CODE_OAUTH_TOKEN" && v == "sk-ant-oat-test"));
        assert!(!plan.env.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"));
        assert!(!prefix_of(&plan)
            .iter()
            .any(|a| a.contains("sk-ant-oat-test")));

        let codex = AgentLaunchCtx {
            provider: "codex",
            ..ctx
        };
        let plan = SandboxExecEngine
            .launch_agent(&codex, "/usr/local/bin/codex")
            .unwrap();
        assert!(!plan.env.iter().any(|(k, _)| k == "CLAUDE_CODE_OAUTH_TOKEN"));
    }

    #[test]
    fn credentials_rules_escape_quotes_via_string_literals() {
        // A `"` in the config-dir path must not terminate the SBPL token: raw
        // `#"…"` regex literals have no in-literal quote escaping, so a quoted
        // path would end the literal early and let the path's remainder parse
        // as profile text (policy injection) or fail the profile. The rule is
        // therefore emitted as a *string* argument, where `sbpl_string`
        // escaping applies.
        let rules = claude_credentials_rules(Path::new("/Users/we\"ird/.claude"));
        assert_eq!(rules.len(), 1, "raw == resolved for a nonexistent path");
        let rule = &rules[0];
        assert!(
            !rule.contains("#\""),
            "raw regex literal must not be used: {rule}"
        );
        assert!(
            rule.contains(r#"we\"ird"#),
            "quote in path must be string-escaped: {rule}"
        );
        // The regex escapes ride the string escaping doubled: `\\.` in profile
        // text reads back as `\.` for the regex engine.
        assert!(
            rule.contains(r#"\\.credentials\\.json"#),
            "regex escapes must be double-escaped in the string form: {rule}"
        );
    }

    #[test]
    fn profile_does_not_duplicate_default_config_dir_islands() {
        // CLAUDE_CONFIG_DIR explicitly set to the default ~/.claude must not add
        // second, redundant island entries (the default islands come through the
        // policy list already).
        let (_td, root, rpc, home) = sandbox_dirs();
        let default_claude = std::fs::canonicalize(&home).unwrap().join(".claude");

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            Some(default_claude.as_path()),
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        for island in policy::claude_write_island_dirs(&default_claude) {
            let needle = format!("(subpath \"{}\")", island.display());
            assert_eq!(
                profile.matches(&needle).count(),
                1,
                "default island {} should appear exactly once",
                island.display()
            );
        }
        // The default credential regex likewise appears exactly once.
        for rule in claude_credentials_rules(&default_claude) {
            assert_eq!(
                profile.matches(rule.trim_start()).count(),
                1,
                "default .credentials.json rule should appear exactly once: {rule}"
            );
        }
    }

    #[test]
    fn agent_profile_grants_claude_islands_not_the_config_root() {
        // The security fix (config-poisoning narrowing): the default ~/.claude
        // config-dir ROOT must NOT be granted, only its writable islands and the
        // credential file. `settings.json` (host hooks), `plugins/`, `CLAUDE.md`,
        // etc. must be covered by no grant.
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let claude = canonical_home.join(".claude");
        let h = canonical_home.display();

        // (a) No `(subpath ".../.claude")` root grant.
        assert!(
            !profile.contains(&format!("(subpath \"{}\")", claude.display())),
            "the ~/.claude config-dir root must not be granted"
        );

        // (b) Every island present.
        for island in policy::claude_write_island_dirs(&claude) {
            assert!(
                profile.contains(&format!("(subpath \"{}\")", island.display())),
                "agent profile should grant claude island {}",
                island.display()
            );
        }
        // The credential file's anchored regex rule is present — asserted via
        // the emitter; its exact escaping is covered by
        // `credentials_rules_escape_quotes_via_string_literals`.
        for rule in claude_credentials_rules(&claude) {
            assert!(
                profile.contains(rule.trim_start()),
                "agent profile should grant the credentials rule {rule}"
            );
        }

        // (c) The config-poisoning entries are covered by NO grant. Since (a)
        // holds (no root subpath) and each island is a distinct named subdir,
        // a substring check for these paths suffices.
        for denied in [
            ".claude/settings.json",
            ".claude/settings.local.json",
            ".claude/plugins",
            ".claude/skills",
            ".claude/commands",
            ".claude/agents",
            ".claude/hooks",
            ".claude/CLAUDE.md",
            ".claude/keybindings.json",
        ] {
            assert!(
                !profile.contains(&format!("{h}/{denied}")),
                "config-poisoning path {denied} must not be covered by any grant"
            );
        }
        // (d) The `~/.claude.json` top-level state file literal stays.
        assert!(
            profile.contains(&format!("(literal \"{h}/.claude.json\")")),
            "the ~/.claude.json literal grant must remain"
        );
    }

    #[test]
    fn escapes_quotes_in_paths() {
        assert_eq!(sbpl_string(r#"/path/with"quote"#), r#""/path/with\"quote""#);
    }

    #[test]
    fn agent_profile_denies_app_data_dir_after_allow_block() {
        // The app's own data dir (fletch.db) must be opaque to agents: deny both
        // reads (exfiltration) and writes (forging state). The deny only bites if
        // it comes AFTER the write allow-list, since SBPL is last-match-wins.
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();

        let deny = format!(
            "(deny file-read* file-write* (subpath \"{}/Library/Application Support/{}\"))",
            canonical_home.display(),
            crate::BUNDLE_ID
        );
        assert!(
            profile.contains(&deny),
            "agent profile must deny read+write on its own data dir: missing {deny}"
        );
        let allow_at = profile.find("(allow file-write*").unwrap();
        let deny_at = profile.find(&deny).unwrap();
        assert!(
            deny_at > allow_at,
            "the app-data deny must come after the allow block to override it"
        );
    }

    /// The process-global host data dir the data-dir tests share.
    ///
    /// [`super::super::set_data_dir`] publishes one value for the whole process
    /// (the same mirror idiom as the engine selection), so every test that needs
    /// one has to agree on it rather than race to set its own. Shaped like a real
    /// host's: the database and `remote/host_key` at the top, the checkouts and
    /// mailbox roots one level down under the per-build `dev/` segment. Returns
    /// the symlink-resolved path, which is the form the profile emits.
    fn shared_host_data_dir() -> &'static Path {
        use std::os::unix::fs::PermissionsExt;

        static DIR: std::sync::OnceLock<(tempfile::TempDir, PathBuf)> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let td = tempfile::tempdir().unwrap();
            let dir = td.path().to_path_buf();
            std::fs::create_dir_all(dir.join("remote")).unwrap();
            std::fs::write(dir.join(crate::database::DB_FILENAME), b"sqlite").unwrap();
            std::fs::write(dir.join("remote").join("host_key"), b"private").unwrap();
            let resolved = policy::resolve_existing_prefix(&dir);
            let (root, rpc, _cache) = host_state_roots(&resolved);
            for d in [&root, &rpc] {
                std::fs::create_dir_all(d).unwrap();
            }
            // A stand-in for the portable git dist, at the real layout
            // (`git-dist/<dist tag>/bin/git`) so the acceptance test can actually
            // execute it.
            let bin = portable_git_bin(&resolved);
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            std::fs::write(&bin, "#!/bin/sh\nprintf 'git version 0.0.0-test\\n'\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            crate::sandbox::set_data_dir(dir);
            (td, resolved)
        })
        .1
        .as_path()
    }

    /// Any dist tag will do — the profile grants the whole `git-dist` subtree, so
    /// an upgrade must not need a policy change.
    const TEST_DIST_TAG: &str = "v0.0.0-test";

    /// Where [`shared_host_data_dir`] puts its stand-in portable git.
    fn portable_git_bin(data_dir: &Path) -> PathBuf {
        data_dir
            .join(crate::git_dist::INSTALL_DIR_NAME)
            .join(TEST_DIST_TAG)
            .join("bin")
            .join("git")
    }

    /// The three roots a host derives under its data dir — `fletch-host`'s
    /// `claim_state_roots` pointed at it, plus the engine's per-build segment
    /// ([`crate::build_state_subpath`]) and the agent's own name, or for the
    /// toolchain cache its project's.
    fn host_state_roots(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        (
            data_dir
                .join(crate::build_state_subpath("workspaces"))
                .join("fuji"),
            data_dir
                .join(crate::build_state_subpath("rpc"))
                .join("fuji"),
            data_dir
                .join(crate::build_state_subpath("toolchain-cache"))
                .join(PROJECT),
        )
    }

    /// The host gap: `fletch-host` keeps its database — with the GitHub token in
    /// plaintext, since a service has no unlocked keychain — its Noise host key
    /// and its device store in a data dir no bundle-id rule matches, and the
    /// broad `Application Support` grant left it readable *and* writable to every
    /// agent the host spawns. The profile must deny the dir the engine was
    /// actually configured with, then give back exactly the two roots that hang
    /// off it — in that order, since SBPL is last-match-wins.
    #[test]
    fn agent_profile_denies_the_configured_data_dir_and_reallows_its_state_roots() {
        let data_dir = shared_host_data_dir();
        let (_td, _unused, _unused_rpc, home) = sandbox_dirs();
        let (root, rpc, cache) = host_state_roots(data_dir);

        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &cache,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();

        let deny = format!(
            "(deny file-read* file-write* (subpath \"{}\"))",
            data_dir.display()
        );
        assert!(
            profile.contains(&deny),
            "the profile must deny the engine's configured data dir: missing {deny}"
        );
        // The bundle-id deny stays alongside it: a desktop and a host on one Mac
        // each protect their own state from agents the other spawns.
        assert!(
            profile.contains(&format!(
                "(deny file-read* file-write* (subpath \"{}/Library/Application Support/{}\"))",
                canonical_home.display(),
                crate::BUNDLE_ID
            )),
            "the bundle-id deny must not be traded away for the configured one"
        );

        // After the whole allow block, and after the broad Application Support
        // grant it exists to override.
        let allow_at = profile
            .find("(allow file-write*")
            .expect("write allow block");
        let grant_at = profile
            .find(&format!(
                "(subpath \"{}/Library/Application Support\")",
                canonical_home.display()
            ))
            .expect("broad app support grant");
        let deny_at = profile.find(&deny).unwrap();
        assert!(
            deny_at > allow_at && deny_at > grant_at,
            "the data-dir deny must follow the grants it overrides"
        );

        // …and the re-allows follow the deny, or the agent loses its own
        // checkout, its own mailbox and its project's toolchain cache.
        let mut reallow_at = Vec::new();
        for given_back in [&root, &rpc, &cache] {
            let allow = format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                given_back.display()
            );
            let at = profile
                .find(&allow)
                .unwrap_or_else(|| panic!("missing re-allow: {allow}\n{profile}"));
            assert!(at > deny_at, "the re-allow must follow the deny: {allow}");
            reallow_at.push(at);
        }
        // Fletch's portable git is given back too, but **read-only**: a host with
        // no usable system git puts it on the agent's own PATH, so a blanket
        // read-deny would leave those agents with no git at all — while a write
        // grant would let an agent rewrite a binary the host then runs
        // unsandboxed.
        let git_dist = data_dir.join(crate::git_dist::INSTALL_DIR_NAME);
        let git_allow = format!("(allow file-read* (subpath \"{}\"))", git_dist.display());
        let git_at = profile
            .find(&git_allow)
            .unwrap_or_else(|| panic!("missing portable-git read allow: {git_allow}\n{profile}"));
        assert!(
            git_at > deny_at,
            "the portable-git read allow must follow the deny to take effect"
        );
        assert!(
            !profile.contains(&format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                git_dist.display()
            )),
            "portable git must not be writable: the host executes those binaries"
        );
        reallow_at.push(git_at);

        // Nothing else under the data dir is handed back: the database, the
        // `remote/` dir and the admin socket are covered by the deny alone.
        for opaque in [
            data_dir.join(crate::database::DB_FILENAME),
            data_dir.join("remote"),
            data_dir.join("host.sock"),
        ] {
            assert!(
                !profile.contains(&format!("(subpath \"{}\")", opaque.display()))
                    && !profile.contains(&format!("(literal \"{}\")", opaque.display())),
                "{} must be covered by the deny only",
                opaque.display()
            );
        }
        // Invariant 3 still wins inside the re-allowed checkout: the re-allows are
        // positioned before the git-exec-config deny, not after it.
        let git_deny_at = profile.find(r"/\.git/(config").expect("git config deny");
        assert!(
            reallow_at.iter().all(|at| *at < git_deny_at),
            "a checkout re-allow after invariant 3's deny would take .git/config back out of it"
        );
    }

    /// The desktop case, on the pure core so it needs no process-global: its data
    /// dir *is* the bundle dir (release) or its `dev` subdir (debug), which
    /// `deny_app_data_dir` already covers — so no second deny and no state-root
    /// re-allow. What IS emitted is the read-only portable-git exception, against
    /// the configured dir (so a debug build's `dev/git-dist` is found too): the
    /// desktop installs git-dist at the same place a host does, and without the
    /// exception a fresh Mac with no CLT has agents whose `git` is the Xcode shim.
    #[test]
    fn a_data_dir_under_the_bundle_dir_reallows_only_portable_git() {
        let home_s = "/Users/agent";
        let bundle = format!("{home_s}/Library/Application Support/{}", crate::BUNDLE_ID);
        let root = PathBuf::from("/Users/agent/.fletch/workspaces/fuji");
        for same in [PathBuf::from(&bundle), PathBuf::from(&bundle).join("dev")] {
            let rules = engine_data_dir_rules(&same, home_s, &[root.as_path()]);
            let git = format!(
                "(allow file-read* (subpath \"{}/{}\"))",
                same.display(),
                crate::git_dist::INSTALL_DIR_NAME
            );
            assert!(rules.contains(&git), "missing {git} in:\n{rules}");
            assert!(
                !rules.contains("(deny "),
                "{} is already denied by the bundle-id rule; no second deny:\n{rules}",
                same.display()
            );
            assert!(
                !rules.contains("file-write*"),
                "the desktop block must grant no writes at all:\n{rules}"
            );
            assert!(
                !rules.contains(&root.display().to_string()),
                "desktop state roots live under ~/.fletch, not the data dir:\n{rules}"
            );
        }
        // A host's dir, by contrast, is denied and its root given back — in that
        // order — along with the read-only portable-git exception.
        let rules = engine_data_dir_rules(
            Path::new("/srv/fletch-host"),
            home_s,
            &[Path::new("/srv/fletch-host/workspaces/fuji")],
        );
        let deny = "(deny file-read* file-write* (subpath \"/srv/fletch-host\"))";
        let allow = "(allow file-read* file-write* (subpath \"/srv/fletch-host/workspaces/fuji\"))";
        let git = "(allow file-read* (subpath \"/srv/fletch-host/git-dist\"))";
        for rule in [deny, allow, git] {
            assert!(rules.contains(rule), "missing {rule} in:\n{rules}");
        }
        let deny_at = rules.find(deny).unwrap();
        assert!(deny_at < rules.find(allow).unwrap());
        assert!(deny_at < rules.find(git).unwrap());
        // The leaf comes from `git_dist`, so a rename there cannot silently leave
        // this rule pointing at a directory nothing installs into.
        assert_eq!(crate::git_dist::INSTALL_DIR_NAME, "git-dist");
    }

    /// The Run profile carries the same carve-out (it already carried the
    /// bundle-id one), giving back only the checkout it runs in and its
    /// project's toolchain cache — a Run process has no mailbox.
    #[test]
    fn run_profile_denies_the_configured_data_dir_and_reallows_the_checkout() {
        let data_dir = shared_host_data_dir();
        let (_td, _unused, _unused_rpc, home) = sandbox_dirs();
        let (checkout, _rpc, cache) = host_state_roots(data_dir);

        let profile = build_run_profile(&checkout, &home, &cache, &[]).unwrap();
        let deny = format!(
            "(deny file-read* file-write* (subpath \"{}\"))",
            data_dir.display()
        );
        assert!(profile.contains(&deny), "missing {deny}");
        for given_back in [&checkout, &cache] {
            let allow = format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                given_back.display()
            );
            assert!(profile.contains(&allow), "missing {allow}");
            assert!(profile.find(&deny).unwrap() < profile.find(&allow).unwrap());
        }
    }

    /// Manual/local acceptance check (macOS-only, `#[ignore]`d so it stays off
    /// the Linux CI path — and it cannot run inside Fletch's own sandbox, where a
    /// nested `sandbox_apply` is refused). The text tests above prove the profile
    /// *text*; only this proves the kernel enforces it: a host's database and
    /// Noise key are unreadable while the agent's own checkout and mailbox, which
    /// live under that very directory, stay writable. Run with:
    ///   cargo test --lib seatbelt_denies_the_configured_data_dir -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_denies_the_configured_data_dir() {
        let data_dir = shared_host_data_dir();
        let (_td, _unused, _unused_rpc, home) = sandbox_dirs();
        let (root, rpc, cache) = host_state_roots(data_dir);
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &cache,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();

        // `sh -c <script>` under the profile: exit 0 means the kernel allowed it.
        let allowed = |script: String| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(&profile))
                .args(["/bin/sh", "-c", &script])
                .status()
                .expect("sandbox-exec")
                .success()
        };
        let read = |p: &Path| allowed(format!("cat {} > /dev/null", p.display()));
        let write = |p: &Path| allowed(format!("printf x > {}", p.display()));

        // The host's own state is opaque: no exfiltration of the GitHub token in
        // the database, no reading the Noise identity, no forging a pairing.
        let db = data_dir.join(crate::database::DB_FILENAME);
        assert!(db.is_file(), "the fixture database must exist to matter");
        for secret in [&db, &data_dir.join("remote").join("host_key")] {
            assert!(!read(secret), "{} was readable", secret.display());
        }
        assert!(
            !write(&data_dir.join("remote").join("devices.json")),
            "the device store was writable"
        );

        // Fletch's portable git stays *executable*: on a host with no usable
        // system git this is the `git` on the agent's own PATH, and a blanket
        // read-deny would leave the agent unable to run git at all.
        let portable_git = portable_git_bin(data_dir);
        assert!(
            allowed(format!("{} --version > /dev/null", portable_git.display())),
            "the portable git must stay executable — an agent on a host without \
             system git has no other one"
        );
        // Executable by absolute path is not enough: `process-exec` is allowed
        // even where reads are denied, but a shell's PATH search `stat`s each
        // candidate and skips one it cannot see. This is exactly how the desktop
        // regressed — `git` silently fell through to the Xcode CLT shim — so
        // check resolution the way the agent's shell does it.
        let bin_dir = portable_git.parent().unwrap();
        assert!(
            allowed(format!(
                "test \"$(PATH={}:/usr/bin:/bin command -v git)\" = {}",
                bin_dir.display(),
                portable_git.display()
            )),
            "PATH lookup must find the portable git — read access is needed for stat"
        );
        // …but read-only. An agent that could rewrite one of these binaries would
        // own the host, which runs the same ones unsandboxed.
        assert!(
            !write(&portable_git),
            "the portable git binary was writable"
        );
        assert!(
            !write(&portable_git.with_file_name("git-upload-pack")),
            "a new binary could be dropped beside the portable git"
        );

        // …while the two roots the host hangs off the same directory stay
        // writable — without the re-allows the agent could not write the checkout
        // it was spawned for, nor answer an RPC request.
        assert!(
            write(&root.join("src.rs")),
            "the agent's checkout must stay writable — the re-allow is missing"
        );
        assert!(
            write(&rpc.join("replies.json")),
            "the agent's mailbox must stay writable — the re-allow is missing"
        );
        // Given back precisely, not wholesale: the roots' shared parent is not.
        assert!(!write(&root.parent().unwrap().join("stray")));
    }

    #[test]
    fn agent_profile_does_not_reallow_dev_data_dir() {
        // Agents never legitimately touch any Fletch data dir — no `dev`
        // exception (that carve-out is Run-profile-only). The one thing an agent
        // profile may name under `dev` is the read-only portable-git exception,
        // so the check is on the write grant, not the bare path.
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let dev = format!(
            "(allow file-read* file-write* (subpath \"{}/Library/Application Support/{}/dev\"))",
            canonical_home.display(),
            crate::BUNDLE_ID
        );
        assert!(
            !profile.contains(&dev),
            "agent profile must not re-allow the dev data subdir"
        );
    }

    /// Invariant 4: the agent profile carves macOS's known launch-time auto-exec
    /// surfaces (iTerm2 AutoLaunch, VS Code / Cursor per-user config) back out of
    /// the broad `~/Library/Application Support` grant — while KEEPING that grant,
    /// which agents/toolchains/frameworks legitimately write per-app state to.
    #[test]
    fn agent_profile_denies_appsupport_auto_exec_but_keeps_the_grant() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let app_support = format!("{}/Library/Application Support", canonical_home.display());

        // The broad grant stays — narrowing it wholesale would break legitimate
        // per-app state/cache writes. Its exact subpath line, closing `")` and
        // all, so a deeper deny path (`.../Application Support/iTerm2…`) can't
        // false-match it.
        let grant = format!("(subpath \"{app_support}\")");
        assert!(
            profile.contains(&grant),
            "the broad Application Support grant must stay: missing {grant}"
        );

        let allow_at = profile
            .find("(allow file-write*")
            .expect("write allow block");
        let grant_at = profile.find(&grant).expect("app support grant");

        // Every enumerated auto-exec surface is denied AFTER both the allow block
        // and the broad grant, so SBPL's last-match-wins actually overrides it.
        for dir in policy::APP_SUPPORT_EXEC_DIRS {
            let deny = format!("(subpath \"{app_support}/{dir}\")");
            assert!(
                profile.contains(&deny),
                "missing auto-exec dir deny: {deny}"
            );
            let deny_at = profile.find(&deny).unwrap();
            assert!(
                deny_at > allow_at && deny_at > grant_at,
                "{deny} must come after the grant to override it"
            );
        }
        for file in policy::APP_SUPPORT_EXEC_FILES {
            let deny = format!("(literal \"{app_support}/{file}\")");
            assert!(
                profile.contains(&deny),
                "missing auto-exec file deny: {deny}"
            );
            let deny_at = profile.find(&deny).unwrap();
            assert!(
                deny_at > allow_at && deny_at > grant_at,
                "{deny} must come after the grant to override it"
            );
        }
        // Spot-check two named surfaces, so a silent constant edit that drops one
        // still trips an explicit regression here.
        assert!(profile.contains(&format!(
            "(literal \"{app_support}/Code/User/settings.json\")"
        )));
        assert!(profile.contains(&format!(
            "(subpath \"{app_support}/iTerm2/Scripts/AutoLaunch\")"
        )));
    }

    /// Invariant 4 is agent-only. The Run profile grants the same broad
    /// `~/Library/Application Support` (via the shared scratch dirs) but carries
    /// NO auto-exec carve-out — mirroring invariant 3's Run-vs-agent asymmetry:
    /// Run runs real project toolchains under the documented weaker boundary.
    #[test]
    fn run_profile_grants_app_support_without_the_auto_exec_deny() {
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("repo-checkout");
        let home = td.path().join("home");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let app_support = format!("{}/Library/Application Support", canonical_home.display());

        assert!(
            profile.contains(&format!("(subpath \"{app_support}\")")),
            "run profile should still grant the broad Application Support dir"
        );
        assert!(
            !profile.contains(";; Invariant 4:"),
            "the invariant-4 auto-exec deny is agent-only and must not appear in the Run profile"
        );
        for file in policy::APP_SUPPORT_EXEC_FILES {
            assert!(
                !profile.contains(&format!("(literal \"{app_support}/{file}\")")),
                "run profile must not carry the auto-exec file deny for {file}"
            );
        }
        for dir in policy::APP_SUPPORT_EXEC_DIRS {
            assert!(
                !profile.contains(&format!("{app_support}/{dir}")),
                "run profile must not carry the auto-exec dir deny for {dir}"
            );
        }
    }

    /// Manual/local acceptance check (macOS-only, `#[ignore]`d — off the Linux CI
    /// path, and it can't run nested inside Fletch's own sandbox). The text tests
    /// above prove the profile *text*; only this proves the kernel enforces
    /// invariant 4: the broad Application Support dir stays writable, but the
    /// enumerated auto-exec surfaces don't. Run with:
    ///   cargo test --lib seatbelt_denies_appsupport_auto_exec -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn seatbelt_denies_appsupport_auto_exec() {
        let td = tempfile::tempdir().unwrap();
        let (root, rpc, home) = (
            td.path().join("agent-parent"),
            td.path().join("rpc"),
            td.path().join("home"),
        );
        for d in [&root, &rpc, &home] {
            std::fs::create_dir_all(d).unwrap();
        }
        let profile = build_profile(
            &root,
            &rpc,
            &home,
            &CACHE,
            None,
            None,
            None,
            false,
            None,
            &[],
            &[],
        )
        .unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let app_support = canonical_home.join("Library/Application Support");

        // `sh -c 'printf x > <path>'` under the profile: exit 0 means the write
        // landed, non-zero means the sandbox refused it. Parents are created
        // host-side (outside the sandbox) so the test probes the *policy*, not a
        // missing directory. The path MUST be single-quoted: every probe here is
        // under `Library/Application Support`, and unquoted the shell split the
        // redirect at the space, wrote `<home>/Library/Application` (allowed),
        // and reported every surface writable — the test was vacuous.
        let write_allowed = |path: &std::path::Path| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::process::Command::new(SANDBOX_EXEC)
                .args(profile_args(&profile))
                .args(["/bin/sh", "-c", &format!("printf x > '{}'", path.display())])
                .status()
                .expect("sandbox-exec")
                .success()
        };

        // A legitimate per-app state file stays writable — the grant is intact,
        // not blanket-denied.
        assert!(
            write_allowed(&app_support.join("SomeApp/state.json")),
            "ordinary per-app state must stay writable — the grant, not just the deny, must hold"
        );
        // The enumerated auto-exec surfaces are refused.
        for file in policy::APP_SUPPORT_EXEC_FILES {
            assert!(
                !write_allowed(&app_support.join(file)),
                "{file} was writable",
            );
        }
        for dir in policy::APP_SUPPORT_EXEC_DIRS {
            assert!(
                !write_allowed(&app_support.join(dir).join("evil.py")),
                "the {dir} auto-exec subtree was writable",
            );
        }
    }

    #[test]
    fn run_profile_denies_app_data_but_reallows_dev_subdir() {
        // The Run profile carries the same app-data deny, but re-allows the `dev`
        // subtree AFTER it (last-match-wins) so a nested dev Fletch can open its
        // own database.
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("repo-checkout");
        let home = td.path().join("home");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();

        let deny = format!(
            "(deny file-read* file-write* (subpath \"{}/Library/Application Support/{}\"))",
            canonical_home.display(),
            crate::BUNDLE_ID
        );
        let dev_allow = format!(
            "(allow file-read* file-write* (subpath \"{}/Library/Application Support/{}/dev\"))",
            canonical_home.display(),
            crate::BUNDLE_ID
        );
        assert!(
            profile.contains(&deny),
            "run profile must deny the app data dir"
        );
        assert!(
            profile.contains(&dev_allow),
            "run profile must re-allow the dev subdir: missing {dev_allow}"
        );
        let deny_at = profile.find(&deny).unwrap();
        let dev_at = profile.find(&dev_allow).unwrap();
        assert!(
            dev_at > deny_at,
            "the dev re-allow must come after the deny to take effect"
        );
    }

    #[test]
    fn run_profile_confines_writes_to_checkout_and_toolchains() {
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("repo-checkout");
        let home = td.path().join("home");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
        let canonical_checkout = std::fs::canonicalize(&checkout).unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();

        // Same deny-by-default posture as the agent profile.
        assert!(profile.contains("(allow default)"));
        assert!(profile.contains("(deny file-write*)"));
        // The run command writes freely inside its checkout.
        assert!(profile.contains(&format!("\"{}\"", canonical_checkout.display())));
        // Toolchain dirs the default detected commands need (cargo/go/pnpm/bundler),
        // plus the whole `~/.config` and `~/.local` the agent profile withholds —
        // Run keeps the looser grant so arbitrary build steps succeed.
        for dir in [
            ".cargo",
            "go",
            "Library/pnpm",
            ".bundle",
            ".rustup",
            ".bun",
            ".config",
            ".local",
        ] {
            let expected = format!("(subpath \"{}/{dir}\")", canonical_home.display());
            assert!(
                profile.contains(&expected),
                "run profile should grant {dir}: missing {expected}"
            );
        }
    }

    #[test]
    fn run_profile_omits_agent_only_state_dirs() {
        // A Run process neither speaks RPC nor persists agent transcripts, so
        // the agent-CLI state dirs must not be on its write allow-list.
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("repo-checkout");
        let home = td.path().join("home");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let profile = build_run_profile(&checkout, &home, &CACHE, &[]).unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        for dir in [".claude", ".codex", ".cursor", ".gemini", ".pi"] {
            let unexpected = format!("(subpath \"{}/{dir}\")", canonical_home.display());
            assert!(
                !profile.contains(&unexpected),
                "run profile should not grant agent state dir {dir}"
            );
        }
    }

    #[test]
    fn nested_rpc_root_is_temp_scoped_and_keyed_by_worktree() {
        let a = nested_rpc_root(Path::new("/Users/x/.fletch/worktrees/taklamakan/repo"));
        let b = nested_rpc_root(Path::new("/Users/x/.fletch/worktrees/rhone/repo"));

        // Under the system temp root, which the Run profile grants — so a nested
        // Fletch can actually create its mailboxes there.
        let tmp = std::env::temp_dir().join("fletch-rpc");
        assert!(a.starts_with(&tmp) && b.starts_with(&tmp));
        // Distinct worktrees never share a root (no agent-id collisions), and
        // the key carries no path separators.
        assert_ne!(a, b);
        let key = a.file_name().unwrap().to_string_lossy();
        assert!(!key.contains('/') && !key.contains('.'));

        // Paths differing only in non-alphanumeric chars must not collide — a
        // char-sanitized key would map both to the same root.
        let c = nested_rpc_root(Path::new("/Users/alice/projects/my-app"));
        let d = nested_rpc_root(Path::new("/Users/alice/projects/my.app"));
        assert_ne!(c, d);
    }

    #[test]
    fn cleanup_removes_only_dead_instance_roots() {
        let td = tempfile::tempdir().unwrap();
        let base = td.path();
        let live = std::process::id().to_string();
        let dead = i32::MAX.to_string(); // out of pid range → never alive
        for pid in [&live, &dead] {
            std::fs::create_dir_all(base.join(pid).join("agent")).unwrap();
        }
        // A non-numeric entry isn't ours to reason about — leave it alone.
        std::fs::create_dir_all(base.join("scratch")).unwrap();

        cleanup_nested_state_roots_in(base);

        assert!(base.join(&live).exists(), "live instance root kept");
        assert!(!base.join(&dead).exists(), "dead instance root removed");
        assert!(base.join("scratch").exists(), "non-pid entry left alone");
    }

    #[test]
    fn nested_checkouts_root_is_temp_scoped_and_distinct_from_rpc() {
        let wt = Path::new("/Users/x/.fletch/worktrees/rhone/repo");
        let root = nested_checkouts_root(wt);
        // Under the system temp root the Run profile grants, so a nested Fletch
        // can create its checkouts there.
        assert!(root.starts_with(std::env::temp_dir().join("fletch-worktrees")));
        // Same checkout key, different kind → different root (rpc vs worktrees
        // never share a dir).
        assert_ne!(root, nested_rpc_root(wt));
    }

    #[test]
    fn run_profile_grants_extra_writable_common_dir() {
        let td = tempfile::tempdir().unwrap();
        let checkout = td.path().join("repo-checkout");
        let home = td.path().join("home");
        let common = td.path().join("source-repo/.git");
        for p in [&checkout, &home, &common] {
            std::fs::create_dir_all(p).unwrap();
        }
        let canonical_common = std::fs::canonicalize(&common).unwrap();

        let profile = build_run_profile(
            &checkout,
            &home,
            &CACHE,
            std::slice::from_ref(&canonical_common),
        )
        .unwrap();
        assert!(
            profile.contains(&format!("(subpath \"{}\")", canonical_common.display())),
            "run profile should grant the target's git common dir"
        );
    }

    /// The profile must reach `sandbox-exec` through argv (`-p`), never a file
    /// (`-f`). A file would have to live somewhere, and every temp location we
    /// could write it to is a subpath these profiles grant confined processes
    /// write access to — so an already-running agent could overwrite the next
    /// agent's profile between our write and `sandbox-exec`'s read.
    #[test]
    fn profile_travels_in_argv_never_a_file() {
        let text = "(version 1)\n(allow default)\n;; comment\n(deny file-write*)";
        let args = profile_args(text);
        assert_eq!(
            args[0], "-p",
            "the profile must be passed inline, not as -f"
        );
        assert_eq!(args[1], text, "argv must carry the profile text verbatim");
    }

    /// End-to-end on the real launch path: the plan `sandbox-exec` is invoked
    /// with must embed the policy text itself and must not name any file the
    /// policy leaves writable. Guards against a regression to `-f <tempfile>`,
    /// whose `std::env::temp_dir()` home is granted by `(subpath
    /// "/private/var/folders")`.
    #[test]
    fn agent_launch_plan_passes_policy_inline_and_references_no_writable_file() {
        let (_td, root, rpc, home) = sandbox_dirs();
        let ctx = AgentLaunchCtx {
            agent_id: "a1",
            project_id: PROJECT,
            provider: "claude",
            writable_root: &root,
            // No source repo in a privacy-guarded folder to read back.
            source_repos: &[],
            rpc_dir: &rpc,
            cwd: &root,
            home: &home,
            blackboard: None,
            account_dir: None,
            oauth_token: None,
            codex_home: None,
            adopted_read_only: false,
            folder_grants: &[],
        };
        let plan = SandboxExecEngine
            .launch_agent(&ctx, "/usr/local/bin/claude")
            .unwrap();

        assert_eq!(plan.program, PathBuf::from(SANDBOX_EXEC));
        let prefix = prefix_of(&plan);
        assert_eq!(prefix[0], "-p");
        assert!(
            prefix[1].contains("(deny file-write*)"),
            "argv must carry the policy itself, got: {}",
            prefix[1]
        );
        assert_eq!(prefix[2], "/usr/local/bin/claude");
        assert_eq!(prefix.len(), 3);

        // No argument may *be* a path under a tree the policy makes writable —
        // that is precisely the file an agent could swap out. (The policy text
        // mentions those trees as grants, but never starts with one.)
        assert!(
            !prefix.iter().any(|a| a == "-f"),
            "a file-backed profile is exactly the race this avoids"
        );
        for writable in ["/private/var/folders", "/private/tmp", "/private/var/tmp"] {
            assert!(
                !prefix.iter().any(|a| a.starts_with(writable)),
                "no argv element may be a path under the agent-writable {writable}"
            );
        }
    }
}
