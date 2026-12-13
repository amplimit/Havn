//! What each reply changed in the workspace, so that it can be put back
//! when its message is edited or it is written again (issue #441).
//!
//! The workspace is compared with what it was last known to be before a
//! turn's first call of a tool that may write, and when the turn ends; what
//! differs then is the turn's, whatever changed it. Only files that differ
//! are read. When several turns use tools at once, what changes is laid on
//! each, as uncertain. Contents go in the agent's database, where its tools
//! do not reach (the runtime itself cannot write outside the workspace).

use std::collections::{BTreeMap, HashMap};
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use havn_db::agent::files::{self, Change, State};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sqlx::SqlitePool;
use tracing::{debug, warn};

use crate::dreaming::folder_in;

/// Largest file whose content is kept.
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// What the contents kept may take in all, as stored.
const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// Files a workspace may have to be followed at all.
const MAX_FILES: usize = 20_000;
/// Folders deep they are looked for.
const MAX_DEPTH: usize = 64;
/// Days a change is kept.
const KEPT_DAYS: u32 = 30;
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);
/// What one transaction writes at most, so that others do not wait long.
const BATCH_FILES: usize = 64;
const BATCH_BYTES: usize = 4 * 1024 * 1024;
/// Files a dialog lists.
const MAX_TOLD: usize = 500;
/// Folders made again from other files, and the agent's own, wherever they
/// are; one that says so (`CACHEDIR.TAG`) is left out too.
const LEFT_OUT: [&str; 7] = [
    ".git",
    ".havn",
    ".cache",
    ".venv",
    "venv",
    "node_modules",
    "__pycache__",
];
/// Tools that change nothing in the workspace. Any other may.
const READING: [&str; 22] = [
    "agent_query",
    "ask_choice",
    "conversation_search",
    "file_find",
    "file_read",
    "file_search",
    "memory_forget",
    "memory_remember",
    "memory_search",
    "page_forget",
    "page_read",
    "page_write",
    "schedule",
    "secret_request",
    "send_file",
    "set_timezone",
    "transcribe",
    "view_image",
    "watch_video",
    "web_fetch",
    "web_search",
    // What a subagent's own tools do is looked at as they run.
    "subagent_spawn",
];

type Changes = BTreeMap<String, Change>;

/// The workspace as last looked at.
#[derive(Debug, Default)]
struct Known {
    /// By path: the stamp and the state. `None` until read from the
    /// database.
    states: Option<BTreeMap<String, (String, State)>>,
    bytes: u64,
    swept: Option<Instant>,
}

/// Follows what changes in a workspace.
#[derive(Debug)]
pub struct Files {
    workspace: PathBuf,
    pool: SqlitePool,
    known: tokio::sync::Mutex<Known>,
    /// The turns using tools now, and what changed since each began.
    active: std::sync::Mutex<HashMap<u64, Changes>>,
    next: std::sync::atomic::AtomicU64,
}

/// The agent's workspace; unset in tests of other modules, where nothing is
/// followed.
static FILES: OnceLock<Arc<Files>> = OnceLock::new();

pub fn follow(workspace: PathBuf, pool: SqlitePool) {
    let _ = FILES.set(Arc::new(Files::new(workspace, pool)));
}

pub fn files() -> Option<Arc<Files>> {
    FILES.get().cloned()
}

/// A turn, from its first tool that may write to its end.
#[derive(Debug)]
pub struct Turn {
    files: Arc<Files>,
    /// Its key in [`Files::active`], once it began; `None` when what it
    /// changes cannot be told.
    began: tokio::sync::OnceCell<Option<u64>>,
}

impl Turn {
    pub fn new(files: Arc<Files>) -> Arc<Self> {
        Arc::new(Self {
            files,
            began: tokio::sync::OnceCell::new(),
        })
    }

    async fn begin(&self) {
        self.began
            .get_or_init(|| async {
                self.files
                    .begin()
                    .await
                    .inspect_err(|e| warn!(error = %e, "what this turn changes is not followed"))
                    .ok()
            })
            .await;
    }

