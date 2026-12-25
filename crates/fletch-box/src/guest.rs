//! The host side of the guest contract: the vsock ports, console markers, env
//! names, guest paths and `fletch-guest` subcommands both ends agree on.
//! `fletch-guest` and the image's init implement the other side from this same
//! table; change both or neither.

/// The guest's SSH server listens here; libkrun exposes it as the box's
/// `ssh.sock` (listen mode: the host connects).
pub const SSH_PORT: u32 = 22;
/// The guest connects here for HTTP `CONNECT` egress; the host serves
/// `egress.sock`.
pub const EGRESS_PORT: u32 = 6000;
/// Init's `fletch-guest wait-stop` listens here; the host connects through
/// `ctl.sock` and writes [`STOP_LINE`].
pub const CONTROL_PORT: u32 = 5000;
/// What the host writes on the control port to ask for a clean shutdown.
pub const STOP_LINE: &str = "stop\n";

/// Console markers printed by init, each on its own line.
pub const MARK_HOSTKEY: &str = "FLETCH_HOSTKEY";
pub const MARK_READY: &str = "FLETCH_READY";
pub const MARK_INIT_ERROR: &str = "FLETCH_INIT_ERROR";

/// Kernel-side environment names init reads (set through `krun_set_env`, which
/// is safe for `KEY=VALUE`; only argv is re-split by libkrun's init).
pub const ENV_WRITABLE_ROOT: &str = "FLETCH_BOX_WRITABLE_ROOT";
pub const ENV_RPC_DIR: &str = "FLETCH_BOX_RPC_DIR";
pub const ENV_HOME: &str = "FLETCH_BOX_HOME";
/// One OpenSSH public key line; init writes it to the agent's authorized_keys.
pub const ENV_AUTHORIZED_KEY: &str = "FLETCH_BOX_AUTHORIZED_KEY";
pub const ENV_BOX_ID: &str = "FLETCH_BOX_ID";
/// The roots a share can be mounted under: the image ships both as empty
/// mountpoints.
pub const SHARE_ROOTS: &[&str] = &["/Users", "/Volumes"];

/// The virtio-fs tag of share `n`.
pub fn share_tag(n: usize) -> String {
    format!("fletch-share-{n}")
}

/// Mounts the folders the host shares with the guest, run as root with
/// `<tag> <ro|rw> <path>` per share: each virtio-fs device at its own host
/// path, in the order given (the host lists parents before the folders inside
/// them), a share already mounted left as it is. Read-only is enforced on the
/// host side; `ro` here only makes the mount say so. The host runs this over
/// the channel once the guest is up ([`mount_shares_argv`]) rather than have
/// init read the paths from the kernel environment, which takes printable
/// ASCII only and little of it. Init through image 0.5.2 still mounts shares
/// named by `FLETCH_BOX_SHARES` and `FLETCH_BOX_SHARE_<n>`, which no host sets.
pub const MOUNT_SHARES: &str = r#"set -eu
while [ "$#" -ge 3 ]; do
  tag=$1 mode=$2 path=$3
  shift 3
  mountpoint -q -- "$path" && continue
  case "$path" in
    /Users/?*|/Volumes/?*) ;;
    *) echo "cannot mount $path: shared folders sit under /Users or /Volumes" >&2; exit 1;;
  esac
  top=${path#/}; top=/${top%%/*}
  [ -d "$top" ] || { echo "the box image has no $top to mount $path under: update the box image" >&2; exit 1; }
  mountpoint -q -- "$top" || mount -t tmpfs -o mode=755,nosuid,nodev tmpfs "$top"
  mkdir -p -- "$path"
  opts=nosuid,nodev
  [ "$mode" = ro ] && opts="ro,$opts"
  mount -t virtiofs -o "$opts" "$tag" "$path"
done
"#;

/// The guest command that mounts `shares` (`(path, read-only)`, as
/// `VmSpec::shares` lists them): [`MOUNT_SHARES`] as root, with share `n` on
/// the device tagged [`share_tag`]`(n)`.
pub fn mount_shares_argv(shares: &[(std::path::PathBuf, bool)]) -> Vec<String> {
    let mut argv: Vec<String> = ["sudo", "-n", "sh", "-c", MOUNT_SHARES, "sh"]
        .into_iter()
        .map(String::from)
        .collect();
    for (n, (path, read_only)) in shares.iter().enumerate() {
        argv.push(share_tag(n));
        argv.push(if *read_only { "ro" } else { "rw" }.into());
        argv.push(path.to_string_lossy().into_owned());
    }
    argv
}

/// A cloud box's guest (`packaging/cloud-image/entrypoint`): the port its
/// sshd listens on, on every address, and the env name that sets it. The
/// entrypoint's default is this port (`scripts/check-cloud-image.sh` holds
/// the two together); the host passes it all the same.
pub const CLOUD_SSH_PORT: u16 = 2222;
pub const ENV_SSH_PORT: &str = "FLETCH_BOX_SSH_PORT";
/// A cloud box's ssh host key, one OpenSSH public key line, written by the
/// entrypoint before sshd starts; the host reads it through the provider.
pub const CLOUD_HOST_KEY: &str = "/data/ssh/host_key.pub";
/// Where a cloud machine's disk holds a host service of its own, and the
/// start script in it: when the script is there, the entrypoint runs it at
/// every start of the machine, as [`USER`], in the background, with an empty
/// environment, before sshd (a runner's `fletch-host`, which the engine that
/// made the machine put there). A box has none. `scripts/check-cloud-image.sh`
/// holds the script's path to the entrypoint's.
pub const CLOUD_HOST_DIR: &str = "/data/host";
pub const CLOUD_HOST_SERVICE: &str = "/data/host/start";

/// Guest paths.
pub const INIT: &str = "/opt/fletch/init";
pub const GUEST_AGENT: &str = "/opt/fletch/bin/fletch-guest";
pub const TOOLS_MOUNT: &str = "/opt/fletch/tools";
pub const DATA_MOUNT: &str = "/data";
/// Where per-launch env files land (`fletch-guest exec --env-file`).
pub const ENV_FILE_DIR: &str = "/data/run";
pub const USER: &str = "agent";
pub const UID: u32 = 1000;
pub const GID: u32 = 1000;

/// The guest's loopback proxy, for processes that only honour `HTTPS_PROXY`.
pub const LOOPBACK_PROXY: &str = "http://127.0.0.1:8899";

/// How a guest reaches the network, which decides whether a process there is
/// pointed at [`LOOPBACK_PROXY`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Egress {
    /// Through the host's egress proxy, on the guest's loopback: a box on
    /// this machine, a build box. It has no other way out.
    Proxied,
    /// Directly: a cloud box's machine has a network of its own, and no
    /// proxy.
    Direct,
}

