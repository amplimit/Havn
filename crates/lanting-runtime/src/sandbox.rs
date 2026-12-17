//! Landlock-LSM filesystem restriction for the runtime process.
//!
//! [`restrict_filesystem`] is used only without `lanting-init` (the
//! subprocess spawner, which is not an isolation boundary): a ruleset
//! applied from here confines the calling thread only. Under the namespace
//! spawner `lanting-init` applies the rules (`lanting_spawner::filesystem_rules`)
//! before exec, covering every thread; once the database is open, the
//! runtime confines its threads further, to those rules without the
//! database's directory ([`tool_ruleset`], [`restrict_thread`]), which the
//! threads of the database's connections alone keep.
//!
//! Applied late in startup — by the time we call [`restrict_filesystem`]:
//!
//! - The per-agent `agent.db` is already open (the file descriptor survives
//!   even if the path becomes inaccessible to fresh `open()` calls).
//! - The Unix socket to the gateway is already connected.
//! - Workspace skills have already been loaded into the FTS index
//!   (the file reads happened during `skills::load_workspace`).
//!
//! From here on, the agent has read-write access to its workspace and `/tmp`,
//! and read-only access to a small set of system paths required for the shell
//! tool's subprocesses to find their dynamic libraries. Everything else
//! (`/home/<other-user>`, `/root`, `/var`, `/opt`, …) is denied at the
//! kernel level — even for tools the LLM hasn't yet been wired to.
//!
//! Layered on top of:
//! - the namespace `unshare()` which already isolates the agent's mount
//!   table and network stack,
//! - the cgroup which already caps memory/CPU/pids.
//!
//! The seccomp filter in [`crate::seccomp`] additionally restricts the
//! _syscall surface_ regardless of which paths the agent can see.
//!
//! Every process a tool starts restricts itself into a Landlock domain
//! nested under the runtime's ([`tool_ruleset`], [`confine_tool`]),
//! and so does every MCP server ([`confine_server`]): neither reaches the
//! runtime's database.

#![cfg(target_os = "linux")]

use std::ffi::CString;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::OnceLock;

use landlock::{
    ABI, Access as _, AccessFs, BitFlags, PathBeneath, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus,
};
use thiserror::Error;
use tracing::{info, warn};

/// Read-execute system paths the runtime grants to itself + any subprocess
/// it spawns (e.g. `sh -c` from the `shell` tool). Tight enough that
/// `/home`, `/root`, `/var`, and `/opt` stay denied.
const SYSTEM_READ_PATHS: &[&str] = &["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"];

