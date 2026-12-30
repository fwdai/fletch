//! The box's [`RemoteExecutor`]: every git invocation and checkout file access
//! under a box's writable root becomes an ssh session into its guest, at the
//! same absolute path, multiplexed over the master the box keeps for its
//! lifetime (`fletch_box::channel::render_config`). A stopped box is booted
//! on demand through the registry.
//!
//! Each file operation has one implementation, the async one, on
//! `tokio::process`: an async caller waits on the ssh round trip, or on the
//! boot, without holding a thread. The sync methods run that same future
//! through [`super::block_on`] for callers reached through sync code (the
//! agent profile, attachments, the codegraph mirror). [`RemoteExecutor::command`]
//! stays sync, since its caller (`git_dist::std_command_env`) builds a
//! `std::process::Command`; only a boot makes it wait.
//!
//! ssh joins its arguments with spaces and the guest shell re-splits them, so
//! nothing a caller appends to a returned `Command` could survive as one word
//! on its own. The returned command is therefore `bash -c <script>`: the
//! script single-quotes every positional argument for the remote shell and
//! `exec`s ssh ([`quoting_wrapper`]). The fixed part — `cd <cwd> && exec env
//! K=V… <program>` — is quoted here, before the shell ever sees it.
//!
//! An agent launch's arguments do not travel that way. sshd runs the command
//! string as one argument to the guest shell, which Linux caps at 128 KiB,
//! and an agent's arguments (its system prompt, a forked conversation, MCP
//! config) can come near that. The host writes them into the guest as a file
//! before each process starts (`super::launch_files`), which
//! `fletch-guest exec --args-file` hands to the agent one by one.

use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use fletch_box::channel::shell_quote;
use fletch_box::Channel;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::exec::{DirEntry, ExecFuture, Expect, RemoteExecutor, Stat};

use super::registry::BoxRegistry;

tokio::task_local! {
    /// A box being stopped and its channel, set for the duration of a
    /// [`with_stopping`] future: the registry no longer lists the box as
    /// running once its stop has begun, but the stop ladder still reads its
    /// checkouts before the VM goes down.
    static STOPPING: (String, Arc<Channel>);
}

/// Run `fut` with `agent_id`'s box reachable over `channel` although its stop
/// has begun: the stop ladder's last reads of the guest. The task only, as
/// [`crate::exec::passive`]; wrap it in that too, so a read that escapes the
/// scope fails rather than booting the box being stopped.
pub(super) async fn with_stopping<F: std::future::Future>(
    agent_id: &str,
    channel: Arc<Channel>,
    fut: F,
) -> F::Output {
    STOPPING.scope((agent_id.to_string(), channel), fut).await
}

/// The script [`quoting_wrapper`] runs. `$1` is the transport program, `$2`
/// the remote command's fixed prefix (already quoted), then `N` fixed
/// transport arguments, then whatever the caller appended, each of which is
/// single-quoted for the remote shell (`'` → `'\''`) and joined onto the
/// prefix as one remote command string.
fn wrapper_script(fixed: usize) -> String {
    format!(
        "transport=$1; prefix=$2; shift 2\n\
         fixed=()\n\
         for ((i = 0; i < {fixed}; i++)); do fixed+=(\"$1\"); shift; done\n\
         args=\"\"\n\
         for a in \"$@\"; do a=${{a//\\'/\\'\\\\\\'\\'}}; args=\"$args '$a'\"; done\n\
         exec \"$transport\" \"${{fixed[@]}}\" \"$prefix$args\""
    )
}

/// `bash -c` arguments that run `transport fixed… "<remote> <quoted appended args>"`:
/// the `prefix_args` of a plan (or the arguments of a `Command`) whose
/// program is [`super::BASH`]. `remote` is the fixed start of the remote
/// command, already quoted for the guest shell.
pub(crate) fn quoting_wrapper(transport: &str, fixed: &[String], remote: &[String]) -> Vec<String> {
    let mut args = vec![
        "-c".to_string(),
        wrapper_script(fixed.len()),
        "fletch-box-exec".to_string(),
        transport.to_string(),
        remote.join(" "),
    ];
    args.extend(fixed.iter().cloned());
    args
}

