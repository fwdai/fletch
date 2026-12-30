//! What the admin socket can ask for.
//!
//! These are the operator's operations, not a paired device's: they manage the
//! host itself (who is paired, what is waiting for an answer, which projects
//! exist) and they are reachable only through a 0600 socket. So they do not go
//! through `remote::dispatch`'s allowlist — that list is the surface a *device*
//! gets, and widening it would hand a paired phone the ability to pair other
//! phones. Each arm calls the same engine function the desktop's equivalent
//! command calls.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use fletch_core::cloud::{self, ProviderId};
use fletch_core::host::Engine;
use fletch_core::remote::RemoteState;
use fletch_core::{commands, rpc, sandbox};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::login::Login;
use crate::provider;

/// The engine plus the little state the socket needs on top of it.
///
/// The engine arrives late: `serve` binds the socket and starts answering on it
/// *before* `host::boot`, so that a client connecting during a slow start (a
/// migration on a big data dir) is answered rather than left waiting. Until
/// [`Admin::attach`] hands the booted engine over, every op says [`STARTING`].
pub struct Admin {
    engine: OnceLock<Engine>,
    data_dir: PathBuf,
    login: Arc<Login>,
}

/// Answered for an op nobody defined, in the wire protocol's words.
pub const UNKNOWN_OP: &str = "unknown op";

/// Answered for every op while the engine is still booting.
pub const STARTING: &str = "the host is still starting";

/// What every op that talks to devices needs, and what it says when the
/// listener never came up.
const NO_REMOTE: &str = "remote access is not running on this host";