/// Operator opt-out, forwarded by the spawner from the gateway's
/// environment, for running agents on kernels without Landlock.
pub const ALLOW_NO_LANDLOCK: &str = "LANTING_ALLOW_NO_LANDLOCK";

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SandboxError {
    #[error("landlock api error: {0}")]
    Landlock(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Apply the Landlock ruleset to the running process. Returns `Ok(())`
/// even when the kernel doesn't fully enforce — see logs for the actual
/// status. Calling this twice in one process is harmless: the kernel
/// intersects rulesets, narrowing access further.
///
/// `extra_rw` / `extra_ro` are the union of every enabled MCP server's
/// declared paths. Each agent gets one Landlock
/// ruleset for the whole process — child processes (the MCP server
/// subprocesses) inherit it — so per-server isolation isn't possible
/// without a per-server reaper. The trade-off is documented on
/// `lanting_core::McpServerConfig`. For the typical case (paths under
/// the workspace), the union is a no-op because the workspace is
/// already granted full access below.
pub fn restrict_filesystem(
    workspace: &Path,
    extra_rw: &[&Path],
    extra_ro: &[&Path],
) -> Result<(), SandboxError> {
    // ABI v3 covers the access bits we need (read, write, execute, refer,
    // truncate, makers). Newer kernels add network restrictions; we'll
    // pick those up by upgrading ABI when seccomp + network gating land.
    let abi = ABI::V3;
    let access_all = AccessFs::from_all(abi);
    let access_read = AccessFs::from_read(abi);

    let mut ruleset = Ruleset::default()
        .handle_access(access_all)
        .map_err(|e| SandboxError::Landlock(format!("handle_access: {e}")))?
        .create()
        .map_err(|e| SandboxError::Landlock(format!("create: {e}")))?;

    // Workspace gets full read+write+execute. Skills under it may include
    // shell scripts the agent invokes, so execute is required.
    ruleset = add_path_beneath(ruleset, workspace, access_all)
        .map_err(|e| SandboxError::Landlock(format!("workspace {}: {e}", workspace.display())))?;

    // /tmp gets full access — scratch space for tools.
    match add_path_beneath_optional(ruleset, Path::new("/tmp"), access_all) {
        Ok(r) => ruleset = r,
        Err(e) => {
            warn!(error = %e, "/tmp not accessible; agent will not be able to write scratch files");
            ruleset = e.ruleset;
        }
    }

    // System paths get read+execute. Missing paths (some distros lack /sbin)
    // are silently skipped — the rule simply isn't added, denying access
    // the same as if it had never been requested.
    for path in SYSTEM_READ_PATHS {
        match add_path_beneath_optional(ruleset, Path::new(path), access_read) {
            Ok(r) => ruleset = r,
            Err(e) => ruleset = e.ruleset,
        }
    }

    // MCP-server-declared extras. v1 requires these
    // paths to already exist on the host — typically under the
    // workspace or under /usr (e.g. /usr/share/lanting/mcp-servers/<bin>'s
    // own data dir). Missing paths are skipped just like the system
    // ones above; an MCP server that genuinely needs an absent path
    // will fail at its first I/O, which surfaces in tool_result errors.
    for path in extra_rw {
        match add_path_beneath_optional(ruleset, path, access_all) {
            Ok(r) => ruleset = r,
            Err(e) => {
                warn!(path = %path.display(), error = %e, "mcp extra_paths_rw not added");
                ruleset = e.ruleset;
            }
        }
    }
    for path in extra_ro {
        match add_path_beneath_optional(ruleset, path, access_read) {
            Ok(r) => ruleset = r,
            Err(e) => {
                warn!(path = %path.display(), error = %e, "mcp extra_paths_ro not added");
                ruleset = e.ruleset;
            }
        }
    }

    let status = ruleset
        .restrict_self()
        .map_err(|e| SandboxError::Landlock(format!("restrict_self: {e}")))?;
    match status.ruleset {
        RulesetStatus::FullyEnforced => info!("landlock fully enforced"),
        RulesetStatus::PartiallyEnforced => {
            warn!("landlock partially enforced (kernel supports a subset of requested ABI)");
        }
        RulesetStatus::NotEnforced => {
            if std::env::var_os(ALLOW_NO_LANDLOCK).as_deref() != Some(std::ffi::OsStr::new("1")) {
                return Err(SandboxError::Landlock(format!(
                    "Landlock is not enforced (kernel < 5.13 or LSM disabled), so the agent \
                     would have unrestricted filesystem access; enable Landlock, or set \
                     {ALLOW_NO_LANDLOCK}=1 for the gateway to run agents without it"
                )));
            }
            warn!(
                "landlock NOT enforced and {ALLOW_NO_LANDLOCK}=1: the agent has unrestricted \
                 filesystem access"
            );
        }
    }
    Ok(())
}

/// Open `path` with `O_PATH`, following symlinks: without reading it, so
/// without read permission or the READ_DIR right. Not through
/// `OpenOptions` (nor landlock's `PathFd`, which uses it): std masks
/// `O_ACCMODE` out of custom flags, and musl's `O_ACCMODE` holds `O_PATH`.
fn open_path(path: &Path) -> std::io::Result<OwnedFd> {
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: a valid C string; O_PATH opens without reading.
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel just returned this descriptor, and nothing else
    // owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

type CreatedRuleset = landlock::RulesetCreated;
type AccessFlags = BitFlags<AccessFs>;

fn add_path_beneath(
    ruleset: CreatedRuleset,
    path: &Path,
    access: AccessFlags,
) -> Result<CreatedRuleset, String> {
    let fd = open_path(path).map_err(|e| format!("open({}): {e}", path.display()))?;
    ruleset
        .add_rule(PathBeneath::new(fd, access))
        .map_err(|e| format!("add_rule({}): {e}", path.display()))
}

/// Internal error type that gives the original ruleset back so the caller
/// can keep building when an optional path doesn't exist on this host.
struct OptionalRuleError {
    ruleset: CreatedRuleset,
    inner: String,
}

impl std::fmt::Display for OptionalRuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.inner)
    }
}