    /// What changed since it began.
    pub async fn end(&self) -> Vec<Change> {
        let Some(Some(key)) = self.began.get() else {
            return Vec::new();
        };
        self.files.end(*key).await.unwrap_or_else(|e| {
            warn!(error = %e, "what this turn changed is not known");
            Vec::new()
        })
    }
}

impl Drop for Turn {
    // One cut short leaves nothing to be laid on.
    fn drop(&mut self) {
        if let Some(Some(key)) = self.began.get() {
            self.files.active().remove(key);
        }
    }
}

tokio::task_local! {
    /// The turn whose tools run.
    pub static TURN: Arc<Turn>;
}

/// Run `turn`, a loop of tools, as a turn of its own unless it runs in one
/// (a subagent's): what it changes is not laid on another.
pub async fn within<T>(turn: impl Future<Output = T>) -> T {
    match files() {
        Some(files) if TURN.try_with(|_| ()).is_err() => TURN.scope(Turn::new(files), turn).await,
        _ => turn.await,
    }
}

/// Before tool `name` runs: the turn begins with its first that may write.
pub async fn before(name: &str) {
    if READING.contains(&name) {
        return;
    }
    if let Ok(turn) = TURN.try_with(Arc::clone) {
        turn.begin().await;
    }
}

/// A file seen on a walk.
#[derive(Debug, Clone)]
struct Seen {
    path: String,
    stamp: String,
    mode: u32,
    len: u64,
}

/// Every file of `root`, not through links, but for [`LEFT_OUT`].
fn walk(root: &Path) -> anyhow::Result<Vec<Seen>> {
    let mut found = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((folder, at, depth)) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            // Gone since it was listed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && depth > 0 => continue,
            Err(e) => return Err(e).with_context(|| format!("listing {}", folder.display())),
        };
        if depth > 0 && folder.join("CACHEDIR.TAG").is_file() {
            continue;
        }
        for entry in entries {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let path = if at.is_empty() {
                name.clone()
            } else {
                format!("{at}/{name}")
            };
            if meta.is_dir() {
                if !LEFT_OUT.contains(&name.as_str()) && depth < MAX_DEPTH {
                    folders.push((entry.path(), path, depth + 1));
                }
            } else if meta.is_file() {
                if found.len() == MAX_FILES {
                    return Err(anyhow!("the workspace has over {MAX_FILES} files"));
                }
                found.push(Seen {
                    path,
                    stamp: stamp(&meta),
                    mode: meta.mode() & 0o777,
                    len: meta.len(),
                });
            }
        }
    }
    Ok(found)
}

fn stamp(meta: &std::fs::Metadata) -> String {
    format!(
        "{}:{}.{}:{}.{}:{}",
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.ino()
    )
}

