//! Agent spawner — the trait that creates isolated agent processes.
//!
//! Two implementations are provided.
//!
//! [`namespace::NamespaceSpawner`] is the Linux-native isolation backend
//! (user/mount/net/pid namespaces, minimal-rootfs pivot, cgroup v2 limits;
//! Landlock applied by `havn-init`, seccomp by the runtime; spec §4.1). The gateway refuses to
//! start when it cannot initialise.
//!
//! [`subprocess::SubprocessSpawner`] is plain `tokio::process::Command` exec
//! without isolation, selected only explicitly with `HAVN_SPAWNER=subprocess`
//! for development and CI.
//!
//! The trait surface is preserved so future backends (gVisor,
//! Firecracker) can be added without touching the gateway.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use havn_core::{AgentId, Policy};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
pub mod cgroup;
#[cfg(target_os = "linux")]
pub mod filesystem_rules;
#[cfg(target_os = "linux")]
pub mod namespace;
#[cfg(target_os = "linux")]
pub mod network;
#[cfg(target_os = "linux")]
#[allow(clippy::print_stderr)]
pub mod ns_setup;
pub mod subprocess;

/// Per-agent configuration handed to the spawner at spawn time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSpawnConfig {
    pub agent_id: AgentId,
    /// Workspace dir on the host. The spawner ensures this exists with the
    /// expected layout (`SOUL.md`, `HEARTBEAT.md`, `IDENTITY.md`,
    /// `skills/`) before launching the runtime — see spec §5.3.
    pub workspace_dir: PathBuf,
    /// Directory of the agent's own database on the host, outside its
    /// workspace: the runtime reads and writes it, the processes its tools
    /// and MCP servers start do not. Created by the spawner, which moves a
    /// database an earlier release left in the workspace into it
    /// ([`move_database`]).
    pub database_dir: PathBuf,
    /// Path to the `havn-runtime` binary the spawner exec()s.
    pub runtime_binary: PathBuf,
    /// Path to the `havn-init` shim binary. Only used by the
    /// [`namespace::NamespaceSpawner`] (spec §4.1 PID-namespace dance):
    /// spawner exec's `havn-init <runtime> <args>`, init forks so one side
    /// becomes PID 1 in the new PID ns and exec's the runtime, the other
    /// side waits + `_exit`s. `None` means subprocess fallback skips the
    /// shim entirely.
    #[serde(default)]
    pub init_binary: Option<PathBuf>,
    /// Path to the gateway's listening socket. The runtime dials this on startup.
    pub gateway_socket: PathBuf,
    /// Passes `--is-subagent` to the runtime. The gateway spawns no subagent
    /// processes today: subagents run as tasks inside the parent runtime
    /// (spec §4.5). Every process a spawner starts is SIGKILLed by the kernel
    /// when the gateway dies (`PR_SET_PDEATHSIG`, set in the child before
    /// exec; under the namespace spawner `havn-init` sets it again for the
    /// runtime), and the gateway reaps leftover agent cgroups at startup.
    #[serde(default)]
    pub is_subagent: bool,
    /// Operator-declared extra host paths to mirror-bind into the agent
    /// namespace at the same absolute path (spec §4.1 v0.7). Sourced from
    /// the gateway's `[[extra_mounts]]` config. **Operator-only**: an
    /// agent's per-agent config CANNOT specify mounts (would let any
    /// owner escalate to arbitrary host paths). Common case: capability
    /// packs that drop binaries under `/opt/havn/<pack>/` and need
    /// agents to see them.
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMount>,
    /// Operator-declared in-namespace tmpfs mounts (spec §16.2). Mounted
    /// inside the new rootfs after pivot, with `MS_NOSUID|MS_NODEV` always
    /// on. The classic motivating case is `/dev/shm` for any workload that
    /// uses POSIX shared memory (Chromium-based browsers crash without it
    /// on non-trivial pages); havn-spawner does **not** know which
    /// workload needs it. Operator-only; same trust posture as
    /// `extra_mounts`.
    #[serde(default)]
    pub tmpfs_mounts: Vec<TmpfsMount>,
    /// Syscall names to **remove** from the runtime's seccomp blocklist
    /// (spec §16.2). Operators relax the blocklist by name — the runtime
    /// validates against `libc::SYS_*` and refuses unknown names. Carried
    /// here so the gateway has a single struct to populate and the
    /// spawner can forward to havn-init / runtime via env / Welcome.
    /// Operator-only; same trust posture as `extra_mounts`.
    #[serde(default)]
    pub seccomp_allow_extra: Vec<String>,
    /// DNS servers written into the agent namespace's `/etc/resolv.conf`
    /// when egress is allowed (spec §6.3 v0.7). Operator-configurable
    /// via `[network] agent_dns = [...]` in the gateway config; the
    /// spawner forwards via env, havn-init writes the file. Empty list
    /// is treated as "use the kernel default" — practically meaning
    /// "no resolvers, DNS will fail" — but the GatewayConfig default
    /// supplies public resolvers so this should never actually be
    /// empty in production.
    #[serde(default)]
    pub agent_dns: Vec<String>,
    /// The agent's slot in the range of host ids agents run as under
    /// [`namespace::NamespaceSpawner`] when the gateway runs as root: its
    /// uid 0 and gid 0 map to the id at that offset
    /// ([`namespace::HostIdRange`]). Assigned by the gateway and never
    /// given to another agent. A root gateway refuses to start an agent
    /// without one; an unprivileged gateway maps its own ids and ignores
    /// it.
    #[serde(default)]
    pub host_id_slot: Option<u32>,
    /// The agent's link in the agent subnet pool
    /// ([`network::network_for`]), assigned by the gateway and held by no
    /// other agent. Without one, [`network::preferred_slot`].
    #[serde(default)]
    pub link_slot: Option<u16>,
}