fn add_path_beneath_optional(
    ruleset: CreatedRuleset,
    path: &Path,
    access: AccessFlags,
) -> Result<CreatedRuleset, OptionalRuleError> {
    let Ok(fd) = open_path(path) else {
        return Err(OptionalRuleError {
            ruleset,
            inner: format!("open({}): missing", path.display()),
        });
    };
    ruleset
        .add_rule(PathBeneath::new(fd, access))
        .map_err(|e| OptionalRuleError {
            // `add_rule` consumes the ruleset on success; on failure the
            // landlock crate returns it via the error. We can't reconstruct
            // it cheaply here, so callers treat this as "skip path" by
            // creating a fresh ruleset for subsequent paths is not an option
            // either — so we use a sentinel CreatedRuleset wrapper. In
            // practice this branch only fires for genuinely broken paths
            // (e.g. /tmp deleted mid-startup), which is a fatal-ish state.
            ruleset: rebuild_or_die(),
            inner: format!("add_rule({}): {e}", path.display()),
        })
}

/// Last-resort fresh ruleset for the [`OptionalRuleError`] path — only
/// reached when `add_rule` has consumed the original ruleset and then
/// failed. In practice this is unreachable on healthy hosts; we panic so
/// the failure is loud rather than producing a silently broken sandbox.
fn rebuild_or_die() -> CreatedRuleset {
    panic!("landlock ruleset became unrecoverable after add_rule failure");
}

/// Ruleset of the Landlock domain tool processes run in, once
/// [`set_tool_domain`] has given it.
static TOOL_DOMAIN: OnceLock<OwnedFd> = OnceLock::new();

/// `HOME` for tool processes, a directory in the workspace. Only tools get
/// it: MCP servers get [`MCP_HOME`], so nothing a tool leaves in its home
/// (a Python `.pth`, an `.npmrc`, a `.gitconfig`) runs in the runtime's
/// domain.
static TOOL_HOME: OnceLock<std::path::PathBuf> = OnceLock::new();

/// `HOME` of MCP servers once tools have a home of their own: a path that
/// does not exist and that nothing in the agent can create.
pub const MCP_HOME: &str = "/nonexistent";

/// Give the processes [`confine_tool`] prepares `home` as `HOME`.
pub fn set_tool_home(home: std::path::PathBuf) {
    let _ = TOOL_HOME.set(home);
}

/// Whether tool processes have a home of their own.
pub fn has_tool_home() -> bool {
    TOOL_HOME.get().is_some()
}

/// The egress proxy tools and MCP servers use, when the agent's network
/// goes through it.
static TOOL_PROXY: OnceLock<String> = OnceLock::new();

/// Point tool processes and MCP servers at the egress proxy `url`.
pub fn set_tool_proxy(url: String) {
    let _ = TOOL_PROXY.set(url);
}

/// The egress proxy, when the agent's network goes through it.
pub fn tool_proxy() -> Option<&'static str> {
    TOOL_PROXY.get().map(String::as_str)
}

/// The certificates tools trust when the egress proxy opens their HTTPS
/// (issue #233): the system's and the proxy's CA, in one file.
static TOOL_CA: OnceLock<std::path::PathBuf> = OnceLock::new();

