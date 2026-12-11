//! Settings › Storage: what the workspaces and the per-project stores take on
//! this machine's disk, measured one at a time since a large one takes
//! seconds ([`crate::disk_usage`]).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::disk_usage::{self, Held, Volume};
use crate::error::{Error, Result};
use crate::supervisor::Supervisor;

/// What a [`StorageItem`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    /// A workspace's checkouts, and its box when it runs in one.
    Workspace,
    /// What a project's workspaces share: the seed new ones start from and
    /// the package downloads.
    Project,
}

/// Something of Fletch's on this machine's disk that
/// [`measure_storage_impl`] measures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageItem {
    pub kind: StorageKind,
    /// An agent id or a project id.
    pub id: String,
    pub name: String,
    pub project_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageOverview {
    /// The volume the workspaces are on; `None` when it cannot be read.
    pub volume: Option<Volume>,
    pub items: Vec<StorageItem>,
}

/// The volume and what there is to measure on it: every workspace that is not
/// archived, and every project.
pub fn storage_overview_impl(supervisor: &Supervisor) -> StorageOverview {
    let root = crate::workspace::checkouts_root().ok();
    // The root is made with the first workspace; the volume is its parent's
    // until then.
    let volume = root
        .iter()
        .flat_map(|root| root.ancestors())
        .find_map(|dir| disk_usage::volume(dir).ok());
    StorageOverview {
        volume,
        items: items(supervisor),
    }
}

fn items(supervisor: &Supervisor) -> Vec<StorageItem> {
    let Some(workspace) = supervisor.current_workspace() else {
        return Vec::new();
    };
    let workspaces = workspace
        .agents
        .iter()
        .filter(|agent| agent.archive.is_none())
        .map(|agent| StorageItem {
            kind: StorageKind::Workspace,
            id: agent.id.clone(),
            name: agent.name.clone(),
            project_id: agent.project_id.clone(),
        });
    let mut projects: Vec<StorageItem> = Vec::new();
    for project in &workspace.projects {
        if projects.iter().all(|seen| seen.id != project.project_id) {
            projects.push(StorageItem {
                kind: StorageKind::Project,
                id: project.project_id.clone(),
                name: project.name.clone(),
                project_id: project.project_id.clone(),
            });
        }
    }
    workspaces.chain(projects).collect()
}

/// What one item of [`storage_overview_impl`] takes. Only an item it lists
/// is measured, so no id from a client names a path.
pub async fn measure_storage_impl(
    supervisor: &Supervisor,
    kind: StorageKind,
    id: String,
) -> Result<Held> {
    let listed = items(supervisor)
        .iter()
        .any(|item| item.kind == kind && item.id == id);
    if !listed {
        return Err(Error::Other(format!("nothing to measure for {id:?}")));
    }
    let dirs = dirs_of(kind, &id)?;
    tokio::task::spawn_blocking(move || {
        let mut held = Held::default();
        for dir in dirs {
            held += disk_usage::held(&dir)?;
        }
        Ok(held)
    })
    .await
    .map_err(|e| Error::Other(format!("measuring storage: {e}")))?
}

/// Where an item's files are on this machine.
fn dirs_of(kind: StorageKind, id: &str) -> Result<Vec<PathBuf>> {
    match kind {
        StorageKind::Workspace => Ok(vec![
            crate::workspace::agent_parent_dir(id)?,
            crate::sandbox::boxes::box_dir(id)?,
        ]),
        StorageKind::Project => {
            let home = dirs::home_dir()
                .ok_or_else(|| Error::Other("HOME directory not available".into()))?;
            crate::sandbox::project_stores(&home, id)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::workspace::WorkspaceManager;

    /// A supervisor over a fresh database holding one project and no agent.
    fn supervisor_with_project(id: &str) -> (tempfile::TempDir, Supervisor) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::database::init(dir.path()).unwrap();
        {
            let conn = db.lock();
            let now = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, 'swifty', ?2)",
                rusqlite::params![id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO repos (id, project_id, path, created_at) VALUES ('r1', ?1, '/r', ?2)",
                rusqlite::params![id, now],
            )
            .unwrap();
        }
        (dir, Supervisor::new(Arc::new(WorkspaceManager::new(db))))
    }

    #[tokio::test]
    async fn only_what_the_overview_lists_is_measured() {
        let project_id = uuid::Uuid::new_v4().to_string();
        let (_dir, supervisor) = supervisor_with_project(&project_id);

        let overview = storage_overview_impl(&supervisor);
        assert_eq!(
            overview.items,
            [StorageItem {
                kind: StorageKind::Project,
                id: project_id.clone(),
                name: "swifty".into(),
                project_id: project_id.clone(),
            }]
        );
        assert!(overview.volume.is_some());

        let measure = |kind, id: &str| measure_storage_impl(&supervisor, kind, id.to_string());
        assert_eq!(
            measure(StorageKind::Project, &project_id).await.unwrap(),
            Held::default(),
            "a project with no store yet holds nothing"
        );
        assert!(measure(StorageKind::Workspace, &project_id).await.is_err());
        assert!(measure(StorageKind::Workspace, "..").await.is_err());
        assert!(measure(StorageKind::Project, "../workspaces")
            .await
            .is_err());
    }
}