/// The agent's database and the files `SQLite` keeps beside it, the main
/// file last.
const DATABASE_FILES: [&str; 4] = [
    "agent.db-wal",
    "agent.db-shm",
    "agent.db-journal",
    "agent.db",
];

/// Create `database_dir` (only its owner may enter it) and, when it holds
/// no database yet, move the one an earlier release kept in `workspace`
/// into it. Called while the agent is stopped, so nothing in it changes
/// the files meanwhile. Only regular files move: a link the agent left in
/// their place stays where it is. A file with other names (a hard link the
/// agent made to keep a way in) or on another filesystem is copied to a
/// new file and removed. The main file moves last, so a move cut short is
/// finished by the next one.
///
/// A directory then takes the database's name in the workspace, which a
/// release from before opens as its database: it refuses to start the
/// agent instead of starting it with an empty one. (The agent can remove
/// it: it keeps a release from before from an empty database, not from
/// one the agent made.)
pub fn move_database(workspace: &Path, database_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(database_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(database_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if std::fs::symlink_metadata(database_dir.join("agent.db")).is_err() {
        for name in DATABASE_FILES {
            let (from, to) = (workspace.join(name), database_dir.join(name));
            let part = database_dir.join(format!("{name}.part"));
            let Ok(meta) = std::fs::symlink_metadata(&from) else {
                // A copy whose original was removed: the move of it was
                // cut short.
                if std::fs::symlink_metadata(&part).is_ok() {
                    std::fs::rename(&part, &to)?;
                }
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            if links(&meta) > 1 || std::fs::rename(&from, &to).is_err() {
                // Whole on disk before the original goes, and only then
                // named as the database, so a move cut short leaves no
                // copy in the workspace once the database is in place.
                std::fs::copy(&from, &part)?;
                same_owner(&part, &meta)?;
                std::fs::File::open(&part)?.sync_all()?;
                std::fs::File::open(database_dir)?.sync_all()?;
                std::fs::remove_file(&from)?;
                std::fs::File::open(workspace)?.sync_all()?;
                std::fs::rename(&part, &to)?;
            }
        }
        std::fs::File::open(database_dir)?.sync_all()?;
    }
    if std::fs::symlink_metadata(workspace.join("agent.db")).is_err() {
        std::fs::create_dir(workspace.join("agent.db"))?;
        same_owner(
            &workspace.join("agent.db"),
            &std::fs::symlink_metadata(workspace)?,
        )?;
    }
    Ok(())
}

/// Give `path` the owner of what `meta` describes.
fn same_owner(path: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::os::unix::fs::lchown(path, Some(meta.uid()), Some(meta.gid()))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, meta);
        Ok(())
    }
}

/// The number of names a file has.
fn links(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        meta.nlink()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        1
    }
}

const AGENT_BASE_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "RUST_LOG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "XDG_CACHE_HOME",
    "HAVN_RECENT_EVENTS_DAYS",
    "HAVN_RECENT_EVENTS_LIMIT",
    "HAVN_AUTO_COMMIT",
];

pub fn agent_environment<F>(source: F) -> Vec<(String, OsString)>
where
    F: Fn(&str) -> Option<OsString>,
{
    AGENT_BASE_ENV
        .iter()
        .filter_map(|name| source(name).map(|value| ((*name).to_string(), value)))
        .collect()
}

/// Host directories that installed programs read at run time and that
/// hold no secrets: Debian's `/etc/alternatives` (the links behind `java`,
/// `cc`, `awk`, `which` and others in `/usr/bin`), and configuration or
/// generated data of common toolchains (fontconfig, groff, LibreOffice,
/// Perl, TeX Live, Ghostscript).
const TOOL_DIRS: &[&str] = &[
    "/etc/alternatives",
    "/etc/fonts",
    "/etc/groff",
    "/etc/libreoffice",
    "/etc/perl",
    "/etc/python3",
    "/etc/texmf",
    "/var/lib/ghostscript",
    "/var/lib/texmf",
];

/// Versioned directories directly under `/etc` bound the same way:
/// `java-21-openjdk`, `ImageMagick-6`, `python3.12`.
const TOOL_ETC_PREFIXES: &[&str] = &["java-", "ImageMagick-", "python3."];