/// Variables naming the file of certificates to trust, as common tools
/// read them: OpenSSL and what uses it, curl, Python's requests and pip,
/// git, Node (in addition to its own), Deno.
const CA_VARIABLES: [&str; 7] = [
    "SSL_CERT_FILE",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "PIP_CERT",
    "GIT_SSL_CAINFO",
    "NODE_EXTRA_CA_CERTS",
    "DENO_CERT",
];

/// Where systems keep their bundle of root certificates: Debian and
/// Ubuntu, Fedora and RHEL, openSUSE, Alpine.
const SYSTEM_CA_FILES: [&str; 5] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
];

/// Have tools trust the system's root certificates and `ca`: written to
/// `path`, which their variables name from then on. Refused when the
/// system's bundle cannot be read: the variables replace what a tool
/// trusts, so the CA alone would fail every other host.
pub fn set_tool_ca(path: std::path::PathBuf, ca: &str) -> std::io::Result<()> {
    let mut bundle = SYSTEM_CA_FILES
        .iter()
        .find_map(|file| {
            std::fs::read_to_string(file)
                .ok()
                .filter(|text| text.contains("BEGIN CERTIFICATE"))
        })
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no bundle of the system's root certificates in {SYSTEM_CA_FILES:?}"),
            )
        })?;
    if !bundle.ends_with('\n') {
        bundle.push('\n');
    }
    bundle.push_str(ca);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, bundle)?;
    let _ = TOOL_CA.set(path);
    Ok(())
}

/// Set the proxy variables common tools read (pip, npm, git, curl) on
/// `command`, when there is a proxy, and the certificates to trust when
/// it opens their HTTPS.
pub fn apply_tool_proxy(command: &mut tokio::process::Command) {
    if let Some(url) = TOOL_PROXY.get() {
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            command.env(name, url);
        }
        command
            .env("NO_PROXY", "localhost,127.0.0.1,::1")
            .env("no_proxy", "localhost,127.0.0.1,::1");
        if let Some(bundle) = TOOL_CA.get() {
            for name in CA_VARIABLES {
                command.env(name, bundle);
            }
        }
    }
}

fn apply_tool_home(command: &mut tokio::process::Command, home: Option<&std::path::Path>) {
    if let Some(home) = home {
        command.env("HOME", home).env_remove("XDG_CACHE_HOME");
    }
}

/// `LANDLOCK_ACCESS_FS_EXECUTE`, `_WRITE_FILE` and `_READ_FILE`: the
/// rights a rule on a file (not a directory) may hold, with `_TRUNCATE`.
const ACCESS_FS_EXECUTE: u64 = 1 << 0;
const ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
const ACCESS_FS_READ_FILE: u64 = 1 << 2;
/// `LANDLOCK_ACCESS_FS_READ_DIR`.
const ACCESS_FS_READ_DIR: u64 = 1 << 3;
/// `LANDLOCK_ACCESS_FS_MAKE_BLOCK`.
const ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
/// Every right of Landlock ABI 1, `_EXECUTE` to `_MAKE_SYM`.
const ACCESS_FS_ABI1: u64 = (1 << 13) - 1;
/// `LANDLOCK_ACCESS_FS_REFER` (ABI 2): moving or linking a file into
/// another directory.
const ACCESS_FS_REFER: u64 = 1 << 13;
/// `LANDLOCK_ACCESS_FS_TRUNCATE` (ABI 3).
const ACCESS_FS_TRUNCATE: u64 = 1 << 14;
/// `LANDLOCK_CREATE_RULESET_VERSION`.
const CREATE_RULESET_VERSION: u32 = 1;
/// `LANDLOCK_RULE_PATH_BENEATH`.
const RULE_PATH_BENEATH: u32 = 1;

/// The first field of `struct landlock_ruleset_attr`, all a Landlock ABI 1
/// kernel reads.
#[repr(C)]
struct ToolRulesetAttr {
    handled_access_fs: u64,
}

/// `struct landlock_path_beneath_attr`, packed in the kernel's uapi.
#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// Variable naming the descriptor of the file `lanting-init` hands its
/// Landlock lists in.
const LISTS_ENV: &str = "LANTING_LANDLOCK_LISTS";