/// Open `path` of `workspace` to read, not through a link nor waiting on
/// what is not a file.
fn open(workspace: &Path, path: &str) -> std::io::Result<std::fs::File> {
    let (folder, name) = folder_in(workspace, path, false)?;
    // SAFETY: an open folder and a valid C string.
    let fd = unsafe {
        libc::openat(
            folder.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a file"));
    }
    Ok(file)
}

/// What was read of a file: its hash, and the content as it is kept.
struct Content {
    hash: String,
    data: Vec<u8>,
}

/// The content of `seen`; `None` when it is too large to keep.
fn read(workspace: &Path, seen: &Seen) -> std::io::Result<Option<Content>> {
    if seen.len > MAX_FILE_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    open(workspace, &seen.path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Ok(None);
    }
    let hash = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut packed = flate2::write::DeflateEncoder::new(vec![1], flate2::Compression::fast());
    packed.write_all(&bytes)?;
    let packed = packed.finish()?;
    let data = if packed.len() <= bytes.len() {
        packed
    } else {
        let mut plain = vec![0];
        plain.append(&mut bytes);
        plain
    };
    Ok(Some(Content { hash, data }))
}

/// A content as [`read`] kept it.
fn unpacked(data: &[u8]) -> std::io::Result<Vec<u8>> {
    match data.split_first() {
        Some((0, plain)) => Ok(plain.to_vec()),
        Some((1, packed)) => {
            let mut bytes = Vec::new();
            flate2::read::DeflateDecoder::new(packed)
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        }
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

/// Put `content`, with `mode`, at `path` of `workspace`, or take away what
/// is there: not through a link, and whole or not at all.
fn put(workspace: &Path, path: &str, content: Option<(&[u8], u32)>) -> std::io::Result<()> {
    let (folder, name) = folder_in(workspace, path, content.is_some())?;
    let at = folder.as_raw_fd();
    let checked = |done: libc::c_int| {
        if done == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    };
    let Some((body, mode)) = content else {
        // SAFETY: an open folder and a valid C string.
        return checked(unsafe { libc::unlinkat(at, name.as_ptr(), 0) });
    };
    let next = std::ffi::CString::new(format!(".havn-{}", uuid::Uuid::now_v7().simple()))
        .map_err(std::io::Error::other)?;
    // SAFETY: an open folder and a valid C string.
    let fd = unsafe {
        libc::openat(
            at,
            next.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    let mut out = unsafe { std::fs::File::from_raw_fd(fd) };
    let written = out
        .write_all(body)
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt as _;
            out.set_permissions(std::fs::Permissions::from_mode(mode))
        })
        .and_then(|()| out.sync_all())
        // SAFETY: an open folder and valid C strings.
        .and_then(|()| checked(unsafe { libc::renameat(at, next.as_ptr(), at, name.as_ptr()) }));
    if written.is_err() {
        // SAFETY: as above; a failure is ignored.
        unsafe { libc::unlinkat(at, next.as_ptr(), 0) };
    }
    written
}

/// A file that replies changed, as the dialog that asks tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Told {
    pub path: String,
    /// What the replies did to it: `added`, `changed` or `deleted`.
    pub did: &'static str,
    /// What it is now, to be given back with the answer.
    pub now: String,
    /// What it was is kept.
    pub restorable: bool,
    /// Why it is not put back unless chosen: `not_kept`, `uncertain` (others
    /// used their tools meanwhile), `between` (something else changed it
    /// between two of the replies) or `since` (it was changed after them).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
}

/// What several changes of one path come to.
#[derive(Debug, Clone)]
struct Net {
    before: State,
    after: State,
    certain: bool,
    /// Something else changed it between two of them.
    between: bool,
}

fn net(changes: impl IntoIterator<Item = Change>) -> BTreeMap<String, Net> {
    let mut all: BTreeMap<String, Net> = BTreeMap::new();
    for c in changes {
        match all.entry(c.path) {
            std::collections::btree_map::Entry::Vacant(new) => {
                new.insert(Net {
                    before: c.before,
                    after: c.after,
                    certain: c.certain,
                    between: false,
                });
            }
            std::collections::btree_map::Entry::Occupied(mut old) => {
                let old = old.get_mut();
                old.between |= old.after != c.before;
                old.certain &= c.certain;
                old.after = c.after;
            }
        }
    }
    all
}

/// What putting files back came to.
#[derive(Debug, Serialize)]
pub struct Restored {
    /// To undo it by; `None` when nothing was put back.
    pub id: Option<String>,
    pub restored: Vec<String>,
    /// Changed since they were shown, or could not be written.
    pub skipped: Vec<String>,
}

impl Files {
    pub fn new(workspace: PathBuf, pool: SqlitePool) -> Self {
        Self {
            workspace,
            pool,
            known: tokio::sync::Mutex::default(),
            active: std::sync::Mutex::default(),
            next: std::sync::atomic::AtomicU64::default(),
        }
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Changes>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn begin(&self) -> anyhow::Result<u64> {
        let mut known = self.known.lock().await;
        self.look(&mut known).await?;
        let key = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.active().insert(key, Changes::new());
        Ok(key)
    }

    async fn end(&self, key: u64) -> anyhow::Result<Vec<Change>> {
        let mut known = self.known.lock().await;
        let looked = self.look(&mut known).await;
        let changes = self.active().remove(&key).unwrap_or_default();
        looked?;
        Ok(changes
            .into_values()
            .filter(|c| c.before != c.after)
            .collect())
    }

    /// Compare the workspace with what is known of it, and lay what differs
    /// on the turns using tools.
    async fn look(&self, known: &mut Known) -> anyhow::Result<()> {
        let changed = self.differences(known).await?;
        self.lay(&changed);
        Ok(())
    }

    fn lay(&self, changed: &[Change]) {
        let mut active = self.active();
        let certain = active.len() == 1;
        for laid in active.values_mut() {
            for c in changed {
                match laid.entry(c.path.clone()) {
                    std::collections::btree_map::Entry::Vacant(new) => {
                        new.insert(Change {
                            certain,
                            ..c.clone()
                        });
                    }
                    std::collections::btree_map::Entry::Occupied(mut old) => {
                        let old = old.get_mut();
                        // Not as it left it: files put back meanwhile.
                        old.certain &= certain && old.after == c.before;
                        old.after = c.after.clone();
                    }
                }
            }
        }
    }

    /// What in the workspace differs from what is known, which it becomes.
    async fn differences(&self, known: &mut Known) -> anyhow::Result<Vec<Change>> {
        if known.states.is_none() {
            let states = files::states(&self.pool).await?;
            known.states = Some(states.into_iter().map(|(p, s, t)| (p, (s, t))).collect());
            known.bytes = files::bytes_kept(&self.pool).await?;
        }
        if known.swept.is_none_or(|t| t.elapsed() > SWEEP_EVERY) {
            self.sweep(known).await?;
        }
        let root = self.workspace.clone();
        let seen = tokio::task::spawn_blocking(move || walk(&root)).await??;
        let states = known.states.get_or_insert_default();
        let there: std::collections::HashSet<&str> = seen.iter().map(|s| s.path.as_str()).collect();
        let gone: Vec<String> = states
            .keys()
            .filter(|path| !there.contains(path.as_str()))
            .cloned()
            .collect();
        let mut differ: Vec<Seen> = seen
            .iter()
            .filter(|s| {
                states
                    .get(&s.path)
                    .is_none_or(|(stamp, _)| *stamp != s.stamp)
            })
            .cloned()
            .collect();
        // Small ones first, should not all find room.
        differ.sort_by_key(|s| s.len);

        let mut changed = Vec::new();
        let (tell, mut told) = tokio::sync::mpsc::channel(8);
        let root = self.workspace.clone();
        let reading = tokio::task::spawn_blocking(move || {
            for seen in differ {
                let content = read(&root, &seen);
                if tell.blocking_send((seen, content)).is_err() {
                    break;
                }
            }
        });
        let mut batch = Vec::new();
        let mut size = 0;
        loop {
            let next = told.recv().await;
            let last = next.is_none();
            if let Some((seen, content)) = next {
                size += content
                    .as_ref()
                    .ok()
                    .and_then(Option::as_ref)
                    .map_or(0, |c| c.data.len());
                batch.push((seen, content));
            }
            if last || batch.len() >= BATCH_FILES || size >= BATCH_BYTES {
                self.keep(known, std::mem::take(&mut batch), &mut changed)
                    .await?;
                size = 0;
            }
            if last {
                break;
            }
        }
        reading.await?;

        if !gone.is_empty() {
            let mut tx = self.pool.begin().await?;
            for path in &gone {
                files::set_state(&mut tx, path, "", &State::Absent).await?;
            }
            tx.commit().await?;
            let states = known.states.get_or_insert_default();
            for path in gone {
                if let Some((_, before)) = states.remove(&path) {
                    changed.push(Change {
                        path,
                        before,
                        after: State::Absent,
                        certain: true,
                    });
                }
            }
        }
        Ok(changed)
    }

    /// Take in files that differ, with what was read of them.
    async fn keep(
        &self,
        known: &mut Known,
        batch: Vec<(Seen, std::io::Result<Option<Content>>)>,
        changed: &mut Vec<Change>,
    ) -> anyhow::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let coming: usize = batch
            .iter()
            .filter_map(|(_, c)| c.as_ref().ok()?.as_ref())
            .map(|c| c.data.len())
            .sum();
        if known.bytes + coming as u64 > MAX_BYTES {
            self.sweep(known).await?;
        }
        let mut taken = Vec::new();
        let mut bytes = known.bytes;
        let mut tx = self.pool.begin().await?;
        for (seen, content) in batch {
            let unkept = || State::Unkept {
                stamp: seen.stamp.clone(),
            };
            let state = match content {
                Ok(Some(content)) => {
                    let there = files::has_content(&mut tx, &content.hash).await?;
                    let more = if there { 0 } else { content.data.len() as u64 };
                    if bytes + more > MAX_BYTES {
                        unkept()
                    } else {
                        if !there {
                            files::keep_content(&mut tx, &content.hash, &content.data).await?;
                            bytes += more;
                        }
                        State::Kept {
                            mode: seen.mode,
                            hash: content.hash,
                        }
                    }
                }
                Ok(None) => unkept(),
                // Gone since the walk: the next one says so.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    debug!(path = %seen.path, error = %e, "a file of the workspace cannot be read");
                    unkept()
                }
            };
            files::set_state(&mut tx, &seen.path, &seen.stamp, &state).await?;
            taken.push((seen, state));
        }
        tx.commit().await?;
        known.bytes = bytes;
        let states = known.states.get_or_insert_default();
        for (seen, state) in taken {
            let before = states
                .insert(seen.path.clone(), (seen.stamp, state.clone()))
                .map_or(State::Absent, |(_, before)| before);
            if before != state {
                changed.push(Change {
                    path: seen.path,
                    before,
                    after: state,
                    certain: true,
                });
            }
        }
        Ok(())
    }

    async fn sweep(&self, known: &mut Known) -> anyhow::Result<()> {
        files::sweep(&self.pool, KEPT_DAYS).await?;
        known.bytes = files::bytes_kept(&self.pool).await?;
        known.swept = Some(Instant::now());
        Ok(())
    }

    /// What the turns of `chat` from `turn` on changed and is not as it was
    /// before them.
    pub async fn told(&self, chat: &str, turn: &str) -> anyhow::Result<Vec<Told>> {
        let (all, known) = self.changed_from(chat, turn).await?;
        let states = known.states.as_ref();
        let mut told = Vec::new();
        for (path, net) in all {
            let now = states
                .and_then(|s| s.get(&path))
                .map_or(&State::Absent, |(_, state)| state);
            if *now == net.before {
                continue;
            }
            let restorable = self.can_put(&net.before).await?;
            let why = if !restorable || matches!(now, State::Unkept { .. }) {
                Some("not_kept")
            } else if *now != net.after {
                Some("since")
            } else if net.between {
                Some("between")
            } else if !net.certain {
                Some("uncertain")
            } else {
                None
            };
            told.push(Told {
                did: match (&net.before, &net.after) {
                    (State::Absent, _) => "added",
                    (_, State::Absent) => "deleted",
                    _ => "changed",
                },
                now: now.to_string(),
                restorable,
                why,
                path,
            });
            if told.len() == MAX_TOLD {
                break;
            }
        }
        Ok(told)
    }

    async fn changed_from(
        &self,
        chat: &str,
        turn: &str,
    ) -> anyhow::Result<(BTreeMap<String, Net>, tokio::sync::MutexGuard<'_, Known>)> {
        let mut known = self.known.lock().await;
        let mut changes = Vec::new();
        for turn in files::leaving(&self.pool, chat, turn)
            .await?
            .unwrap_or_default()
        {
            changes.extend(files::changes_of(&self.pool, chat, &turn).await?);
        }
        if !changes.is_empty() {
            self.look(&mut known).await?;
        }
        Ok((net(changes), known))
    }

    async fn can_put(&self, state: &State) -> anyhow::Result<bool> {
        Ok(match state {
            State::Absent => true,
            State::Kept { hash, .. } => {
                let mut db = self.pool.acquire().await?;
                files::has_content(&mut db, hash).await?
            }
            State::Unkept { .. } => false,
        })
    }

    /// Put the files in `chosen` (a path, and what it was shown to be now)
    /// back to what they were before the turns of `chat` from `turn` on.
    pub async fn restore(
        &self,
        chat: &str,
        turn: &str,
        chosen: Vec<(String, String)>,
    ) -> anyhow::Result<Restored> {
        let (mut all, mut known) = self.changed_from(chat, turn).await?;
        let mut skipped = Vec::new();
        let mut wanted = Vec::new();
        for (path, shown) in chosen {
            match (all.remove(&path), shown.parse::<State>()) {
                (Some(net), Ok(now)) => wanted.push((path, now, net.before)),
                _ => skipped.push(path),
            }
        }
        self.put_back(&mut known, chat, wanted, skipped).await
    }

    /// Undo restore `id` of `chat`, but for files changed since.
    pub async fn undo(&self, chat: &str, id: &str) -> anyhow::Result<Restored> {
        let mut known = self.known.lock().await;
        let wanted = files::changes_of(&self.pool, chat, id)
            .await?
            .into_iter()
            .map(|c| (c.path, c.after, c.before))
            .collect();
        self.look(&mut known).await?;
        let done = self.put_back(&mut known, chat, wanted, Vec::new()).await?;
        files::forget(&self.pool, chat, id).await?;
        Ok(done)
    }

    /// Put each of `wanted` (a path, what it must be now, and what it is to
    /// be) back, and record it.
    async fn put_back(
        &self,
        known: &mut Known,
        chat: &str,
        wanted: Vec<(String, State, State)>,
        mut skipped: Vec<String>,
    ) -> anyhow::Result<Restored> {
        let mut restored = Vec::new();
        for (path, now, to) in wanted {
            let (stamp, is) = known
                .states
                .as_ref()
                .and_then(|s| s.get(&path))
                .cloned()
                .unwrap_or((String::new(), State::Absent));
            let content = match &to {
                State::Kept { mode, hash } => files::content(&self.pool, hash)
                    .await?
                    .map(|data| Some((data, *mode))),
                State::Absent => Some(None),
                State::Unkept { .. } => None,
            };
            let (true, Some(content)) = (is == now, content) else {
                skipped.push(path);
                continue;
            };
            let root = self.workspace.clone();
            let file = path.clone();
            let done = tokio::task::spawn_blocking(move || {
                // Still what was just looked at.
                let there = std::fs::symlink_metadata(root.join(&file));
                let same = match there {
                    Ok(meta) => meta.is_file() && self::stamp(&meta) == stamp,
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound && stamp.is_empty(),
                };
                if !same {
                    return Err(std::io::Error::other("it changed meanwhile"));
                }
                let content = content
                    .map(|(data, mode)| unpacked(&data).map(|body| (body, mode)))
                    .transpose()?;
                put(
                    &root,
                    &file,
                    content
                        .as_ref()
                        .map(|(body, mode)| (body.as_slice(), *mode)),
                )
            })
            .await?;
            match done {
                Ok(()) => restored.push(path),
                Err(e) => {
                    warn!(%path, error = %e, "a file was not put back");
                    skipped.push(path);
                }
            }
        }
        // What is put back is not laid on the turns using tools.
        let (changes, others): (Vec<Change>, Vec<Change>) = self
            .differences(known)
            .await?
            .into_iter()
            .partition(|c| restored.contains(&c.path));
        self.lay(&others);
        let id = if changes.is_empty() {
            None
        } else {
            let id = uuid::Uuid::now_v7().to_string();
            files::record(&self.pool, chat, &id, &changes).await?;
            Some(id)
        };
        Ok(Restored {
            id,
            restored,
            skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use havn_db::agent::connect_in_memory;
    use havn_db::agent::conversations::{self, Role};

    struct Case {
        root: tempfile::TempDir,
        files: Arc<Files>,
        chat: String,
    }

    impl Case {
        async fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let pool = connect_in_memory().await.unwrap();
            let chat = conversations::chat_for(&pool, "web", None, "hi")
                .await
                .unwrap();
            let files = Arc::new(Files::new(root.path().to_path_buf(), pool));
            Self { root, files, chat }
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn text(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.root.path().join(path)).ok()
        }

        /// A message and its reply, which does `work`: their turns.
        async fn reply(&self, work: impl FnOnce(&Self)) -> (String, String) {
            let pool = &self.files.pool;
            let asked = conversations::record_in_chat(pool, &self.chat, Role::User, "do")
                .await
                .unwrap()
                .unwrap();
            let turn = Turn::new(Arc::clone(&self.files));
            turn.begin().await;
            work(self);
            let changes = turn.end().await;
            let reply = conversations::record_reply(pool, &self.chat, &asked, "done")
                .await
                .unwrap()
                .unwrap();
            files::record(pool, &self.chat, &reply, &changes)
                .await
                .unwrap();
            (asked, reply)
        }

        async fn told(&self, turn: &str) -> Vec<(String, &'static str, Option<&'static str>)> {
            let told = self.files.told(&self.chat, turn).await.unwrap();
            told.into_iter().map(|t| (t.path, t.did, t.why)).collect()
        }

        async fn restore_all(&self, turn: &str) -> Restored {
            let told = self.files.told(&self.chat, turn).await.unwrap();
            let chosen = told.into_iter().map(|t| (t.path, t.now)).collect();
            self.files.restore(&self.chat, turn, chosen).await.unwrap()
        }
    }

    #[tokio::test]
    async fn what_replies_changed_is_told_put_back_and_put_back_again() {
        use std::os::unix::fs::PermissionsExt as _;
        let case = Case::new().await;
        case.write("kept.txt", "kept");
        case.write("run.sh", "one");
        case.write("docs/old.md", "old");
        let run = case.root.path().join("run.sh");
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (_, first) = case.reply(|_| {}).await;
        assert!(case.told(&first).await.is_empty());
        let (asked, second) = case
            .reply(|case| {
                case.write("run.sh", "two");
                case.write("made/new.txt", "new");
                std::fs::remove_dir_all(case.root.path().join("docs")).unwrap();
            })
            .await;
        case.reply(|case| case.write("run.sh", "three")).await;
        let all = [
            ("docs/old.md".to_string(), "deleted", None),
            ("made/new.txt".to_string(), "added", None),
            ("run.sh".to_string(), "changed", None),
        ];
        // From the message, its reply, or a reply before: all that follows.
        for turn in [&asked, &second, &first] {
            assert_eq!(case.told(turn).await, all);
        }

        let done = case.restore_all(&second).await;
        assert!(done.skipped.is_empty(), "{done:?}");
        assert_eq!(case.text("run.sh").unwrap(), "one");
        let mode = std::fs::metadata(&run).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(case.text("docs/old.md").unwrap(), "old");
        assert!(case.text("made/new.txt").is_none());
        assert_eq!(case.text("kept.txt").unwrap(), "kept");
        assert!(case.told(&second).await.is_empty());

        let id = done.id.unwrap();
        case.write("docs/old.md", "the owner's since");
        let undone = case.files.undo(&case.chat, &id).await.unwrap();
        assert_eq!(undone.skipped, ["docs/old.md"]);
        assert_eq!(case.text("run.sh").unwrap(), "three");
        assert_eq!(case.text("made/new.txt").unwrap(), "new");
        assert_eq!(case.text("docs/old.md").unwrap(), "the owner's since");
    }

    #[tokio::test]
    async fn what_is_not_the_replies_alone_is_not_offered() {
        let case = Case::new().await;
        for name in ["since", "between", "both", "mine"] {
            case.write(name, "0");
        }
        // Before the first tool, and after: nobody's.
        let (_, first) = case
            .reply(|case| {
                case.write("since", "1");
                case.write("between", "1");
                case.write("large", &"x".repeat(6 * 1024 * 1024));
            })
            .await;
        case.write("between", "owner");
        case.write("mine", "owner");
        case.reply(|case| case.write("between", "2")).await;
        case.write("since", "owner");

        // Another turn uses its tools at once.
        let pool = &case.files.pool;
        let asked = conversations::record_in_chat(pool, &case.chat, Role::User, "do")
            .await
            .unwrap()
            .unwrap();
        let turn = Turn::new(Arc::clone(&case.files));
        let other = Turn::new(Arc::clone(&case.files));
        turn.begin().await;
        case.write("alone", "1");
        other.begin().await;
        case.write("both", "1");
        let changes = turn.end().await;
        assert_eq!(other.end().await.len(), 1);
        let reply = conversations::record_reply(pool, &case.chat, &asked, "done")
            .await
            .unwrap()
            .unwrap();
        files::record(pool, &case.chat, &reply, &changes)
            .await
            .unwrap();
        assert_eq!(
            case.told(&first).await,
            [
                ("alone".to_string(), "added", None),
                ("between".to_string(), "changed", Some("between")),
                ("both".to_string(), "changed", Some("uncertain")),
                ("large".to_string(), "added", Some("not_kept")),
                ("since".to_string(), "changed", Some("since")),
            ]
        );
        // One cut short is laid nothing on.
        drop(other);
        assert!(case.files.active().is_empty());
    }

    #[tokio::test]
    async fn nothing_is_written_over_what_was_not_shown_or_through_a_link() {
        let case = Case::new().await;
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("f"), "outside").unwrap();
        case.write("f", "0");
        case.write("dir/f", "0");
        let (_, reply) = case
            .reply(|case| {
                case.write("f", "1");
                case.write("dir/f", "1");
            })
            .await;
        let told = case.files.told(&case.chat, &reply).await.unwrap();
        let chosen: Vec<_> = told.into_iter().map(|t| (t.path, t.now)).collect();
        case.write("f", "since it was shown");
        std::fs::remove_dir_all(case.root.path().join("dir")).unwrap();
        std::os::unix::fs::symlink(outside.path(), case.root.path().join("dir")).unwrap();
        let mut more = chosen.clone();
        more.push(("../f".into(), "absent".into()));
        more.push(("never".into(), "absent".into()));
        let done = case.files.restore(&case.chat, &reply, more).await.unwrap();
        assert!(done.restored.is_empty() && done.id.is_none(), "{done:?}");
        assert_eq!(done.skipped.len(), 4);
        assert_eq!(case.text("f").unwrap(), "since it was shown");
        let outside = std::fs::read_to_string(outside.path().join("f")).unwrap();
        assert_eq!(outside, "outside");
    }

    #[tokio::test]
    async fn what_is_made_again_is_left_out_and_a_restart_forgets_nothing() {
        let case = Case::new().await;
        case.write("f", "0");
        let (_, reply) = case
            .reply(|case| {
                case.write("f", "1");
                case.write("node_modules/x/index.js", "x");
                case.write("a/.git/HEAD", "x");
                case.write("build/CACHEDIR.TAG", "x");
                case.write("build/out", "x");
                std::os::unix::fs::symlink("/etc/passwd", case.root.path().join("link")).unwrap();
            })
            .await;
        // The runtime starts again: what is known comes from the database.
        let again = Files::new(case.root.path().to_path_buf(), case.files.pool.clone());
        let told = again.told(&case.chat, &reply).await.unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].path.as_str(), told[0].why), ("f", None));
        // Not a turn of this chat, or of its branch.
        assert!(again.told("other", &reply).await.unwrap().is_empty());
        conversations::rewind(
            &case.files.pool,
            &case.chat,
            conversations::Rewind::Regenerate(Some(&reply)),
        )
        .await
        .unwrap();
        assert!(again.told(&case.chat, &reply).await.unwrap().is_empty());
    }

    #[test]
    fn contents_read_back_packed_or_plain() {
        let root = tempfile::tempdir().unwrap();
        let noise: Vec<u8> = (0u32..4000)
            .flat_map(|i| Sha256::digest(i.to_le_bytes()).to_vec())
            .collect();
        for (body, packed) in [(b"a".repeat(9000), 1), (noise, 0), (Vec::new(), 0)] {
            std::fs::write(root.path().join("f"), &body).unwrap();
            let seen = walk(root.path()).unwrap().remove(0);
            let content = read(root.path(), &seen).unwrap().unwrap();
            assert_eq!(content.data[0], packed);
            assert_eq!(unpacked(&content.data).unwrap(), body);
        }
    }

    #[tokio::test]
    async fn only_tools_that_may_write_begin_a_turn() {
        let case = Case::new().await;
        TURN.scope(Turn::new(Arc::clone(&case.files)), async {
            before("file_read").await;
            before("web_search").await;
            assert!(case.files.active().is_empty());
            before("mcp__any__tool").await;
            before("shell").await;
            assert_eq!(case.files.active().len(), 1);
        })
        .await;
        assert!(case.files.active().is_empty());
    }
}