/// The `TOOL_DIRS` and `TOOL_ETC_PREFIXES` directories present under
/// `root` (`/` on a real host), as read-only mounts at their paths below
/// `root`. Only real directories: a symlink is not followed to wherever
/// it points. Names with a `,`, which separates entries in
/// `HAVN_EXTRA_MOUNTS`, are left out.
#[must_use]
pub fn tool_mounts(root: &Path) -> Vec<ExtraMount> {
    let is_dir = |path: &Path| {
        std::fs::symlink_metadata(root.join(path.strip_prefix("/").unwrap_or(path)))
            .is_ok_and(|m| m.is_dir())
    };
    let mut paths: Vec<PathBuf> = TOOL_DIRS
        .iter()
        .map(PathBuf::from)
        .filter(|p| is_dir(p))
        .collect();
    if let Ok(entries) = std::fs::read_dir(root.join("etc")) {
        let mut versioned: Vec<PathBuf> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| TOOL_ETC_PREFIXES.iter().any(|p| name.starts_with(p)))
            .filter(|name| !name.contains(','))
            .map(|name| Path::new("/etc").join(name))
            .filter(|p| is_dir(p))
            .collect();
        versioned.sort();
        paths.extend(versioned);
    }
    paths
        .into_iter()
        .map(|path| ExtraMount {
            path,
            mode: MountMode::Ro,
        })
        .collect()
}

/// The mounts an agent gets: [`tool_mounts`] of `root` (`/` on a real
/// host), then the operator's `extra_mounts`, which win where both name a
/// path.
#[must_use]
pub fn agent_mounts(root: &Path, extra_mounts: &[ExtraMount]) -> Vec<ExtraMount> {
    let mut mounts = tool_mounts(root);
    mounts.retain(|m| !extra_mounts.iter().any(|e| e.path == m.path));
    mounts.extend(extra_mounts.iter().cloned());
    mounts
}

/// One operator-declared tmpfs mount carried into the agent namespace
/// (spec §16.2). Pack-agnostic — the spawner doesn't know what's going
/// to use the path. Always mounted with `MS_NOSUID|MS_NODEV` for the
/// same hardening reasons as the rootfs and `/tmp` tmpfs that
/// `pivot_root_into_minimal_rootfs` already mounts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmpfsMount {
    /// Absolute path inside the agent namespace. Must already be a
    /// directory under the new rootfs (or be a path the spawner creates
    /// via `mkdir_under_newroot` — currently anything under root).
    pub path: PathBuf,
    /// Tmpfs size in megabytes. 0 means "kernel default" (typically
    /// half of physical RAM — almost certainly not what you want).
    /// Reasonable values: 64–1024 depending on workload.
    #[serde(default = "default_tmpfs_size_mb")]
    pub size_mb: u64,
}

fn default_tmpfs_size_mb() -> u64 {
    64
}

/// One operator-declared bind-mount carried into the agent namespace.
/// Same path on host and inside the namespace (mirror-bind); pack
/// authors who want the binary on the agent's PATH should symlink into
/// `/usr/local/bin` on the host (see havn-pack-browser as reference).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtraMount {
    pub path: PathBuf,
    /// Read-only by default — packs almost always want their binaries +
    /// data files exposed RO. RW is opt-in for packs that need a shared
    /// state directory across agents.
    #[serde(default)]
    pub mode: MountMode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MountMode {
    #[default]
    Ro,
    Rw,
}

impl MountMode {
    /// Wire-format used in the `HAVN_EXTRA_MOUNTS` env var the spawner
    /// hands to havn-init. Compact + dependency-free so havn-init can
    /// parse without serde_json (it has no logging stack — diagnostics
    /// go to stderr).
    #[must_use]
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Ro => "ro",
            Self::Rw => "rw",
        }
    }

    pub fn from_wire_str(s: &str) -> Result<Self, &'static str> {
        match s {
            "ro" => Ok(Self::Ro),
            "rw" => Ok(Self::Rw),
            _ => Err("expected 'ro' or 'rw'"),
        }
    }
}

/// Encode a slice of mounts as the `HAVN_EXTRA_MOUNTS` env-var value.
/// Format: `path:mode,path:mode,...` — colon-separated within each
/// entry, comma-separated across entries. Whitespace is significant
/// (don't add any). Empty input → empty string.
///
/// Why not JSON: havn-init runs before the runtime starts and has no
/// logging stack / no serde_json dep. A trivial format keeps it
/// trivial.
#[must_use]
pub fn encode_extra_mounts(mounts: &[ExtraMount]) -> String {
    mounts
        .iter()
        .map(|m| format!("{}:{}", m.path.display(), m.mode.as_wire_str()))
        .collect::<Vec<_>>()
        .join(",")
}