/// The longest remote command an agent launch sends over the box's shared
/// connection. The multiplexing client passes the command and its three file
/// descriptors to the master through one AF_UNIX socket, and macOS refuses
/// that once the message is large (seen when the agent's arguments, system
/// prompt included, were part of the command); half the default local stream
/// buffer (`net.local.stream.sendspace`, 8 KiB) leaves room. A longer one — a
/// confined view of very many paths — takes a connection of its own
/// (`ssh -S none`), which costs a handshake and nothing else.
pub(crate) const SHARED_CONNECTION_COMMAND_MAX: usize = 4096;

/// `ssh -F <cfg> box <words…>`, each word quoted for the guest shell, with
/// `stdin` fed to it when given. Synchronous; the caller is on a thread that
/// may block.
pub(crate) fn run(channel: &Channel, words: &[&str], stdin: Option<&[u8]>) -> io::Result<Output> {
    let mut cmd = channel.std_command();
    cmd.arg(fletch_box::guest::SSH_HOST_ALIAS)
        .args(words.iter().map(|w| shell_quote(w)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match stdin {
        Some(bytes) => {
            cmd.stdin(Stdio::piped());
            let mut child = cmd.spawn()?;
            {
                use std::io::Write;
                let mut pipe = child.stdin.take().expect("stdin is piped");
                // A remote that quit early closes its stdin on us; its exit
                // status is the answer then, not the broken pipe.
                if let Err(e) = pipe.write_all(bytes) {
                    if e.kind() != io::ErrorKind::BrokenPipe {
                        return Err(e);
                    }
                }
            }
            child.wait_with_output()
        }
        None => {
            cmd.stdin(Stdio::null());
            cmd.output()
        }
    }
}

/// [`run`] for an async caller: the same ssh invocation on `tokio::process`,
/// `stdin` fed while the output is read. Killed if the future is dropped.
async fn run_async(channel: &Channel, words: &[&str], stdin: Option<&[u8]>) -> io::Result<Output> {
    use tokio::io::AsyncWriteExt;

    let mut cmd = tokio::process::Command::from(channel.std_command());
    cmd.arg(fletch_box::guest::SSH_HOST_ALIAS)
        .args(words.iter().map(|w| shell_quote(w)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let Some(bytes) = stdin else {
        cmd.stdin(Stdio::null());
        return cmd.output().await;
    };
    cmd.stdin(Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut pipe = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("ssh's stdin is not piped"))?;
    let feed = async move {
        let written = pipe.write_all(bytes).await;
        // Closed here, so the remote sees the end of its input.
        drop(pipe);
        written
    };
    let (written, out) = tokio::join!(feed, child.wait_with_output());
    let out = out?;
    match written {
        // A remote that quit early closes its stdin on us; its exit status
        // is the answer then, not the broken pipe.
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e),
        _ => Ok(out),
    }
}

/// [`run_async`] as an `io::Result<Vec<u8>>` of stdout ([`interpret`]).
async fn output_async(
    channel: &Channel,
    words: &[&str],
    stdin: Option<&[u8]>,
) -> io::Result<Vec<u8>> {
    interpret(run_async(channel, words, stdin).await?, words)
}

/// The stdout of `words`' run, or why it failed: a failed ssh connection is
/// `ConnectionRefused`, a missing path `NotFound`, anything else `Other`
/// carrying the remote's stderr.
fn interpret(out: Output, words: &[&str]) -> io::Result<Vec<u8>> {
    if out.status.success() {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    // ssh itself exits 255 when it could not connect.
    if out.status.code() == Some(255) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("ssh to the box failed: {stderr}"),
        ));
    }
    if stderr.contains("No such file or directory") {
        return Err(io::Error::new(io::ErrorKind::NotFound, stderr));
    }
    Err(io::Error::other(format!(
        "{} in the box exited {}: {stderr}",
        words.first().copied().unwrap_or("command"),
        out.status
    )))
}

/// Write `bytes` to `guest_path` with `mode`, creating the parent directories;
/// the contents travel on stdin, never argv. The sync twin of `Channel::put`.
pub(crate) fn put(channel: &Channel, bytes: &[u8], guest_path: &Path, mode: u32) -> Result<()> {
    Scope::default().put(channel, bytes, guest_path, mode)
}

/// Where an operation the host makes in a guest on a launch's behalf runs: in
/// the guest's own view (the default), or inside the view a confined launch's
/// process has (`fletch-guest exec` with that launch's options, from an empty
/// env file). Inside it, the operation reads what the process reads and
/// writes where the process's writes land: under a copy-on-write directory,
/// in the launch's own upper layer, a removal there a whiteout over the
/// shared file rather than a change to it. Each operation sets the view up
/// afresh, from the same stores the launch's process mounts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Scope {
    /// The words before the command that run it in the view, unquoted; none
    /// for the guest's own.
    exec: Vec<String>,
}

