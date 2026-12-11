//! The engine halves of the desktop's command surface.
//!
//! Each `*_impl` here is the body a `#[tauri::command]` wrapper in
//! `src-tauri/src/commands/` calls, and the one the remote dispatcher
//! (`remote::dispatch`) calls directly — so a phone and the desktop window take
//! the same code path. The wrappers stay in the shell because only they know
//! about `tauri::State`; everything that touches the engine lives here.
//!
//! Re-exported flat, like the shell's own `commands` module, so
//! `commands::commit_agent_impl` resolves without naming the submodule.

pub mod accounts;
pub mod agent;
pub mod boxes;
pub mod context;
pub mod files;
pub mod git_ops;
pub mod git_state;
pub mod github;
pub mod limits;
pub mod project_copy;
pub mod project_file;
pub mod project_icon;
pub mod project_settings;
pub mod review;
pub mod settings;
pub mod storage;
pub mod verify;
pub mod workspace;

pub use accounts::*;
pub use agent::*;
pub use boxes::*;
pub use context::*;
pub use files::*;
pub use git_ops::*;
pub use git_state::*;
pub use github::*;
pub use limits::*;
pub use project_copy::*;
pub use project_file::*;
pub use project_icon::*;
pub use project_settings::*;
pub use review::*;
pub use settings::*;
pub use storage::*;
pub use verify::*;
pub use workspace::*;
