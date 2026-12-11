//! Settings › Storage: what Fletch keeps on this Mac's disk.

use std::sync::Arc;

use fletch_core::commands::{StorageKind, StorageOverview};
use fletch_core::disk_usage::Held;
use tauri::State;

use crate::error::Result;
use crate::supervisor::Supervisor;

/// The volume the workspaces are on and what there is to measure on it.
#[tauri::command]
pub fn storage_overview(supervisor: State<'_, Arc<Supervisor>>) -> StorageOverview {
    fletch_core::commands::storage_overview_impl(&supervisor)
}

/// What one workspace, or one project's shared stores, takes on disk. Seconds
/// for a large one.
#[tauri::command]
pub async fn measure_storage(
    supervisor: State<'_, Arc<Supervisor>>,
    kind: StorageKind,
    id: String,
) -> Result<Held> {
    fletch_core::commands::measure_storage_impl(&supervisor, kind, id).await
}