impl Admin {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            engine: OnceLock::new(),
            data_dir,
            login: Arc::new(Login::new()),
        }
    }

    /// The engine booted; answer for real from here on. Called once, by
    /// `serve::start`.
    pub fn attach(&self, engine: Engine) {
        // A second engine on one socket is not a thing that happens; if it
        // somehow did, the first one is the one the ops have been answering
        // from and the one to keep.
        let _ = self.engine.set(engine);
    }

    pub async fn call(&self, op: &str, args: Value) -> Result<Value, String> {
        // One rule for the whole surface rather than one per op: these are the
        // operator's questions about a *running* host, and a host that is still
        // booting has no honest answer to any of them.
        let engine = self.engine()?;
        match op {
            "status" => {
                let mut status = self.status(engine)?;
                // Probed, not read off the host's state, so it is added here
                // rather than inside `status` — see the provider block below.
                // `installed_rows`, never `rows`: `status` is what a liveness
                // check calls, and it must not be able to block behind a vendor
                // CLI's `--version`.
                if let Some(object) = status.as_object_mut() {
                    object.insert(
                        "providers".into(),
                        provider::summary(&provider::installed_rows().await),
                    );
                }
                Ok(status)
            }
            // `preset` is the access the code grants (`full` or `control`);
            // absent means `full`, as it did before presets existed.
            "begin_pairing" => {
                let args: PresetArgs = parse(args)?;
                let invite = remote(engine)?
                    .begin_pairing(args.preset.as_deref())
                    .map_err(|e| e.to_string())?;
                value(&invite)
            }
            "devices_list" => value(&remote(engine)?.status().devices),
            // A device authorized by its public key alone, with no code: the
            // operator vouches for it. `preset` is `begin_pairing`'s.
            "add_device" => {
                let args: AddDeviceArgs = parse(args)?;
                let (device, already) = remote(engine)?
                    .authorize_device(
                        &args.public_key,
                        args.name.as_deref(),
                        args.platform.as_deref(),
                        args.preset.as_deref(),
                    )
                    .map_err(|e| e.to_string())?;
                // The record's identity and grant, never its push token.
                Ok(json!({
                    "deviceId": device.device_id,
                    "name": device.name,
                    "platform": device.platform,
                    "scopes": device.scopes,
                    "alreadyAuthorized": already,
                }))
            }
            "revoke_device" => {
                let args: DeviceArgs = parse(args)?;
                match remote(engine)?.revoke_device(&args.device_id) {
                    // `false` is "no such device", which a CLI should say out
                    // loud rather than report as a successful revoke.
                    Ok(true) => Ok(Value::Null),
                    Ok(false) => Err(format!("no device with id {}", args.device_id)),
                    Err(e) => Err(e.to_string()),
                }
            }
            "approvals_list" => value(&rpc::approval::pending()),
            "answer_publish_approval" => {
                let args: AnswerArgs = parse(args)?;
                rpc::approval::answer(&args.id, args.approved);
                Ok(Value::Null)
            }
            "github_login_start" => self.login.start(engine.db.clone()).await,
            "github_login_status" => Ok(self.login.status()),
            "project_add" => {
                let args: PathArgs = parse(args)?;
                let added = commands::add_workspace_repo_impl(&engine.supervisor, args.path)
                    .await
                    .map_err(|e| e.to_string());
                // Every other client — a paired phone, a second CLI — learns
                // that the project list changed the same way it does when the
                // desktop adds one.
                let added = commands::announce_workspace(engine.ctx.sink.as_ref(), added)?;
                value(&added)
            }
            "project_clone" => {
                let args: CloneArgs = parse(args)?;
                let cloned =
                    commands::clone_repo_impl(&engine.supervisor, &args.spec, &args.dest_parent)
                        .await
                        .map_err(|e| e.to_string());
                let cloned = commands::announce_workspace(engine.ctx.sink.as_ref(), cloned)?;
                value(&cloned)
            }
            // ── The provider CLIs (`crate::provider`) ─────────────────────
            // Operator-only, like everything else here: `provider_login_command`
            // hands back a resolved argv and an environment, which is the
            // machine's own business and never a paired device's.
            "provider_status" => value(&provider::rows().await),
            "provider_login_command" => {
                let args: ProviderArgs = parse(args)?;
                provider::login_spec(&args.id)
            }
            // The login `provider_login_command` described has ended, in the
            // operator's terminal: what the desktop's sign-in PTY tells its
            // own engine when it exits. The workspaces that waited on that
            // provider's sign-in carry on if it is signed in now, and
            // `resumed` says how many (`Supervisor::sign_in_ended`).
            "provider_login_ended" => {
                let args: LoginEndedArgs = parse(args)?;
                let resumed = engine
                    .supervisor
                    .sign_in_ended(&engine.ctx, &args.id, None, args.completed)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "resumed": resumed }))
            }
            // ── Cloud providers (`fletch_core::cloud`) ─────────────────────
            // The account a workspace's machine is made in where this host
            // cannot boot a box (`sandbox::default_workspace_type`). The
            // desktop's `cloud_*` commands, through the same engine halves
            // (`commands::cloud_connect_impl`, `cloud_disconnect_impl`), never
            // on the remote wire: the token is the whole account. It arrives
            // in `cloud_connect`'s arguments, which the socket does not log,
            // and the engine stores it without ever putting it in an answer
            // or an error. A connect then makes the provider's spare machines
            // in the background; a disconnect destroys them first, and is
            // refused while one cannot be destroyed.
            "cloud_status" => {
                value(&cloud::statuses(&engine.db.lock()).map_err(|e| e.to_string())?)
            }
            "cloud_connect" => {
                let args: CloudConnectArgs = parse(args)?;
                let provider = cloud_provider(&args.provider)?;
                let status = commands::cloud_connect_impl(
                    &engine.db,
                    provider,
                    &args.token,
                    args.account.as_deref(),
                )
                .await
                .map_err(|e| e.to_string())?;
                value(&status)
            }
            "cloud_disconnect" => {
                let args: CloudArgs = parse(args)?;
                commands::cloud_disconnect_impl(&engine.db, cloud_provider(&args.provider)?)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(Value::Null)
            }
            // Every machine this host made at a provider, its spares and its
            // workspaces' boxes, destroyed there, with which went and which
            // did not (`{ destroyed: [<id>], failed: [{ agentId, error }] }`).
            // While it runs the host makes no machine; it goes on making
            // none when every one went, or when `final` says the host is
            // deleted whatever could be destroyed, and makes them again
            // otherwise. What the engine that made this host on a provider
            // machine (a runner) asks first when it deletes it with its
            // disk, so that nothing the runner made is left at the provider
            // with no record of it (`fletch_core::cloud_runner::delete`).
            "destroy_cloud_boxes" => {
                let for_good = args.get("final").and_then(Value::as_bool).unwrap_or(false);
                value(&sandbox::boxes::destroy_cloud_boxes(for_good).await)
            }
            _ => Err(UNKNOWN_OP.to_string()),
        }
    }

    /// `remote_status`, plus what only the process itself knows: where it keeps
    /// its data, who it is, and what the engine behind the socket is actually
    /// doing. Flattened into one object so `fletch-host status` prints one
    /// document.
    ///
    /// The engine facts are the two an operator with no window checks first —
    /// whether any agent is alive, and whether pushes will work — and each is
    /// the cheapest read available: the workspace snapshot the `get_workspace`
    /// op already serves, and a process-global read.
    fn status(&self, engine: &Engine) -> Result<Value, String> {
        let mut status = value(&remote(engine)?.status())?;
        let Some(object) = status.as_object_mut() else {
            return Err("the host's status did not serialize as an object".to_string());
        };
        object.insert("dataDir".into(), json!(self.data_dir.to_string_lossy()));
        object.insert("pid".into(), json!(std::process::id()));
        object.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
        object.insert("agents".into(), agent_counts(engine));
        object.insert(
            "githubConnected".into(),
            json!(fletch_core::github::client::token().is_some()),
        );
        object.insert(
            "githubTokenSource".into(),
            json!(fletch_core::github::client::token_source().map(|s| s.as_str())),
        );
        Ok(status)
    }

    /// The booted engine, or what the socket says until it is here.
    fn engine(&self) -> Result<&Engine, String> {
        self.engine.get().ok_or_else(|| STARTING.to_string())
    }
}