/// Encode tmpfs mounts as the `HAVN_TMPFS_MOUNTS` env-var value.
/// Format: `path:size_mb,path:size_mb,...`. Mirrors `encode_extra_mounts`
/// — same delimiter rules, same JSON-free philosophy so havn-init has
/// no need for serde_json.
#[must_use]
pub fn encode_tmpfs_mounts(mounts: &[TmpfsMount]) -> String {
    mounts
        .iter()
        .map(|m| format!("{}:{}", m.path.display(), m.size_mb))
        .collect::<Vec<_>>()
        .join(",")
}

/// Inverse of [`encode_tmpfs_mounts`]. Lenient about whitespace; rejects
/// missing or non-numeric size. Used by havn-init.
pub fn decode_tmpfs_mounts(s: &str) -> Result<Vec<TmpfsMount>, String> {
    if s.trim().is_empty() {
        return Ok(Vec::new());
    }
    s.split(',')
        .map(str::trim)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| {
            let (path, size) = chunk
                .rsplit_once(':')
                .ok_or_else(|| format!("missing size_mb in {chunk:?}; expected 'path:N'"))?;
            let size_mb: u64 = size
                .parse()
                .map_err(|e| format!("{chunk:?}: size_mb {size:?} not numeric: {e}"))?;
            Ok(TmpfsMount {
                path: PathBuf::from(path),
                size_mb,
            })
        })
        .collect()
}

/// Encode seccomp syscall-name allowlist as `HAVN_SECCOMP_ALLOW_EXTRA`.
/// Comma-separated names; whitespace tolerant. The runtime is the
/// consumer (havn-init doesn't need it — seccomp is a runtime-side
/// kernel call, not a mount setup), but plumbing through env keeps
/// the data path uniform with the other capability-pack primitives.
#[must_use]
pub fn encode_seccomp_allow_extra(syscalls: &[String]) -> String {
    syscalls.join(",")
}

/// Inverse of [`encode_seccomp_allow_extra`]. Empty input → empty vec.
/// Validation that the names are real syscalls is the runtime's job
/// (against the `libc::SYS_*` constants); this just splits.
#[must_use]
pub fn decode_seccomp_allow_extra(s: &str) -> Vec<String> {
    if s.trim().is_empty() {
        return Vec::new();
    }
    s.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect()
}

/// Inverse of [`encode_extra_mounts`]. Lenient: skips empty entries,
/// trims whitespace around each. Errors on missing mode or unknown mode
/// strings. Used by havn-init to pull the mount list out of its env.
pub fn decode_extra_mounts(s: &str) -> Result<Vec<ExtraMount>, String> {
    if s.trim().is_empty() {
        return Ok(Vec::new());
    }
    s.split(',')
        .map(str::trim)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| {
            let (path, mode) = chunk.rsplit_once(':').ok_or_else(|| {
                format!("missing mode in {chunk:?}; expected 'path:ro' or 'path:rw'")
            })?;
            let mode = MountMode::from_wire_str(mode).map_err(|e| format!("{chunk:?}: {e}"))?;
            Ok(ExtraMount {
                path: PathBuf::from(path),
                mode,
            })
        })
        .collect()
}

/// Opaque handle to a spawned agent process.
///
/// Spawner implementations track per-agent state (process handle, cgroup path, …)
/// internally; consumers see only the agent ID, the OS pid and `serial`,
/// which identifies this one spawn: unlike the pid it is never reused, so
/// a handle to an earlier instance cannot act on a later one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentHandle {
    pub agent_id: AgentId,
    pub pid: u32,
    pub serial: u64,
}

impl AgentHandle {
    pub fn new(agent_id: AgentId, pid: u32) -> Self {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            agent_id,
            pid,
            serial: SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResourceStats {
    pub memory_bytes: u64,
    pub cpu_microseconds: u64,
    pub pids: u32,
}

/// How an agent's top-level process ended. Under the namespace spawner that
/// process is `havn-init`, which exits with the runtime's code, or with
/// `128 + signal` when the runtime was killed by a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentExit {
    Code(i32),
    Signal(i32),
    Unknown,
}

impl From<std::io::Result<std::process::ExitStatus>> for AgentExit {
    fn from(status: std::io::Result<std::process::ExitStatus>) -> Self {
        let Ok(status) = status else {
            return Self::Unknown;
        };
        if let Some(code) = status.code() {
            return Self::Code(code);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            if let Some(signal) = status.signal() {
                return Self::Signal(signal);
            }
        }
        Self::Unknown
    }
}

/// How an agent's process ended, with the last lines it wrote to stderr:
/// the runtime's error when it fails, say, before it connects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitReport {
    pub exit: AgentExit,
    pub stderr: Vec<String>,
}

impl ExitReport {
    pub fn new(exit: AgentExit) -> Self {
        Self {
            exit,
            stderr: Vec::new(),
        }
    }
}