/// The lists `lanting-init` applied, paths written and paths read, from the
/// file it handed them in, which is closed after, and the variable naming
/// it removed: the runtime's tools do not get them. `None` without one.
///
/// # Safety
///
/// Changes the environment: call it while the process has one thread.
pub unsafe fn take_lists() -> Option<(Vec<std::path::PathBuf>, Vec<std::path::PathBuf>)> {
    use std::io::Read as _;
    let fd: i32 = std::env::var(LISTS_ENV).ok()?.parse().ok()?;
    // SAFETY: the caller has one thread, which nothing else reads the
    // environment from meanwhile.
    unsafe { std::env::remove_var(LISTS_ENV) };
    // SAFETY: the descriptor lanting-init left open for this process, owned
    // by nothing else in it.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let (rw, ro) = text.split_once("\n\n")?;
    let lines = |list: &str| {
        list.split('\n')
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
            .collect::<Vec<_>>()
    };
    Some((lines(rw), lines(ro)))
}

/// `paths` without `database` and what is under it.
#[must_use]
pub fn without(paths: Vec<std::path::PathBuf>, database: &Path) -> Vec<std::path::PathBuf> {
    paths
        .into_iter()
        .filter(|p| !p.starts_with(database))
        .collect()
}

/// Create the ruleset the runtime's threads, once the database is open,
/// and the processes it starts (its tools' and its MCP servers') restrict
/// themselves with, each process into a Landlock domain of its own nested
/// under the runtime's ([`restrict_thread`], [`set_tool_domain`]).
///
/// With `paths`, `rw` and `ro`, the runtime's paths without its database,
/// it allows those only, so the database stays with the threads of its
/// connections. Creating block devices, which a process without
/// capabilities cannot do anyway, is allowed nowhere. Paths that do not
/// exist are skipped. Without (no `lanting-init`, where the runtime is not
/// isolated anyway) it changes no file access: it handles creating block
/// devices only, and from Landlock ABI 2 on, where every layer refuses
/// moving and linking files between directories unless a rule allows it,
/// allows that everywhere and leaves the decision to the runtime's layer.
///
/// Landlock lets a process ptrace another, which reading its
/// `/proc/<pid>/environ`, `mem`, `fd/` or `cwd` takes, only when that one
/// is in the same domain or one nested under it. Each process gets a
/// domain of its own, so a tool, though it runs as the same uid, cannot
/// read the secrets the operator passed to an MCP server, nor those
/// `/proc` entries of a process an earlier tool call started; `ps`, `kill`
/// and `pkill` still work.
///
/// Fails with `ENOSYS` or `EOPNOTSUPP` on a kernel without Landlock.
pub fn tool_ruleset(
    paths: Option<(&[std::path::PathBuf], &[std::path::PathBuf])>,
) -> std::io::Result<OwnedFd> {
    // SAFETY: the version query takes no attribute.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<ToolRulesetAttr>(),
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    if abi < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let refer = if abi >= 2 { ACCESS_FS_REFER } else { 0 };
    // The rights of ABI 3 at most, as the runtime's own rules.
    let handled = match paths {
        Some(_) => ACCESS_FS_ABI1 | refer | if abi >= 3 { ACCESS_FS_TRUNCATE } else { 0 },
        None => ACCESS_FS_MAKE_BLOCK | refer,
    };
    let attr = ToolRulesetAttr {
        handled_access_fs: handled,
    };
    // SAFETY: a valid attribute struct of the size passed; no flags.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const attr,
            std::mem::size_of::<ToolRulesetAttr>(),
            0u32,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fd = libc::c_int::try_from(fd).map_err(std::io::Error::other)?;
    // SAFETY: the kernel just returned this descriptor (close-on-exec), and
    // nothing else owns it.
    let ruleset = unsafe { OwnedFd::from_raw_fd(fd) };
    let Some((rw, ro)) = paths else {
        if refer != 0 {
            // The runtime's own domain refuses READ_DIR on `/`.
            add_rule(&ruleset, &open_path(Path::new("/"))?, refer)?;
        }
        return Ok(ruleset);
    };
    let read = ACCESS_FS_EXECUTE | ACCESS_FS_READ_FILE | ACCESS_FS_READ_DIR;
    let rules = rw
        .iter()
        .map(|p| (p, handled & !ACCESS_FS_MAKE_BLOCK))
        .chain(ro.iter().map(|p| (p, read)));
    for (path, access) in rules {
        let Ok(parent) = open_path(path) else {
            continue;
        };
        // A rule on a file holds only the rights a file has.
        let file_rights = ACCESS_FS_EXECUTE | ACCESS_FS_WRITE_FILE | ACCESS_FS_READ_FILE;
        let access = if std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
            access
        } else {
            access & (file_rights | (handled & ACCESS_FS_TRUNCATE))
        };
        add_rule(&ruleset, &parent, access)?;
    }
    Ok(ruleset)
}