/// Block device order: the base image, the data disk, then the tools disks
/// (one per provider CLI the box carries, the owner's first) and the layer
/// images. Init tells the disks after the data disk apart by content (ext4 is
/// a tools disk, an erofs with [`LAYER_MARKER`] is a layer), not by letter,
/// and mounts every tools disk's `tools/` at [`TOOLS_MOUNT`]: one bound, several
/// overlaid with the first on top (image 0.3.5 and later; earlier guests
/// refuse a second ext4 disk).
pub const DISK_BASE: &str = "/dev/vda";
pub const DISK_DATA: &str = "/dev/vdb";
pub const DISK_TOOLS: &str = "/dev/vdc";
/// A layer image's marker file (`{name, version, dirs}`); init overlays each
/// of the directories it names on the root, read-only.
pub const LAYER_MARKER: &str = "/.fletch-layer";
/// Where init mounts the layer images before overlaying them.
pub const LAYERS_MOUNT: &str = "/run/layers";

/// `fletch-guest` subcommands the host invokes over the channel.
pub const EXEC: &str = "exec";
/// `exec --read-only <dir>`, repeatable: the command sees `<dir>` read-only,
/// mounts below it included, enforced by the guest kernel (namespaces of the
/// command's own: a recursive read-only bind of `<dir>`, `/data` hidden, a
/// private `/proc`, no capabilities). A `fletch-guest` older than the option
/// (image 0.3.0) refuses it as an unknown option, before running anything.
pub const EXEC_READ_ONLY: &str = "--read-only";
/// `exec --writable <path>`, repeatable: an existing directory or file inside
/// an [`EXEC_READ_ONLY`] directory that the command may write after all (a
/// bind of its own, writable). Every path on the way must be a real one, not
/// a symbolic link. New with image 0.3.1, like `--read-only` in its shipped
/// form.
pub const EXEC_WRITABLE: &str = "--writable";
/// `exec --cow <dir> <store>`, repeatable, two arguments: an existing
/// directory inside an [`EXEC_READ_ONLY`] directory that the command sees as
/// a private copy-on-write view (an overlay mounted on `<dir>`, `<dir>` its
/// lower layer): it reads what is there, and whatever it writes, new files
/// included, lands in `<store>/`[`EXEC_COW_UPPER`], never in `<dir>`.
/// `<store>` lies where the command may write (inside an [`EXEC_WRITABLE`]
/// path, the launch's own root) and need not exist; the guest makes it inside
/// the confinement. No `--writable` path may lie in `<dir>` (the overlay
/// would hide its mount). New with image 0.3.1.
pub const EXEC_COW: &str = "--cow";
/// `exec --cow-file <file> <copy>`, repeatable, two arguments: an existing
/// regular file inside an [`EXEC_READ_ONLY`] directory, covered for the
/// command by a bind of `<copy>`, a path where the command may write (inside
/// an [`EXEC_WRITABLE`] one) that the guest copies `<file>` to (owner-only)
/// when it does not exist yet, and keeps after. New with image 0.3.1.
pub const EXEC_COW_FILE: &str = "--cow-file";
/// `exec --args-file <file>`: arguments the command takes after its own, read
/// from `<file>` (each one ended by a NUL byte, so an empty file is none),
/// which `exec` removes once read. How an agent launch gets its arguments into
/// the guest: as a file they reach `execve` one by one, never joined into the
/// one ssh command string that sshd hands the guest shell, which Linux caps
/// at 128 KiB as a single argument. New with image 0.3.4.
pub const EXEC_ARGS_FILE: &str = "--args-file";
/// The directory under an [`EXEC_COW`] store that holds what the command
/// wrote under `<dir>`, at the same relative paths (the overlay's upper
/// layer; `work` beside it is the overlay's own).
pub const EXEC_COW_UPPER: &str = "upper";
/// `exec --hide <path>`, repeatable: in the confined view the command cannot
/// open `<path>`.
pub const EXEC_HIDE: &str = "--hide";
/// What `exec` exits with when it cannot set up `--read-only`: the command
/// never ran. Apart from 126 (could not run) and 127 (not found).
pub const EXEC_CONFINE_FAILED: i32 = 125;
pub const RELAY: &str = "relay";
pub const TAIL: &str = "tail";
/// `fletch-guest listeners`: prints the TCP ports something listens on in the
/// guest on a loopback or wildcard address as one JSON line, an array sorted
/// by port (`[{"port":3000,"exec":"/data/run/<id>.env"},{"port":5432}]`), at
/// once and again whenever the set changes, until its session ends. `exec`
/// is the env file of the confined [`EXEC`] the listening process descends
/// from, when there is one. The guest's own egress port is not among them,
/// nor is a port in the range the kernel assigns from unless root listens
/// there. A guest from before image 0.5.2 prints the ports alone
/// (`[3000,5432]`), those in that range included.
pub const LISTENERS: &str = "listeners";
/// `sudo -n fletch-guest reclaim`: the guest drops its file cache and compacts
/// its memory, so the host gets the memory back. A guest that predates it
/// fails it, which changes nothing.
pub const RECLAIM: &str = "reclaim";
/// The Docker Engine's socket in the guest.
pub const DOCKER_SOCKET: &str = "/run/docker.sock";