/// Lines of an agent's stderr an [`ExitReport`] keeps.
const STDERR_TAIL_LINES: usize = 12;
/// Longest stderr line kept or logged; the rest of the line is dropped.
const STDERR_LINE_BYTES: usize = 1024;
/// Stderr lines of one agent logged per [`STDERR_LOG_WINDOW`]; the rest
/// are counted, and still kept for the exit.
const STDERR_LOG_LINES: usize = 120;
const STDERR_LOG_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
/// How long an exit waits for the lines the agent wrote just before it.
const STDERR_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

type StderrTail = std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>;

/// Log each line of agent `agent_id`'s stderr, keeping the last ones in
/// `tail`, until every process holding it has closed it.
async fn relay_stderr(
    agent_id: AgentId,
    stderr: impl tokio::io::AsyncRead + Unpin,
    tail: StderrTail,
) {
    let mut reader = tokio::io::BufReader::new(stderr);
    let mut line = Vec::new();
    let mut window = std::time::Instant::now();
    let (mut logged, mut skipped) = (0_usize, 0_usize);
    while let Ok(true) = next_line(&mut reader, &mut line).await {
        let text = printable(&line);
        if text.trim().is_empty() {
            continue;
        }
        // A chatty agent (an MCP server logging every request) must not
        // crowd the gateway's own lines out of the journal.
        if window.elapsed() >= STDERR_LOG_WINDOW {
            if skipped > 0 {
                tracing::warn!(agent_id = %agent_id, skipped, "agent stderr: lines not logged");
            }
            window = std::time::Instant::now();
            (logged, skipped) = (0, 0);
        }
        if logged < STDERR_LOG_LINES {
            logged += 1;
            tracing::warn!(agent_id = %agent_id, "agent stderr: {text}");
        } else {
            skipped += 1;
        }
        let mut tail = tail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(text);
    }
    if skipped > 0 {
        tracing::warn!(agent_id = %agent_id, skipped, "agent stderr: lines not logged");
    }
}

/// Read the next line of `reader` into `line`, at most
/// [`STDERR_LINE_BYTES`] of it. False at the end.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> std::io::Result<bool> {
    use tokio::io::AsyncBufReadExt as _;
    line.clear();
    let mut read = false;
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(read);
        }
        read = true;
        let newline = buf.iter().position(|&b| b == b'\n');
        let end = newline.unwrap_or(buf.len());
        let room = STDERR_LINE_BYTES.saturating_sub(line.len());
        line.extend_from_slice(&buf[..end.min(room)]);
        let used = newline.map_or(buf.len(), |i| i + 1);
        reader.consume(used);
        if newline.is_some() {
            return Ok(true);
        }
    }
}

/// `line` as text that cannot pass for other log lines or move the
/// terminal: control characters, line and paragraph separators and
/// bidirectional controls become U+FFFD.
fn printable(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8_lossy(line)
        .chars()
        .map(|c| if unprintable(c) { '\u{fffd}' } else { c })
        .collect()
}

fn unprintable(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

impl std::fmt::Display for AgentExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(code) => write!(f, "exit code {code}"),
            Self::Signal(signal) => write!(f, "signal {signal}"),
            Self::Unknown => f.write_str("unknown exit status"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum StopSignal {
    Terminate,
    Kill,
}

/// Owns a spawned child in a task that reaps it as soon as it exits, so
/// exits are observed without anyone polling. Signals go through the same
/// task: it only signals a child it has not reaped yet, so a recycled pid
/// is never hit.
///
/// Spawners start each agent as the leader of its own session, so the
/// agent's process group holds the agent and the tool processes it
/// started. Stop signals go to the whole group, and once the agent has
/// exited whatever it left in its group is killed, so tools do not
/// outlive their agent.
///
/// A child spawned with a piped stderr has it logged as the agent's, and
/// its last lines reported with the exit.
#[derive(Debug, Clone)]
pub(crate) struct ChildWatch {
    serial: u64,
    exit: tokio::sync::watch::Receiver<Option<ExitReport>>,
    signals: tokio::sync::mpsc::UnboundedSender<StopSignal>,
}

impl ChildWatch {
    pub(crate) fn start(mut child: tokio::process::Child, handle: &AgentHandle) -> Self {
        let (exit_tx, exit) = tokio::sync::watch::channel(None);
        let (signals, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let pid = child.id();
        let tail = StderrTail::default();
        let mut relay = child
            .stderr
            .take()
            .map(|stderr| tokio::spawn(relay_stderr(handle.agent_id, stderr, tail.clone())));
        tokio::spawn(async move {
            let status = loop {
                tokio::select! {
                    status = child.wait() => break status,
                    Some(signal) = requests.recv() => deliver(&mut child, signal),
                }
            };
            #[cfg(unix)]
            if let Some(pid) = pid {
                // A group number stays taken while any member is alive,
                // so this reaches only what the agent left behind; with no
                // members left it finds no group.
                signal_group(pid, libc::SIGKILL);
            }
            // What it wrote last may still be in the pipe. The relay goes
            // on after this while something it started holds the pipe.
            if let Some(relay) = relay.as_mut() {
                let _ = tokio::time::timeout(STDERR_SETTLE, relay).await;
            }
            let stderr = tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .cloned()
                .collect();
            exit_tx.send_replace(Some(ExitReport {
                exit: AgentExit::from(status),
                stderr,
            }));
        });
        Self {
            serial: handle.serial,
            exit,
            signals,
        }
    }

    pub(crate) fn belongs_to(&self, handle: &AgentHandle) -> bool {
        self.serial == handle.serial
    }

    pub(crate) fn terminate(&self) {
        let _ = self.signals.send(StopSignal::Terminate);
    }

    pub(crate) fn kill(&self) {
        let _ = self.signals.send(StopSignal::Kill);
    }

    pub(crate) async fn exited(&self) -> ExitReport {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(report) => report
                .clone()
                .unwrap_or(ExitReport::new(AgentExit::Unknown)),
            Err(_) => ExitReport::new(AgentExit::Unknown),
        }
    }
}

fn deliver(child: &mut tokio::process::Child, signal: StopSignal) {
    match signal {
        StopSignal::Terminate => {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // `pid` belongs to a child this task has not reaped, so it
                // cannot have been reused.
                if !signal_group(pid, libc::SIGTERM) {
                    // SAFETY: as above; SIGTERM is a defined signal.
                    unsafe {
                        let _ = libc::kill(pid.cast_signed(), libc::SIGTERM);
                    }
                }
            }
        }
        StopSignal::Kill => {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                signal_group(pid, libc::SIGKILL);
            }
            let _ = child.start_kill();
        }
    }
}

