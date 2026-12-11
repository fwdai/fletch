use std::io;
use std::path::{Path, PathBuf};

use fletch_box::disks;
use serde::{Deserialize, Serialize};

use super::request::Request;
use super::{made_without, read_json, shares_blocks, STORE};
use crate::project_file::SeedSettings;

pub(super) const SEED: &str = "seed";
pub(super) const CANDIDATE_PREFIX: &str = "candidate-";
pub(super) const MADE: &str = "made.json";

/// The rules a seed is made by now, beyond the paths it is made without: a
/// Cargo build directory's incremental state is not kept (1). A change to
/// what a seed keeps that no path in [`Made::without`] records takes the next
/// number, so every seed made before it is removed.
pub(super) const RULES: u32 = 1;

/// How a seed was made, kept beside what it holds.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Made {
    /// The [`RULES`] it was made by; 0 for a seed made before they were
    /// recorded.
    #[serde(default)]
    pub(super) rules: u32,
    /// The paths it holds nothing at: what no seed kept then, and what the
    /// project excluded.
    pub(super) without: Vec<String>,
    /// The request it answers; none for a project's first seed.
    pub(super) for_request: Option<Request>,
}

/// The store of `project_id` among those under `stores_dir`, one directory
/// per project id. `None` for an id that cannot name a directory.
pub fn store_of(stores_dir: &Path, project_id: &str) -> Option<PathBuf> {
    crate::sandbox::toolchain_cache::project_root_in(stores_dir, project_id).ok()
}

/// Starts a workspace of `project_id` from the project's seed in `store`,
/// while its settings allow a workspace to start from one and the engine
/// can (`usable`): `start` is given the seed, under the store's lock, and
/// answers whether it started from it.
pub fn start_from(
    store: &Path,
    project_id: &str,
    usable: impl FnOnce(&Path) -> bool,
    start: impl FnOnce(&Path) -> bool,
) -> bool {
    if !shares_blocks() {
        return false;
    }
    let Some(settings) = crate::project_file::seed_settings(project_id) else {
        return false;
    };
    let _store = STORE.lock();
    seed_in_force(store, &settings, usable).is_some() && start(&store.join(SEED))
}

/// How the project's seed in `store` was made, while `settings` allow a
/// workspace to start from it and the engine can (`usable`): seeds are on,
/// it was made by the rules of now ([`RULES`]), and without every path that
/// no seed keeps now or that they exclude. A seed either refuses is removed.
/// The caller holds [`STORE`].
pub(super) fn seed_in_force(
    store: &Path,
    settings: &SeedSettings,
    usable: impl FnOnce(&Path) -> bool,
) -> Option<Made> {
    let seed = store.join(SEED);
    if !seed.exists() {
        return None;
    }
    let made: Made = read_json(&seed.join(MADE));
    let allowed = settings.enabled
        && made.rules == RULES
        && made_without(settings)
            .iter()
            .all(|path| made.without.contains(path));
    if allowed && usable(&seed) {
        return Some(made);
    }
    if let Err(e) = std::fs::remove_dir_all(&seed) {
        tracing::warn!(seed = %seed.display(), error = %e, "could not remove a seed that may no longer be used");
    }
    None
}

/// Makes `candidate` the project's seed in `store`, with how it was `made`
/// beside what it holds, once `publishing` has run. The seed there was is
/// exchanged for it in one step, so the project is never without one.
pub(super) fn publish(
    store: &Path,
    candidate: &Path,
    made: &Made,
    publishing: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let _store = STORE.lock();
    publishing()?;
    std::fs::write(candidate.join(MADE), serde_json::to_vec(made)?)?;
    let seed = store.join(SEED);
    if !seed.exists() {
        return std::fs::rename(candidate, seed);
    }
    disks::exchange(candidate, &seed)?;
    let previous_seed = candidate;
    let _ = std::fs::remove_dir_all(previous_seed);
    Ok(())
}

/// Records beside what `seed` holds that it was made as a seed is now, of a
/// project that excludes nothing.
#[cfg(all(test, target_os = "macos"))]
pub fn record_made_now(seed: &Path) {
    let made = Made {
        rules: RULES,
        without: made_without(&SeedSettings::default()),
        for_request: None,
    };
    std::fs::write(seed.join(MADE), serde_json::to_vec(&made).unwrap()).unwrap();
}

/// Removes the candidates an earlier run of the app left in the stores under
/// `stores_dir`, one per project: a candidate lives only as long as the task
/// that settles it.
pub fn remove_abandoned_candidates(stores_dir: &Path) {
    let projects = std::fs::read_dir(stores_dir).ok();
    let entries = projects
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|project| std::fs::read_dir(project.path()).ok())
        .flatten()
        .flatten();
    for entry in entries {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(CANDIDATE_PREFIX)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