impl Scope {
    /// A view entered by `exec`, the words that run a command in it.
    pub(crate) fn confined(exec: Vec<String>) -> Self {
        Self { exec }
    }

    /// `cmd` as run in this scope.
    pub(crate) fn words<'a>(&'a self, cmd: &[&'a str]) -> Vec<&'a str> {
        let exec = self.exec.iter().map(String::as_str);
        exec.chain(cmd.iter().copied()).collect()
    }

    /// [`run`] in this scope. A view the guest could not set up is an error,
    /// never an exit status the caller could read as the command's own (a
    /// `cat` that found nothing).
    pub(crate) fn run(
        &self,
        channel: &Channel,
        cmd: &[&str],
        stdin: Option<&[u8]>,
    ) -> io::Result<Output> {
        let out = run(channel, &self.words(cmd), stdin)?;
        let failed = out.status.code() == Some(fletch_box::guest::EXEC_CONFINE_FAILED);
        if !self.exec.is_empty() && failed {
            return Err(io::Error::other(format!(
                "the launch's confined view could not be set up: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(out)
    }

    /// [`put`] in this scope.
    pub(crate) fn put(
        &self,
        channel: &Channel,
        bytes: &[u8],
        guest_path: &Path,
        mode: u32,
    ) -> Result<()> {
        let script = put_script(mode);
        let path = guest_path.to_string_lossy();
        let cmd: [&str; 5] = ["sh", "-c", &script, "sh", &path];
        self.run(channel, &cmd, Some(bytes))
            .and_then(|out| interpret(out, &cmd))
            .map(drop)
            .map_err(|e| Error::Other(format!("put {}: {e}", guest_path.display())))
    }

    /// `cat` of `guest_path` in this scope.
    pub(crate) fn get(&self, channel: &Channel, guest_path: &Path) -> io::Result<Vec<u8>> {
        let path = guest_path.to_string_lossy();
        let cmd: [&str; 3] = ["cat", "--", &path];
        interpret(self.run(channel, &cmd, None)?, &cmd)
    }
}

/// [`put`] for an async caller; the error keeps its kind.
async fn put_async(
    channel: &Channel,
    bytes: &[u8],
    guest_path: &Path,
    mode: u32,
) -> io::Result<()> {
    let script = put_script(mode);
    output_async(
        channel,
        &["sh", "-c", &script, "sh", &guest_path.to_string_lossy()],
        Some(bytes),
    )
    .await
    .map(drop)
    .map_err(|e| io::Error::new(e.kind(), format!("put {}: {e}", guest_path.display())))
}

/// The remote script of [`put`]: `$1` is the guest path.
fn put_script(mode: u32) -> String {
    format!("umask 077 && mkdir -p \"$(dirname \"$1\")\" && cat > \"$1\" && chmod {mode:o} \"$1\"")
}

/// A guarded [`put_async`]: the write happens only if the file is as
/// `expected`, checked by the same guest command that writes it, and the
/// answer is whether it did.
async fn put_if_async(
    channel: &Channel,
    bytes: &[u8],
    guest_path: &Path,
    mode: u32,
    expected: Expect<'_>,
) -> io::Result<bool> {
    let script = put_if_script(mode);
    let want = expected_token(expected);
    let named =
        |e: io::Error| io::Error::new(e.kind(), format!("put {}: {e}", guest_path.display()));
    let out = output_async(
        channel,
        &[
            "sh",
            "-c",
            &script,
            "sh",
            &guest_path.to_string_lossy(),
            &want,
        ],
        Some(bytes),
    )
    .await
    .map_err(named)?;
    match String::from_utf8_lossy(&out).trim() {
        "written" => Ok(true),
        "changed" => Ok(false),
        other => Err(named(io::Error::other(format!(
            "unexpected answer {other:?}"
        )))),
    }
}

/// How [`put_if_script`] is told what to expect: the SHA-256 of the bytes, or
/// `missing` for no file.
fn expected_token(expected: Expect<'_>) -> String {
    match expected {
        Expect::Bytes(bytes) => format!("{:x}", Sha256::digest(bytes)),
        Expect::Missing => "missing".to_string(),
    }
}

/// The remote script of [`put_if_async`]: `$1` is the guest path, `$2` what
/// to expect there ([`expected_token`]). It prints `written` or `changed`.
/// The hash of what is there and the write are consecutive steps of one
/// shell, so no round trip to the host separates them. When the file is not
/// as expected the new bytes are read off stdin and dropped.
fn put_if_script(mode: u32) -> String {
    format!(
        "if [ -f \"$1\" ]; then have=$(sha256sum < \"$1\") || exit 1; have=${{have%% *}}; \
         else have=missing; fi; \
         if [ \"$have\" != \"$2\" ]; then cat > /dev/null; echo changed; exit 0; fi; \
         umask 077 && mkdir -p \"$(dirname \"$1\")\" && cat > \"$1\" && chmod {mode:o} \"$1\" \
         && echo written"
    )
}

/// [`Scope::get`] in the guest's own view, for an async caller.
async fn get_async(channel: &Channel, guest_path: &Path) -> io::Result<Vec<u8>> {
    output_async(channel, &["cat", "--", &guest_path.to_string_lossy()], None).await
}

/// How a [`BoxExecutor`] operation may reach its box ([`BoxExecutor::access`]).
enum Access {
    /// The box is being stopped: over its channel ([`with_stopping`]).
    Stopping(Arc<Channel>),
    /// A [passive](crate::exec::passive) caller: a running box, or an error.
    Passive,
    /// Any other caller: a stopped box is booted.
    Wake,
}

/// A box's executor: the registry's channel for `agent_id`, booting the box
/// when it is stopped — unless the caller is [passive](crate::exec::passive),
/// which gets an error from a stopped box instead.
#[derive(Debug)]
pub struct BoxExecutor {
    agent_id: String,
}

impl BoxExecutor {
    pub fn new(agent_id: &str) -> Arc<Self> {
        Arc::new(Self {
            agent_id: agent_id.to_string(),
        })
    }

    /// How the caller may reach the box, read from its task-locals: by an
    /// async method when its future is first polled, so in the awaiting
    /// task; by [`Self::wait`] before it hands the future to another thread.
    fn access(&self) -> Access {
        let stopping = STOPPING
            .try_with(|(stopping, channel)| (*stopping == self.agent_id).then(|| channel.clone()))
            .ok()
            .flatten();
        match stopping {
            Some(channel) => Access::Stopping(channel),
            None if crate::exec::is_passive() => Access::Passive,
            None => Access::Wake,
        }
    }

    /// The channel `access` gives without waiting: the stopping box's, a
    /// running box's, or a passive caller's error. `None` when only a boot
    /// would give one.
    fn channel_now(&self, access: &Access) -> Option<io::Result<Arc<Channel>>> {
        let registry = BoxRegistry::global();
        let id = &self.agent_id;
        if let Access::Stopping(channel) = access {
            return Some(Ok(channel.clone()));
        }
        if let Some(running) = registry.running(id) {
            return Some(Ok(running.channel.clone()));
        }
        match access {
            Access::Passive if registry.discarded(id) => {
                Some(Err(io::Error::other(format!("box {id} was discarded"))))
            }
            Access::Passive => Some(Err(io::Error::other(format!("box {id} is stopped")))),
            Access::Stopping(_) | Access::Wake => None,
        }
    }

    /// The channel the caller's access gives, booting a stopped box for a
    /// caller that may wake it. The boot is awaited, so it holds no thread.
    async fn channel(&self) -> io::Result<Arc<Channel>> {
        match self.channel_now(&self.access()) {
            Some(now) => now,
            None => self.boot().await,
        }
    }

    /// [`Self::channel`] for [`RemoteExecutor::command`], which is sync: no
    /// wait unless the box must boot.
    fn channel_blocking(&self) -> io::Result<Arc<Channel>> {
        match self.channel_now(&self.access()) {
            Some(now) => now,
            None => super::block_on(self.boot()),
        }
    }

    /// The box's channel, booting it when it is stopped.
    async fn boot(&self) -> io::Result<Arc<Channel>> {
        let id = &self.agent_id;
        BoxRegistry::global()
            .running_or_start(id)
            .await
            .map(|running| running.channel.clone())
            .map_err(|e| io::Error::other(format!("box {id}: {e}")))
    }

    /// `fut`, one of the async methods' futures, run to completion for a
    /// sync caller. [`super::block_on`] may poll it on another thread, which
    /// would not see the caller's task-locals: its [`STOPPING`] and
    /// `passive` scopes are carried over to that poll.
    fn wait<T: Send>(&self, fut: ExecFuture<'_, T>) -> io::Result<T> {
        let access = self.access();
        super::block_on(async move {
            match access {
                Access::Stopping(channel) => with_stopping(&self.agent_id, channel, fut).await,
                Access::Passive => crate::exec::passive(fut).await,
                Access::Wake => fut.await,
            }
        })
    }

    fn path_str(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }
}

impl RemoteExecutor for BoxExecutor {
    /// `bash -c <wrapper> … ssh -F cfg box "cd <cwd> && exec env K=V… <program> <args…>"`.
    /// A box that cannot be reached yields a command that fails to spawn with
    /// the reason, so the caller's error path says why.
    fn command(&self, program: &str, cwd: &Path, env: &[(String, String)]) -> Command {
        let channel = match self.channel_blocking() {
            Ok(channel) => channel,
            Err(e) => {
                // A program that cannot exist: spawning it reports the box error.
                let mut cmd = Command::new(format!("/dev/null/box-unavailable: {e}"));
                cmd.current_dir("/");
                return cmd;
            }
        };
        let mut remote = vec![
            "cd".to_string(),
            shell_quote(&Self::path_str(cwd)),
            "&&".to_string(),
            "exec".to_string(),
            "env".to_string(),
        ];
        remote.extend(env.iter().map(|(k, v)| shell_quote(&format!("{k}={v}"))));
        remote.push(shell_quote(program));
        let mut cmd = Command::new(super::BASH);
        cmd.args(quoting_wrapper(
            fletch_box::channel::SSH,
            &[
                "-F".to_string(),
                channel.config.to_string_lossy().into_owned(),
                fletch_box::guest::SSH_HOST_ALIAS.to_string(),
            ],
            &remote,
        ));
        // The ssh client's own cwd: anywhere that exists on the host.
        cmd.current_dir("/");
        cmd
    }

    // The sync methods: each runs its async twin below to completion
    // ([`BoxExecutor::wait`]).

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.wait(self.read_async(path))
    }

    fn write(&self, path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
        self.wait(self.write_async(path, bytes, mode))
    }

    fn stat(&self, path: &Path) -> io::Result<Option<Stat>> {
        self.wait(self.stat_async(path))
    }

    fn list(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        self.wait(self.list_async(dir))
    }

    fn create_dir_all(&self, dir: &Path) -> io::Result<()> {
        self.wait(self.create_dir_all_async(dir))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        self.wait(self.remove_async(path))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.wait(self.rename_async(from, to))
    }

    // The one implementation of each operation. Each reads the caller's
    // access when first polled ([`BoxExecutor::access`]).

    /// `cat` of `path`.
    fn read_async<'a>(&'a self, path: &'a Path) -> ExecFuture<'a, Vec<u8>> {
        Box::pin(async move {
            let channel = self.channel().await?;
            get_async(&channel, path).await
        })
    }

    /// `mkdir -p` of the parent, then the bytes on stdin, never argv.
    fn write_async<'a>(
        &'a self,
        path: &'a Path,
        contents: &'a [u8],
        mode: u32,
    ) -> ExecFuture<'a, ()> {
        Box::pin(async move {
            let channel = self.channel().await?;
            put_async(&channel, contents, path, mode).await
        })
    }

    /// One guest command that checks and writes ([`put_if_script`]).
    fn write_if_async<'a>(
        &'a self,
        path: &'a Path,
        contents: &'a [u8],
        mode: u32,
        expected: Expect<'a>,
    ) -> ExecFuture<'a, bool> {
        Box::pin(async move {
            let channel = self.channel().await?;
            put_if_async(&channel, contents, path, mode, expected).await
        })
    }