/// Send `signal` to the process group `pid` leads. False when there is no
/// such group, e.g. a child that is not a group leader.
#[cfg(unix)]
fn signal_group(pid: u32, signal: libc::c_int) -> bool {
    // 0 and 1 would name the caller's own group and init.
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 1 {
        return false;
    }
    // SAFETY: kill with a negative pid signals that process group only.
    unsafe { libc::kill(-pid, signal) == 0 }
}

#[async_trait]
pub trait AgentSpawner: Send + Sync + std::fmt::Debug {
    /// Spawn an agent process; returns a handle for later lifecycle calls.
    async fn spawn(&self, config: &AgentSpawnConfig, policy: &Policy) -> Result<AgentHandle>;

    /// Stop an agent and release what the spawner holds for it. SIGTERM,
    /// then SIGKILL after a grace period (5 seconds for the subprocess
    /// spawner; the namespace spawner adds a `cgroup.kill` backstop for the
    /// whole subtree). Also the cleanup step for an agent that has already
    /// exited on its own.
    async fn stop(&self, handle: &AgentHandle) -> Result<()>;

    /// Resolve once the agent's process has exited. `NotFound` when the
    /// spawner no longer tracks this process (stopped, or replaced by a
    /// later spawn).
    async fn wait(&self, handle: &AgentHandle) -> Result<ExitReport>;

    /// Whether processes of `agent_id` may still run: it is tracked, or a
    /// stop left processes behind (the cleanup is tried again first).
    async fn lingers(&self, _agent_id: AgentId) -> bool {
        false
    }

    /// Kill agent processes left behind by a previous gateway run; returns
    /// how many agents were found. Called once at gateway startup.
    async fn reap_orphans(&self) -> Result<usize> {
        Ok(0)
    }

    /// Read current resource usage. Returns zeroes for backends that don't track it.
    async fn stats(&self, handle: &AgentHandle) -> Result<ResourceStats>;
}

