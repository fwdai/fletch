use serde::{Serialize, Serializer};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("git command failed: {0}")]
    Git(String),

    #[error("github: {0}")]
    Gh(String),

    #[error("agent not found: {0}")]
    AgentNotFound(String),

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("database schema is newer than this app version")]
    SchemaTooNew,

    #[error("sandbox unavailable: {0}")]
    SandboxUnavailable(String),

    /// A cloud box's machine or disk that no longer exists at its provider:
    /// deleted from the provider's dashboard, or never there. Distinct from
    /// every other failure because retrying cannot bring it back; the box's
    /// state (`cloud::Client::state`) says which part went — a machine is
    /// replaced, a disk is lost.
    #[error("{0}")]
    CloudGone(String),

    /// A provider account with no login an agent can be launched on: signed
    /// out, or refused by its vendor. Distinct because only a sign-in ends
    /// it, so whatever rests on it is offered that sign-in and carries on
    /// once it lands, where any other failure is offered a retry. Made by
    /// the code that read the login, never guessed from a message. Its text
    /// opens with [`SIGN_IN_OWED`], so the kind survives where a failure is
    /// kept as text (an agent's stored `last_error`): [`owes_sign_in`].
    #[error("{prefix}{0}", prefix = SIGN_IN_OWED)]
    SignInOwed(String),

    #[error("{0}")]
    Other(String),
}

/// How [`Error::SignInOwed`] reads, and so how a stored failure is known for
/// one. Stored with every such failure: changing it leaves the ones already
/// stored reading as plain failures.
pub const SIGN_IN_OWED: &str = "Sign-in needed: ";

/// Whether `failure`, an error kept as text, is an [`Error::SignInOwed`].
pub fn owes_sign_in(failure: &str) -> bool {
    failure.starts_with(SIGN_IN_OWED)
}

impl Error {
    pub fn owes_sign_in(&self) -> bool {
        matches!(self, Self::SignInOwed(_))
    }
}

/// The box runtime's errors read as plain text: none of them is one a caller
/// matches on (the engine maps "not ready" and "unavailable" into
/// [`Error::SandboxUnavailable`] itself where that distinction matters).
impl From<fletch_box::Error> for Error {
    fn from(e: fletch_box::Error) -> Self {
        Error::Other(e.to_string())
    }
}

/// Tauri requires command return errors to be `Serialize` so they can cross
/// the IPC boundary. We serialize as the display string.
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