    /// `stat -L`: the type and size of what `path` resolves to.
    fn stat_async<'a>(&'a self, path: &'a Path) -> ExecFuture<'a, Option<Stat>> {
        Box::pin(async move {
            let channel = self.channel().await?;
            let out = output_async(
                &channel,
                &["stat", "-L", "-c", "%F %s", "--", &Self::path_str(path)],
                None,
            )
            .await;
            match out {
                Ok(text) => Ok(parse_stat(&String::from_utf8_lossy(&text))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        })
    }

    /// `find -L <dir> -mindepth 1 -maxdepth 1 -printf '%y\t%s\t%f\n'`.
    fn list_async<'a>(&'a self, dir: &'a Path) -> ExecFuture<'a, Vec<DirEntry>> {
        Box::pin(async move {
            let channel = self.channel().await?;
            let text = output_async(
                &channel,
                &[
                    "find",
                    "-L",
                    &Self::path_str(dir),
                    "-mindepth",
                    "1",
                    "-maxdepth",
                    "1",
                    "-printf",
                    "%y\\t%s\\t%f\\n",
                ],
                None,
            )
            .await?;
            Ok(parse_find(&String::from_utf8_lossy(&text)))
        })
    }

    fn create_dir_all_async<'a>(&'a self, dir: &'a Path) -> ExecFuture<'a, ()> {
        Box::pin(async move {
            let channel = self.channel().await?;
            let dir = Self::path_str(dir);
            output_async(&channel, &["mkdir", "-p", "--", &dir], None).await?;
            Ok(())
        })
    }

    /// `rm -rf`, after giving the owner back the permissions a tree may lack:
    /// an overlay leaves its `work/work` directory with mode 000 in a
    /// confined tenant's store (`super::COW_DIR`), which `rm` could not enter
    /// to empty. The path itself is left alone when it is a link, so a link
    /// an agent planted never has its target's modes changed; `rm` removes
    /// the link only, as it always did.
    fn remove_async<'a>(&'a self, path: &'a Path) -> ExecFuture<'a, ()> {
        Box::pin(async move {
            let channel = self.channel().await?;
            let path = Self::path_str(path);
            let script = "[ -L \"$1\" ] || chmod -R u+rwX -- \"$1\" 2>/dev/null; rm -rf -- \"$1\"";
            output_async(&channel, &["sh", "-c", script, "sh", &path], None).await?;
            Ok(())
        })
    }

    fn rename_async<'a>(&'a self, from: &'a Path, to: &'a Path) -> ExecFuture<'a, ()> {
        Box::pin(async move {
            let channel = self.channel().await?;
            let (from, to) = (Self::path_str(from), Self::path_str(to));
            output_async(&channel, &["mv", "--", &from, &to], None).await?;
            Ok(())
        })
    }
}