/// `{ total, running }` over the live agents — archived ones are history,
/// not load. `current_workspace` overlays the supervisor's in-memory status
/// on the at-rest record, so `running` is the real count of agents mid-turn
/// rather than whatever the database last wrote; `spawning` is counted as
/// running, since from outside it is an agent the host is busy with.
fn agent_counts(engine: &Engine) -> Value {
    let Some(workspace) = engine.supervisor.current_workspace() else {
        return json!({ "total": 0, "running": 0 });
    };
    let live = workspace.agents.iter().filter(|a| a.archive.is_none());
    let total = live.clone().count();
    let running = live
        .filter(|a| {
            matches!(
                a.status,
                fletch_core::workspace::AgentStatus::Running
                    | fletch_core::workspace::AgentStatus::Spawning
            )
        })
        .count();
    json!({ "total": total, "running": running })
}

fn remote(engine: &Engine) -> Result<&Arc<RemoteState>, String> {
    engine.remote.as_ref().ok_or(NO_REMOTE.to_string())
}

/// The cloud provider `id` names (`ProviderId::as_str`), or an error that
/// lists the ones this build knows.
fn cloud_provider(id: &str) -> Result<ProviderId, String> {
    ProviderId::parse(id).ok_or_else(|| {
        let known: Vec<&str> = ProviderId::ALL.iter().map(|p| p.as_str()).collect();
        format!(
            "unknown cloud provider {id:?}: expected one of {}",
            known.join(", ")
        )
    })
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| e.to_string())
}

fn value<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceArgs {
    device_id: String,
}

/// `add_device`'s arguments: the device's public key, and what it is called,
/// what it runs on and what it may do, each optional as in a pairing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddDeviceArgs {
    public_key: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    preset: Option<String>,
}

/// `begin_pairing`'s one optional argument. Absent is `full`, so a caller that
/// predates presets (an older `fletch-host` against a newer engine) keeps
/// pairing exactly as it did.
#[derive(Deserialize)]
struct PresetArgs {
    #[serde(default)]
    preset: Option<String>,
}

#[derive(Deserialize)]
struct AnswerArgs {
    id: String,
    approved: bool,
}

#[derive(Deserialize)]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloneArgs {
    spec: String,
    dest_parent: String,
}

/// A provider id, for the provider ops.
#[derive(Deserialize)]
struct ProviderArgs {
    id: String,
}

/// `provider_login_ended`'s arguments: the provider, and whether its login
/// command exited cleanly.
#[derive(Deserialize)]
struct LoginEndedArgs {
    id: String,
    completed: bool,
}

/// A cloud provider (`ProviderId::as_str`), for `cloud_disconnect`.
#[derive(Deserialize)]
struct CloudArgs {
    provider: String,
}

/// `cloud_connect`'s arguments. No `Debug`: the token is in here.
#[derive(Deserialize)]
struct CloudConnectArgs {
    provider: String,
    token: String,
    #[serde(default)]
    account: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The socket answers from the moment `serve` binds it, which is before the
    /// engine exists. Every op has to have something to say in that window —
    /// this one, promptly — because the alternative is the client waiting out
    /// the whole boot with no idea whether anything is there.
    #[tokio::test]
    async fn an_op_asked_before_the_engine_lands_says_the_host_is_starting() {
        let admin = Admin::new(PathBuf::from("/nonexistent"));
        for op in [
            "status",
            "devices_list",
            "add_device",
            "provider_status",
            "provider_login_ended",
            "cloud_status",
            "cloud_connect",
            "destroy_cloud_boxes",
            "spawn_agent",
        ] {
            assert_eq!(
                admin.call(op, json!({})).await,
                Err(STARTING.to_string()),
                "{op} answered something else while the host was booting"
            );
        }
    }

    /// The cloud ops take a provider as the engine spells it, and refuse any
    /// other string with the ones this build knows.
    #[test]
    fn a_cloud_provider_is_named_as_the_engine_spells_it() {
        for &provider in ProviderId::ALL {
            assert_eq!(cloud_provider(provider.as_str()), Ok(provider));
        }
        let refusal = cloud_provider("nowhere").unwrap_err();
        assert!(refusal.contains("\"nowhere\""), "{refusal}");
        for &provider in ProviderId::ALL {
            assert!(refusal.contains(provider.as_str()), "{refusal}");
        }
    }
}
