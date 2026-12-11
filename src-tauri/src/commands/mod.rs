//! Tauri IPC command handlers — the thin frontend-facing surface.
//!
//! Grouped into feature-oriented submodules mirroring the frontend surfaces
//! that call them. Every handler is re-exported here so `lib.rs`'s
//! `generate_handler![commands::x, ...]` list keeps resolving unchanged.

mod accounts;
mod agent;
mod app;
mod boxes;
mod cloud;
mod context;
mod feedback;
mod files;
mod git_ops;
mod git_state;
mod github;
mod issues;
mod limits;
mod provider_login;
mod roadmap;
// Paired-device remote access is a desktop feature; the module it drives is
// gated the same way.
#[cfg(desktop)]
mod remote;
mod review;
mod run;
mod session;
mod settings;
mod shell;
mod storage;
mod tooling;
mod tour;
mod workflow;
mod workspace;

pub use accounts::*;
pub use agent::*;
pub use app::*;
pub use boxes::*;
pub use cloud::*;
pub use context::*;
pub use feedback::*;
pub use files::*;
pub use git_ops::*;
pub use git_state::*;
pub use github::*;
pub use issues::*;
pub use limits::*;
pub use provider_login::*;
#[cfg(desktop)]
pub use remote::*;
pub use review::*;
pub use roadmap::*;
pub use run::*;
pub use session::*;
pub use settings::*;
pub use shell::*;
pub use storage::*;
pub use tooling::*;
pub use tour::*;
pub use workflow::*;
pub use workspace::*;