/// The ssh `Host` alias in every generated `ssh_config`, and the name in
/// `known_hosts`.
pub const SSH_HOST_ALIAS: &str = "box";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_mount_command_names_each_share_by_tag_mode_and_path() {
        let shares = [
            (
                PathBuf::from("/Users/u/Downloads/V2 prototype · press play-html"),
                true,
            ),
            (PathBuf::from("/Volumes/Work/out"), false),
        ];
        let argv = mount_shares_argv(&shares);
        assert_eq!(argv[..4], ["sudo", "-n", "sh", "-c"]);
        assert_eq!(argv[4], MOUNT_SHARES);
        assert_eq!(
            argv[5..],
            [
                "sh",
                "fletch-share-0",
                "ro",
                "/Users/u/Downloads/V2 prototype · press play-html",
                "fletch-share-1",
                "rw",
                "/Volumes/Work/out",
            ]
        );
    }

    /// [`MOUNT_SHARES`] itself, with the commands it runs replaced by ones
    /// that record their arguments: every share is mounted from its own device
    /// at its own path whatever the path holds, and one already mounted is
    /// skipped. On a Mac only, where `/Users` exists as it does in the guest.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_mount_script_mounts_each_share_at_its_own_path() {
        use std::os::unix::fs::PermissionsExt;

        let td = tempfile::tempdir().unwrap();
        let bin = td.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let log = td.path().join("log");
        let stub = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        // Only the share that "is mounted already" and the top directory are
        // mountpoints.
        stub(
            "mountpoint",
            r#"case "$3" in /Users|"/Users/u/already there") exit 0;; *) exit 1;; esac"#,
        );
        for name in ["mount", "mkdir"] {
            stub(
                name,
                &format!(
                    r#"{{ printf '%s' {name}; printf ' [%s]' "$@"; echo; }} >> '{}'"#,
                    log.display()
                ),
            );
        }
        let shares = [
            (
                PathBuf::from("/Users/u/Downloads/V2 prototype · \"press\" play-html"),
                true,
            ),
            (PathBuf::from("/Users/u/already there"), false),
            (PathBuf::from("/Users/u/it's out"), false),
        ];
        let argv = mount_shares_argv(&shares);
        // Past `sudo -n`.
        let out = std::process::Command::new(&argv[2])
            .args(&argv[3..])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "mkdir [-p] [--] [/Users/u/Downloads/V2 prototype · \"press\" play-html]\n\
             mount [-t] [virtiofs] [-o] [ro,nosuid,nodev] [fletch-share-0] \
             [/Users/u/Downloads/V2 prototype · \"press\" play-html]\n\
             mkdir [-p] [--] [/Users/u/it's out]\n\
             mount [-t] [virtiofs] [-o] [nosuid,nodev] [fletch-share-2] [/Users/u/it's out]\n"
        );

        let outside = mount_shares_argv(&[(PathBuf::from("/opt/data"), true)]);
        let out = std::process::Command::new(&outside[2])
            .args(&outside[3..])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("/Users or /Volumes"));
    }
}