/// `stat -c '%F %s'`: `regular file 123`, `directory 4096`, `symbolic link 7`.
fn parse_stat(text: &str) -> Option<Stat> {
    let line = text.lines().next()?.trim();
    let (kind, size) = line.rsplit_once(' ')?;
    let len = size.parse().ok()?;
    Some(Stat {
        is_dir: kind == "directory",
        is_file: kind == "regular file" || kind == "regular empty file",
        len,
    })
}

/// `find -printf '%y\t%s\t%f\n'` lines: type letter, size, name.
fn parse_find(text: &str) -> Vec<DirEntry> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let kind = parts.next()?;
            let len = parts.next()?.parse().ok()?;
            let name = parts.next()?;
            (!name.is_empty()).then(|| DirEntry {
                name: name.to_string(),
                is_dir: kind == "d",
                len,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NUL-separated words of `stdout`, the shape the test transports print.
    fn nul_words(stdout: &[u8]) -> Vec<String> {
        let mut words: Vec<String> = stdout
            .split(|b| *b == 0)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect();
        // The trailing NUL leaves one empty element.
        words.pop();
        words
    }

    /// The wrapper's one job: every appended argument reaches the remote
    /// command string as one word, however it is spelled. The transport is a
    /// script printing its argv; the remote string is then re-split by `sh`,
    /// as the guest shell would split it.
    #[test]
    fn appended_arguments_survive_the_remote_shell_as_single_words() {
        let dir = tempfile::tempdir().unwrap();
        let transport = dir.path().join("transport.sh");
        std::fs::write(&transport, "#!/bin/sh\nprintf '%s\\0' \"$@\"\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&transport, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let fixed = [
            "-F".to_string(),
            "/b/ssh_config".to_string(),
            "box".to_string(),
        ];
        let remote = ["cd".to_string(), "'/w s'".to_string(), "&&".to_string()];
        let args = quoting_wrapper(&transport.to_string_lossy(), &fixed, &remote);
        let tricky = [
            "plain",
            "two words",
            "it's",
            "a \"quote\"",
            "$HOME",
            "",
            "back\\slash",
            "semi;colon",
            "new\nline",
            "*",
        ];
        let out = Command::new(super::super::BASH)
            .args(&args)
            .args(tricky)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let words = nul_words(&out.stdout);
        assert_eq!(
            &words[..3],
            &fixed,
            "the transport's fixed arguments come first"
        );
        assert_eq!(words.len(), 4, "then one remote command string");
        let remote_string = &words[3];
        assert!(
            remote_string.starts_with("cd '/w s' &&"),
            "{remote_string:?}"
        );

        // No appended arguments: the remote string is the prefix alone.
        let bare = Command::new(super::super::BASH)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(nul_words(&bare.stdout)[3], "cd '/w s' &&");

        // `after` goes in as a positional parameter, not spliced into the
        // script: the outer shell must not dequote it before `eval` does.
        let after = remote_string.split_once("&&").unwrap().1;
        let check = Command::new("/bin/sh")
            .arg("-c")
            .arg("eval \"set -- $1\"; printf '%s\\0' \"$@\"")
            .arg("sh")
            .arg(after)
            .output()
            .unwrap();
        assert_eq!(nul_words(&check.stdout), tricky);
    }

    /// A passive read of a stopped box fails and boots nothing: the box stays
    /// `Stopped`, where a boot would have moved it on (`Preparing`, then
    /// `Failed` with no image here). The scope ends with its future.
    #[tokio::test]
    async fn a_passive_read_of_a_stopped_box_fails_without_booting_it() {
        use super::super::registry::{BoxPhase, TestBox};
        use crate::exec::passive;

        let id = "executor-unit-test-passive";
        let test_box = TestBox::register(id);
        let repo = test_box.root().join("repo");
        assert!(super::super::asleep_for_path(&repo));
        assert!(!super::super::asleep_for_path(Path::new(
            "/executor-unit-test-passive/elsewhere"
        )));
        let exec = crate::exec::for_path(&repo);
        assert!(matches!(exec, crate::exec::Executor::Remote(_)));

        let err = passive(async { exec.read(&repo.join("README.md")) })
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), format!("box {id} is stopped"));
        assert!(passive(async { exec.stat(&repo) }).await.is_err());
        assert_eq!(BoxRegistry::global().state(id), BoxPhase::Stopped);
        assert!(!crate::exec::is_passive());

        drop(test_box);
        let err = passive(async { BoxExecutor::new(id).read(&repo) })
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), format!("box {id} was discarded"));
    }

    /// The async methods honour `passive` as the sync ones do, and the sync
    /// ones, which poll the async future through `block_on` (on another
    /// thread under this current-thread runtime), still see the scope.
    #[tokio::test]
    async fn a_passive_async_read_of_a_stopped_box_fails_without_booting_it() {
        use super::super::registry::{BoxPhase, TestBox};
        use crate::exec::passive;

        let id = "executor-unit-test-passive-async";
        let test_box = TestBox::register(id);
        let repo = test_box.root().join("repo");
        let exec = crate::exec::for_path(&repo);
        assert!(matches!(exec, crate::exec::Executor::Remote(_)));

        let err = passive(exec.read_async(&repo.join("README.md")))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), format!("box {id} is stopped"));
        let sync_err = passive(async { exec.stat(&repo) }).await.unwrap_err();
        let async_err = passive(exec.stat_async(&repo)).await.unwrap_err();
        assert_eq!(sync_err.to_string(), async_err.to_string());
        assert!(passive(exec.list_async(&repo)).await.is_err());
        assert!(passive(exec.exists_async(&repo)).await.is_err());
        assert_eq!(BoxRegistry::global().state(id), BoxPhase::Stopped);

        drop(test_box);
        let box_exec = BoxExecutor::new(id);
        let err = passive(box_exec.read_async(&repo)).await.unwrap_err();
        assert_eq!(err.to_string(), format!("box {id} was discarded"));
    }

    /// How an ssh run's outcome becomes an `io::Result`: the error kinds
    /// callers branch on (`stat`'s "nothing there") come from here.
    #[test]
    fn ssh_outcomes_map_to_error_kinds() {
        use std::os::unix::process::ExitStatusExt;

        let ran = |code: i32, stdout: &str, stderr: &str| Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        };
        assert_eq!(interpret(ran(0, "out", ""), &["cat"]).unwrap(), b"out");
        let refused = interpret(ran(255, "", "kex failed"), &["cat"]).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
        let no_file = ran(1, "", "cat: /x: No such file or directory");
        let missing = interpret(no_file, &["cat"]).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let other = interpret(ran(2, "", "denied"), &["mv"]).unwrap_err();
        assert_eq!(other.kind(), io::ErrorKind::Other);
        assert!(other.to_string().starts_with("mv in the box"), "{other}");
    }

    /// Run [`put_if_script`] the way the guest would, against `path` here.
    /// `None` on a machine with no `sha256sum` to run it with.
    fn put_if(path: &Path, bytes: &[u8], expected: Expect<'_>) -> Option<String> {
        use std::io::Write;
        if Command::new("sha256sum").arg("--version").output().is_err() {
            eprintln!("skipped: no sha256sum on this machine");
            return None;
        }
        let mut child = Command::new("sh")
            .args(["-c", &put_if_script(0o644), "sh"])
            .arg(path)
            .arg(expected_token(expected))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        Some(String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    #[test]
    fn put_if_writes_only_over_the_bytes_it_was_told_to_expect() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("dir").join("a.ts");
        let read = || std::fs::read(&path).ok();

        // A file that is not there, and its parent with it.
        let Some(first) = put_if(&path, b"one\n", Expect::Missing) else {
            return;
        };
        assert_eq!(first, "written");
        assert_eq!(read().as_deref(), Some(&b"one\n"[..]));

        // Over what was expected; then not over what was not.
        assert_eq!(
            put_if(&path, b"two\n", Expect::Bytes(b"one\n")).unwrap(),
            "written"
        );
        assert_eq!(
            put_if(&path, b"three\n", Expect::Bytes(b"one\n")).unwrap(),
            "changed"
        );
        assert_eq!(read().as_deref(), Some(&b"two\n"[..]));

        // Absence is not emptiness, either way round.
        assert_eq!(put_if(&path, b"x", Expect::Missing).unwrap(), "changed");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(put_if(&path, b"x", Expect::Missing).unwrap(), "changed");
        assert_eq!(put_if(&path, b"x", Expect::Bytes(b"")).unwrap(), "written");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(put_if(&path, b"y", Expect::Bytes(b"")).unwrap(), "changed");
        assert_eq!(read(), None);
    }

    #[test]
    fn put_if_compares_bytes_exactly() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.bin");
        let bytes = [b'a', 0xff, 0x00, b'\n'];
        std::fs::write(&path, bytes).unwrap();
        let Some(same) = put_if(&path, b"new", Expect::Bytes(&bytes)) else {
            return;
        };
        assert_eq!(same, "written");
        assert_eq!(
            put_if(&path, b"z", Expect::Bytes(b"new\n")).unwrap(),
            "changed"
        );
    }

    #[test]
    fn expects_a_hash_of_the_bytes_or_the_word_missing() {
        assert_eq!(expected_token(Expect::Missing), "missing");
        assert_eq!(
            expected_token(Expect::Bytes(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn put_writes_through_stdin_with_the_mode_in_octal() {
        let script = put_script(0o600);
        assert!(script.contains("cat > \"$1\""), "{script}");
        assert!(script.ends_with("chmod 600 \"$1\""), "{script}");
        assert!(script.starts_with("umask 077 && mkdir -p"), "{script}");
    }

    #[test]
    fn stat_and_find_output_parse() {
        assert_eq!(
            parse_stat("regular file 42\n"),
            Some(Stat {
                is_dir: false,
                is_file: true,
                len: 42
            })
        );
        assert_eq!(
            parse_stat("directory 4096"),
            Some(Stat {
                is_dir: true,
                is_file: false,
                len: 4096
            })
        );
        assert_eq!(parse_stat("").map(|s| s.len), None);
        let entries = parse_find("f\t12\tREADME.md\nd\t4096\tsrc\nl\t7\tlink name\n");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "README.md");
        assert!(!entries[0].is_dir);
        assert!(entries[1].is_dir);
        assert_eq!(entries[2].name, "link name");
    }
}