/// Add a rule allowing `access` beneath `parent` to `ruleset`.
fn add_rule(ruleset: &OwnedFd, parent: &OwnedFd, access: u64) -> std::io::Result<()> {
    let rule = PathBeneathAttr {
        allowed_access: access,
        parent_fd: parent.as_raw_fd(),
    };
    // SAFETY: a path-beneath rule of the kernel's layout, live for the
    // call, on a ruleset descriptor; no flags.
    if unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            RULE_PATH_BENEATH,
            &raw const rule,
            0u32,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Confine the calling thread, and every thread it starts from now on, to
/// `ruleset`. Sets `no_new_privs`, which Landlock requires.
pub fn restrict_thread(ruleset: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: prctl and landlock_restrict_self with integer arguments, on
    // a ruleset descriptor this function borrows open.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            || libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Have [`confine_tool`] and [`confine_server`] use `ruleset`, made by
/// [`tool_ruleset`]. A second call keeps the first.
pub fn set_tool_domain(ruleset: OwnedFd) {
    let _ = TOOL_DOMAIN.set(ruleset);
}

/// Have the process `command` starts enter a domain of `ruleset` before
/// it execs; the spawn fails if it cannot. Sets `no_new_privs`, which
/// Landlock requires and the runtime's seccomp filter has already set.
fn restrict_into(command: &mut tokio::process::Command, ruleset: &'static OwnedFd) {
    let fd = ruleset.as_raw_fd();
    // SAFETY: the hook makes two raw syscalls with integer arguments, both
    // async-signal-safe, on a descriptor that lives as long as the process.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Have the process `command` starts enter the tools' domain, once
/// [`set_tool_domain`] has given one. Gives it the tools' `HOME` once
/// [`set_tool_home`] has set one.
pub fn confine_tool(command: &mut tokio::process::Command) {
    apply_tool_home(command, TOOL_HOME.get().map(std::path::PathBuf::as_path));
    apply_tool_proxy(command);
    if let Some(ruleset) = TOOL_DOMAIN.get() {
        restrict_into(command, ruleset);
    }
}

/// Have the MCP server `command` starts enter a domain of the tools'
/// ruleset, once [`set_tool_domain`] has given one: a domain of its own,
/// so no tool reaches it.
pub fn confine_server(command: &mut tokio::process::Command) {
    if let Some(ruleset) = TOOL_DOMAIN.get() {
        restrict_into(command, ruleset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_processes_get_the_tools_home() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c")
            .arg("printf '%s|%s' \"$HOME\" \"${XDG_CACHE_HOME-unset}\"")
            .env("XDG_CACHE_HOME", "/root/.cache");
        apply_tool_home(&mut cmd, Some(Path::new("/agent/workspace/.lanting/home")));
        let out = cmd.output().await.unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "/agent/workspace/.lanting/home|unset"
        );
    }

    #[test]
    fn system_read_paths_cover_dynamic_loader_dependencies() {
        // The runtime spawns subprocesses (shell tool); they need /lib or
        // /lib64 for ld.so + libc, /bin or /usr/bin for `sh`. Don't let an
        // accidental edit drop these without notice.
        for required in &["/lib", "/usr", "/bin"] {
            assert!(
                SYSTEM_READ_PATHS.contains(required),
                "SYSTEM_READ_PATHS missing required {required}"
            );
        }
    }

    /// The tools' ruleset for tests: the test's own temporary directory
    /// written, the system read, `database` neither. `None` on a kernel
    /// without Landlock.
    fn ruleset_for(dir: &Path, database: &Path) -> Option<&'static OwnedFd> {
        let rw = without(vec![dir.to_path_buf(), "/dev/null".into()], database);
        let ro: Vec<std::path::PathBuf> = SYSTEM_READ_PATHS
            .iter()
            .map(Into::into)
            .chain(["/proc".into()])
            .collect();
        match tool_ruleset(Some((&rw, &ro))) {
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)) => None,
            other => Some(Box::leak(Box::new(other.expect("tool ruleset")))),
        }
    }

    /// A tool's process cannot read the environment of a process outside
    /// its domain, such as an MCP server, though both run as this uid.
    #[tokio::test]
    async fn tools_cannot_read_the_environment_of_processes_outside_their_domain() {
        let dir =
            std::env::temp_dir().join(format!("lanting-tool-domain-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("dir");
        let Some(ruleset) = ruleset_for(&dir, &dir.join("db")) else {
            return;
        };
        let mut server = tokio::process::Command::new("sleep");
        server
            .arg("30")
            .env("MCP_SECRET", "s3cret")
            .kill_on_drop(true);
        restrict_into(&mut server, ruleset);
        let mut server = server.spawn().expect("sleep");
        let environ = format!("/proc/{}/environ", server.id().expect("pid"));
        let read = |confined: bool| {
            let mut cmd = tokio::process::Command::new("cat");
            cmd.arg(&environ);
            if confined {
                restrict_into(&mut cmd, ruleset);
            }
            cmd.output()
        };
        // Until the child has exec'd, its environ is the test's own.
        let mut outside = read(false).await.expect("cat");
        for _ in 0..100 {
            if String::from_utf8_lossy(&outside.stdout).contains("MCP_SECRET=s3cret") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            outside = read(false).await.expect("cat");
        }
        assert!(String::from_utf8_lossy(&outside.stdout).contains("MCP_SECRET=s3cret"));
        let tool = read(true).await.expect("cat");
        assert!(!tool.status.success(), "{tool:?}");
        assert!(!String::from_utf8_lossy(&tool.stdout).contains("s3cret"));
        server.kill().await.expect("kill");

        // Linking a file into another directory, which Landlock refuses
        // by default from ABI 2, works where the tools may write.
        // SAFETY: the version query takes no attribute.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<ToolRulesetAttr>(),
                0usize,
                CREATE_RULESET_VERSION,
            )
        };
        if abi >= 2 {
            std::fs::create_dir_all(dir.join("a")).expect("a");
            std::fs::create_dir_all(dir.join("b")).expect("b");
            std::fs::write(dir.join("a/f"), "x").expect("f");
            let mut link = tokio::process::Command::new("ln");
            link.arg(dir.join("a/f")).arg(dir.join("b/f"));
            restrict_into(&mut link, ruleset);
            let linked = link.output().await.expect("ln");
            assert!(linked.status.success(), "{linked:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The runtime's database is out of its tools' reach: they cannot
    /// read it, write it, list its directory or link it elsewhere, while
    /// the files beside it are theirs.
    #[tokio::test]
    async fn tools_cannot_reach_the_database() {
        let dir = std::env::temp_dir().join(format!("lanting-tool-db-{}", uuid::Uuid::now_v7()));
        let (workspace, database) = (dir.join("workspace"), dir.join("db"));
        std::fs::create_dir_all(&workspace).expect("workspace");
        std::fs::create_dir_all(&database).expect("db");
        std::fs::write(database.join("agent.db"), "private").expect("db file");
        std::fs::write(workspace.join("notes.md"), "notes").expect("notes");
        let Some(ruleset) = ruleset_for(&workspace, &database) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let run = |script: String| {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.arg("-c").arg(script);
            restrict_into(&mut cmd, ruleset);
            cmd.output()
        };
        let db = database.display();
        let ws = workspace.display();
        for script in [
            format!("cat {db}/agent.db"),
            format!("ls {db}"),
            format!("echo x >> {db}/agent.db"),
            format!("echo x > {db}/other"),
            format!("ln {db}/agent.db {ws}/copy"),
            format!("mv {db}/agent.db {ws}/copy"),
        ] {
            let out = run(script.clone()).await.expect("sh");
            assert!(!out.status.success(), "{script}: {out:?}");
            assert!(
                !String::from_utf8_lossy(&out.stdout).contains("private"),
                "{script}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db")).expect("db file"),
            "private"
        );
        let out = run(format!(
            "cat {ws}/notes.md && echo more >> {ws}/notes.md && mkdir {ws}/d && echo ok > /dev/null"
        ))
        .await
        .expect("sh");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "notes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Once the database is open and the thread that opened it confined,
    /// its connections still read and write it, while that thread and
    /// those it starts (the runtime's own code) cannot reach it, through a
    /// link in the workspace either.
    #[test]
    fn the_runtime_confined_keeps_its_database_and_nothing_else_reaches_it() {
        let dir = std::env::temp_dir().join(format!("lanting-confined-{}", uuid::Uuid::now_v7()));
        let (workspace, database) = (dir.join("workspace"), dir.join("db"));
        std::fs::create_dir_all(&workspace).expect("workspace");
        std::fs::create_dir_all(&database).expect("db");
        std::os::unix::fs::symlink(database.join("agent.db"), workspace.join("link"))
            .expect("link");
        let (ws, db) = (workspace.clone(), database.clone());
        // A thread of its own: the confinement stays with it.
        let outcome = std::thread::spawn(move || {
            let pool = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(lanting_db::agent::connect(db.join("agent.db")))
                .expect("open");
            let ruleset = ruleset_for(&ws, &db)?;
            restrict_thread(ruleset).expect("confine");
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("runtime");
            Some(runtime.block_on(async move {
                use lanting_db::agent::memory::{self, Kind, NewEntry, Source, VisibilityRule};
                memory::remember(
                    &pool,
                    NewEntry {
                        key: "user.city",
                        value: "Lisbon",
                        kind: Kind::Identity,
                        source: Source::UserTold,
                        ttl_days: None,
                        visibility: VisibilityRule::Keep,
                    },
                )
                .await
                .expect("written by a connection");
                let kept = memory::get(&pool, "user.city").await.expect("read");
                let direct = tokio::fs::read(db.join("agent.db")).await;
                let linked = tokio::fs::read(ws.join("link")).await;
                let written = tokio::fs::write(ws.join("link"), b"gone").await;
                let listed = tokio::fs::read_dir(&db).await;
                let beside = tokio::fs::write(ws.join("notes.md"), b"mine").await;
                (
                    kept.map(|e| e.value),
                    direct.is_err(),
                    linked.is_err(),
                    written.is_err(),
                    listed.is_err(),
                    beside.is_ok(),
                )
            }))
        })
        .join()
        .expect("thread");
        if let Some((kept, direct, linked, written, listed, beside)) = outcome {
            assert_eq!(kept.as_deref(), Some("Lisbon"));
            assert!(direct, "the database read directly");
            assert!(linked, "the database read through a link");
            assert!(written, "the database written through a link");
            assert!(listed, "the database's directory listed");
            assert!(beside, "the workspace is still written");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_read_paths_exclude_user_data_locations() {
        // These paths are precisely what we DO NOT want the agent reading.
        // Locking them out is the entire point of this vertical.
        for forbidden in &["/home", "/root", "/var", "/opt", "/srv", "/mnt"] {
            assert!(
                !SYSTEM_READ_PATHS.contains(forbidden),
                "SYSTEM_READ_PATHS must not include {forbidden}"
            );
        }
    }
}