pub type Result<T, E = SpawnerError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SpawnerError {
    #[error("isolation primitive unavailable: {0}")]
    IsolationUnavailable(String),
    #[error("policy violation: {0}")]
    PolicyViolation(String),
    #[error("spawn failed: {0}")]
    Spawn(String),
    #[error("agent not found: {0}")]
    NotFound(AgentId),
    #[error("not yet implemented: {0}")]
    NotImplemented(&'static str),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn stderr_lines_cannot_move_the_terminal_or_reorder_text() {
        let line = "a\u{1b}[2Jb\u{202e}c\u{2028}d\te\r".as_bytes();
        assert_eq!(printable(line), "a\u{fffd}[2Jb\u{fffd}c\u{fffd}d\te");
    }

    fn gateway_env(name: &str) -> Option<OsString> {
        match name {
            "PATH" => Some("/usr/bin".into()),
            "RUST_LOG" => Some("info".into()),
            "HAVN_AGE_KEY" => Some("master-passphrase".into()),
            "OPENROUTER_API_KEY" => Some("sk-or-secret".into()),
            "OPENAI_API_KEY" => Some("sk-openai-secret".into()),
            _ => None,
        }
    }

    #[test]
    fn agent_environment_keeps_only_allowlisted_variables() {
        let env = agent_environment(gateway_env);
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["PATH", "RUST_LOG"]);
    }

    #[test]
    fn a_database_in_the_workspace_moves_out_of_it_once() {
        let root = tempfile::tempdir().unwrap();
        let (workspace, database) = (root.path().join("workspace"), root.path().join("db"));
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("agent.db"), "main").unwrap();
        std::fs::write(workspace.join("agent.db-wal"), "wal").unwrap();
        std::fs::write(workspace.join("notes.md"), "kept").unwrap();

        move_database(&workspace, &database).unwrap();

        assert_eq!(
            std::fs::read_to_string(database.join("agent.db")).unwrap(),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db-wal")).unwrap(),
            "wal"
        );
        assert!(!workspace.join("agent.db").is_file());
        assert!(!workspace.join("agent.db-wal").exists());
        assert!(workspace.join("notes.md").exists());
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&database).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }

        // A release from before finds a directory where its database was,
        // and does not start the agent with an empty one.
        assert!(workspace.join("agent.db").is_dir());

        // What the agent puts there afterwards is its own file: the
        // database is not replaced by it.
        std::fs::remove_dir(workspace.join("agent.db")).unwrap();
        std::fs::write(workspace.join("agent.db"), "planted").unwrap();
        move_database(&workspace, &database).unwrap();
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db")).unwrap(),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.join("agent.db")).unwrap(),
            "planted"
        );
    }

    #[test]
    fn a_copy_whose_original_went_becomes_the_database() {
        let root = tempfile::tempdir().unwrap();
        let (workspace, database) = (root.path().join("workspace"), root.path().join("db"));
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&database).unwrap();
        // Cut short after the original was removed, before the copy was
        // named.
        std::fs::write(database.join("agent.db.part"), "main").unwrap();
        move_database(&workspace, &database).unwrap();
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db")).unwrap(),
            "main"
        );
        assert!(!database.join("agent.db.part").exists());
    }

    #[test]
    fn a_database_with_another_name_is_copied_not_moved() {
        use std::os::unix::fs::MetadataExt as _;
        let root = tempfile::tempdir().unwrap();
        let (workspace, database) = (root.path().join("workspace"), root.path().join("db"));
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("agent.db"), "main").unwrap();
        // A name the agent kept, to reach the database once it moved.
        std::fs::hard_link(workspace.join("agent.db"), workspace.join("keep")).unwrap();

        move_database(&workspace, &database).unwrap();

        let moved = database.join("agent.db");
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "main");
        assert_eq!(std::fs::metadata(&moved).unwrap().nlink(), 1);
        assert_ne!(
            std::fs::metadata(&moved).unwrap().ino(),
            std::fs::metadata(workspace.join("keep")).unwrap().ino()
        );
        assert!(workspace.join("agent.db").is_dir());
        assert!(!database.join("agent.db.part").exists());
    }

    #[test]
    fn a_move_cut_short_is_finished_and_links_stay() {
        let root = tempfile::tempdir().unwrap();
        let (workspace, database) = (root.path().join("workspace"), root.path().join("db"));
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&database).unwrap();
        // The log moved, the main file did not.
        std::fs::write(database.join("agent.db-wal"), "wal").unwrap();
        std::fs::write(workspace.join("agent.db"), "main").unwrap();
        move_database(&workspace, &database).unwrap();
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db")).unwrap(),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(database.join("agent.db-wal")).unwrap(),
            "wal"
        );

        let other = tempfile::tempdir().unwrap();
        let (workspace, database) = (other.path().join("workspace"), other.path().join("db"));
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(other.path().join("secret"), "host file").unwrap();
        std::os::unix::fs::symlink(other.path().join("secret"), workspace.join("agent.db"))
            .unwrap();
        move_database(&workspace, &database).unwrap();
        assert!(!database.join("agent.db").exists());
        assert!(
            std::fs::symlink_metadata(workspace.join("agent.db"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn tool_mounts_are_present_directories_only() {
        let root = tempfile::tempdir().unwrap();
        for dir in [
            "etc/alternatives",
            "etc/java-25-openjdk",
            "etc/python3",
            "etc/python3.12",
            "etc/python3-app",
            "etc/java-a,b",
            "etc/ssl/private",
            "var/lib/texmf",
        ] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        std::fs::write(root.path().join("etc/python3-file"), "").unwrap();
        std::os::unix::fs::symlink(root.path().join("etc/ssl"), root.path().join("etc/fonts"))
            .unwrap();
        let mounts = tool_mounts(root.path());
        let paths: Vec<&Path> = mounts.iter().map(|m| m.path.as_path()).collect();
        assert_eq!(
            paths,
            [
                Path::new("/etc/alternatives"),
                Path::new("/etc/python3"),
                Path::new("/var/lib/texmf"),
                Path::new("/etc/java-25-openjdk"),
                Path::new("/etc/python3.12"),
            ]
        );
        assert!(mounts.iter().all(|m| m.mode == MountMode::Ro));
    }

    #[test]
    fn operator_mounts_win_over_tool_mounts() {
        let root = tempfile::tempdir().unwrap();
        for dir in ["etc/alternatives", "etc/fonts"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let operator = [
            ExtraMount {
                path: PathBuf::from("/etc/alternatives"),
                mode: MountMode::Rw,
            },
            ExtraMount {
                path: PathBuf::from("/opt/havn/pack"),
                mode: MountMode::Ro,
            },
        ];
        let mounts = agent_mounts(root.path(), &operator);
        let listed: Vec<(&Path, MountMode)> =
            mounts.iter().map(|m| (m.path.as_path(), m.mode)).collect();
        assert_eq!(
            listed,
            [
                (Path::new("/etc/fonts"), MountMode::Ro),
                (Path::new("/etc/alternatives"), MountMode::Rw),
                (Path::new("/opt/havn/pack"), MountMode::Ro),
            ]
        );
    }

    #[test]
    fn extra_mounts_codec_round_trip() {
        let mounts = vec![
            ExtraMount {
                path: PathBuf::from("/opt/havn/playwright-cli"),
                mode: MountMode::Ro,
            },
            ExtraMount {
                path: PathBuf::from("/opt/havn/shared-state"),
                mode: MountMode::Rw,
            },
        ];
        let wire = encode_extra_mounts(&mounts);
        assert_eq!(
            wire,
            "/opt/havn/playwright-cli:ro,/opt/havn/shared-state:rw"
        );
        let decoded = decode_extra_mounts(&wire).expect("decode");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].path, mounts[0].path);
        assert_eq!(decoded[0].mode, MountMode::Ro);
        assert_eq!(decoded[1].mode, MountMode::Rw);
    }

    #[test]
    fn extra_mounts_codec_empty_input() {
        assert!(decode_extra_mounts("").expect("ok").is_empty());
        assert!(decode_extra_mounts("   ").expect("ok").is_empty());
        assert_eq!(encode_extra_mounts(&[]), "");
    }

    #[test]
    fn extra_mounts_codec_lenient_whitespace_and_blanks() {
        // Spawner should never emit these but havn-init must not panic.
        let r = decode_extra_mounts(" /a:ro , ,/b:rw ").expect("ok");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].path, PathBuf::from("/a"));
        assert_eq!(r[1].path, PathBuf::from("/b"));
    }

    #[test]
    fn extra_mounts_codec_missing_mode_errors() {
        assert!(decode_extra_mounts("/no-mode").is_err());
    }

    #[test]
    fn extra_mounts_codec_unknown_mode_errors() {
        assert!(decode_extra_mounts("/p:rwx").is_err());
        assert!(decode_extra_mounts("/p:RO").is_err());
    }

    #[test]
    fn tmpfs_mounts_codec_round_trip() {
        let mounts = vec![
            TmpfsMount {
                path: PathBuf::from("/dev/shm"),
                size_mb: 1024,
            },
            TmpfsMount {
                path: PathBuf::from("/tmp/scratch"),
                size_mb: 64,
            },
        ];
        let wire = encode_tmpfs_mounts(&mounts);
        assert_eq!(wire, "/dev/shm:1024,/tmp/scratch:64");
        let decoded = decode_tmpfs_mounts(&wire).expect("decode");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].path, PathBuf::from("/dev/shm"));
        assert_eq!(decoded[0].size_mb, 1024);
    }

    #[test]
    fn tmpfs_mounts_codec_empty() {
        assert!(decode_tmpfs_mounts("").expect("ok").is_empty());
        assert!(decode_tmpfs_mounts("   ").expect("ok").is_empty());
        assert_eq!(encode_tmpfs_mounts(&[]), "");
    }

    #[test]
    fn tmpfs_mounts_codec_rejects_missing_size() {
        assert!(decode_tmpfs_mounts("/dev/shm").is_err());
    }

    #[test]
    fn tmpfs_mounts_codec_rejects_non_numeric_size() {
        assert!(decode_tmpfs_mounts("/dev/shm:huge").is_err());
    }

    #[test]
    fn seccomp_allow_extra_codec_round_trip() {
        let names = vec!["pivot_root".into(), "userfaultfd".into()];
        let wire = encode_seccomp_allow_extra(&names);
        assert_eq!(wire, "pivot_root,userfaultfd");
        let decoded = decode_seccomp_allow_extra(&wire);
        assert_eq!(decoded, names);
    }

    #[test]
    fn seccomp_allow_extra_codec_handles_whitespace_and_blanks() {
        let decoded = decode_seccomp_allow_extra(" pivot_root ,, userfaultfd ");
        assert_eq!(decoded, vec!["pivot_root", "userfaultfd"]);
    }

    #[test]
    fn extra_mounts_codec_handles_path_with_colon() {
        // rsplit_once means a path component containing ':' is supported
        // — the LAST colon separates mode. Unusual but possible (a
        // pack pinning a versioned dir like /opt/havn/foo:1.2.3).
        let r = decode_extra_mounts("/opt/havn/foo:1.2.3:ro").expect("ok");
        assert_eq!(r[0].path, PathBuf::from("/opt/havn/foo:1.2.3"));
        assert_eq!(r[0].mode, MountMode::Ro);
    }
}
