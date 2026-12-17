//! What each reply changed in the workspace, so that it can be put back
//! when its message is edited or it is written again (issue #441).
//!
//! The workspace is compared with what it was last known to be before a
//! turn's first tool that may write runs, and when the turn ends; what
//! differs then is the turn's, whatever changed it. Only files that differ
//! are read. What changes while something else is at work is laid on each,
//! in doubt. Contents go in the agent's database, where its tools do not
//! reach (the runtime itself cannot write outside the workspace).
//!
//! Files are put back all or none: what is there is set aside and looked at
//! before anything takes its place, and goes back when a step fails.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, anyhow};
use lanting_db::agent::files::{self, Change, Doubt, Looked, State};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sqlx::SqlitePool;
use tracing::{debug, warn};

use crate::dreaming::folder_in;

/// Largest file whose content is kept.
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// What the contents of the files as they are may take, as kept, and what
/// those and the ones before may take in all.
const MAX_NOW_BYTES: u64 = 100 * 1024 * 1024;
const MAX_BYTES: u64 = 2 * MAX_NOW_BYTES;
/// Bytes of files read in one look; past it, files are noted and not kept.
const MAX_READ_BYTES: u64 = 1024 * 1024 * 1024;
/// Files a workspace may have to be followed at all.
const MAX_FILES: usize = 20_000;
/// Folders deep they are looked for.
const MAX_DEPTH: usize = 64;
/// Days a change is kept.
const KEPT_DAYS: u32 = 30;
const SWEEP_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// What one transaction writes at most, so that others do not wait long.
const BATCH_FILES: usize = 64;
const BATCH_BYTES: usize = 4 * 1024 * 1024;
/// Files a dialog lists.
const MAX_TOLD: usize = 2000;
/// Bytes of their names, so that an answer fits in a frame.
const MAX_TOLD_BYTES: usize = 1024 * 1024;
/// The path under which it is recorded that a reply changed what is not
/// known.
const UNKNOWN: &str = "";
/// Seconds a file's time may be behind, and it be written just now.
const CLOCKS: i64 = 2;
/// Folders made again from other files, and the agent's own, wherever they
/// are; one that says so (`CACHEDIR.TAG`) is left out too.
const LEFT_OUT: [&str; 7] = [
    ".git",
    ".lanting",
    ".cache",
    ".venv",
    "venv",
    "node_modules",
    "__pycache__",
];
/// Folders at the top that are Lanting's to write: what people send, and what
/// the curator keeps.
const OF_LANTING: [&str; 3] = [lanting_core::INBOX_DIR, ".archive", ".curator"];
/// How a folder at the top starts that the gateway writes a skill in, before
/// it goes to `skills/`.
const COMING: &str = ".part-";
/// How a file this module is working with is named, beside its own place.
const ASIDE: &str = ".lanting-";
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

/// Files that are written from the dashboard too, which tells nobody here.
fn set_elsewhere(path: &str) -> bool {
    matches!(path, "SOUL.md" | "HEARTBEAT.md") || path.starts_with("skills/")
}

/// The workspace as last looked at.
#[derive(Debug, Default)]
struct Known {
    /// By path; `None` until read from the database.
    states: Option<BTreeMap<String, Looked>>,
    /// What the contents take, in all and those of the files as they are.
    bytes: u64,
    now_bytes: u64,
    swept: Option<Instant>,
}

/// A turn using tools, or another that may write.
#[derive(Debug)]
struct Active {
    since: SystemTime,
    /// Something else was at work since the last look.
    crowded: bool,
    /// Approvals its tools wait for.
    waiting: usize,
    changes: BTreeMap<String, Change>,
    /// Hashes of what files held meanwhile that may be another's.
    foreign: HashSet<String>,
}

/// Follows what changes in a workspace.
#[derive(Debug)]
pub struct Files {
    workspace: PathBuf,
    pool: SqlitePool,
    known: tokio::sync::Mutex<Known>,
    active: std::sync::Mutex<HashMap<u64, Active>>,
    next: AtomicU64,
}

/// The agent's workspace; unset in tests of other modules, where nothing is
/// followed.
static FILES: OnceLock<Arc<Files>> = OnceLock::new();

/// Follow `workspace` from now on, and forget what is too old every while.
pub fn follow(workspace: PathBuf, pool: SqlitePool) {
    let files = Arc::new(Files::new(workspace, pool));
    if FILES.set(Arc::clone(&files)).is_err() {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            let mut known = files.known.lock().await;
            if let Err(e) = files.sweep(&mut known).await {
                warn!(error = %e, "old file contents were not removed");
            }
        }
    });
}

pub fn files() -> Option<Arc<Files>> {
    FILES.get().cloned()
}

/// A turn, from its first tool that may write to its end.
#[derive(Debug)]
pub struct Turn {
    files: Arc<Files>,
    /// Its key in [`Files::active`], once it began.
    began: tokio::sync::OnceCell<u64>,
}

impl Turn {
    pub fn new(files: Arc<Files>) -> Arc<Self> {
        Arc::new(Self {
            files,
            began: tokio::sync::OnceCell::new(),
        })
    }

    async fn begin(&self) {
        self.began.get_or_init(|| self.files.begin()).await;
    }

    async fn look(&self) {
        let mut known = self.files.known.lock().await;
        if let Err(e) = self.files.look(&mut known, &HashSet::new()).await {
            debug!(error = format!("{e:#}"), "the workspace was not looked at");
        }
    }

    /// It is over: record what changed since it began, as what reply `of`
    /// (its chat and turn) did; as nobody's when `None`.
    pub async fn end(&self, of: Option<(&str, &str)>) {
        if let Some(key) = self.began.get()
            && let Err(e) = self.files.end(*key, of).await
        {
            warn!(
                error = format!("{e:#}"),
                "what this turn changed is not known in full"
            );
        }
    }
}

impl Drop for Turn {
    // One cut short leaves nothing to be laid on; what it did until then is
    // laid on others in doubt.
    fn drop(&mut self) {
        if let Some(key) = self.began.get()
            && self.files.active().remove(key).is_some()
        {
            self.files.crowd();
        }
    }
}

tokio::task_local! {
    /// The turn whose tools run.
    pub static TURN: Arc<Turn>;
}

/// Run `turn`, a loop of tools, as a turn of its own unless it runs in one
/// (a subagent's): what it changes is not laid on another for certain.
pub async fn within<T>(turn: impl Future<Output = T>) -> T {
    match files() {
        Some(files) if TURN.try_with(|_| ()).is_err() => {
            let own = Turn::new(files);
            let out = TURN.scope(Arc::clone(&own), turn).await;
            own.end(None).await;
            out
        }
        _ => turn.await,
    }
}

/// Run `work`, which writes in the workspace for no reply, so that what it
/// writes is not laid on one under way for certain.
pub async fn apart<T>(work: impl Future<Output = T>) -> T {
    let Some(files) = files() else {
        return work.await;
    };
    let own = Turn::new(files);
    own.begin().await;
    let out = work.await;
    own.end(None).await;
    out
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

/// Wait for `someone`, as for an approval: what changes meanwhile is laid on
/// the turn in doubt, for nothing of its own runs but what it left behind.
pub async fn while_waiting<T>(someone: impl Future<Output = T>) -> T {
    let turn = TURN.try_with(Arc::clone).ok();
    let Some(turn) = turn.filter(|t| t.began.initialized()) else {
        return someone.await;
    };
    turn.look().await;
    let waiting = Waiting::new(&turn);
    let out = someone.await;
    drop(waiting);
    turn.look().await;
    out
}

/// A turn that waits, however that ends: what is found at any look until it
/// does, and at the first after, is in doubt.
struct Waiting<'a>(&'a Turn);

impl<'a> Waiting<'a> {
    fn new(turn: &'a Turn) -> Self {
        let own = Self(turn);
        own.count(|waiting| waiting + 1);
        own
    }

    fn count(&self, to: impl Fn(usize) -> usize) {
        if let Some(key) = self.0.began.get()
            && let Some(turn) = self.0.files.active().get_mut(key)
        {
            turn.waiting = to(turn.waiting);
            turn.crowded = true;
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.count(|waiting| waiting.saturating_sub(1));
    }
}

/// A file seen on a walk.
#[derive(Debug, Clone)]
struct Seen {
    path: String,
    stamp: String,
    mode: u32,
    len: u64,
    /// When it was last written, in seconds since 1970.
    written: i64,
}

#[derive(Debug, Default)]
struct Walk {
    seen: Vec<Seen>,
    /// Folders that could not be listed: what they hold is as it was known.
    unread: Vec<String>,
}

/// Every file of `root`, not through links, but for those left out.
fn walk(root: &Path) -> anyhow::Result<Walk> {
    let mut found = Walk::default();
    let mut folders = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((folder, at, depth)) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(e) if depth == 0 => {
                return Err(e).with_context(|| format!("listing {}", folder.display()));
            }
            // Gone since it was listed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                found.unread.push(format!("{at}/"));
                continue;
            }
        };
        if depth > 0 && folder.join("CACHEDIR.TAG").is_file() {
            continue;
        }
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if depth == 0 => return Err(e.into()),
                Err(_) => {
                    found.unread.push(format!("{at}/"));
                    break;
                }
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(ASIDE) || (depth == 0 && name.starts_with(COMING)) {
                continue;
            }
            let path = if at.is_empty() {
                name.clone()
            } else {
                format!("{at}/{name}")
            };
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    found.unread.push(path);
                    continue;
                }
            };
            if meta.is_dir() {
                let left_out = LEFT_OUT.contains(&name.as_str())
                    || (depth == 0 && OF_LANTING.contains(&name.as_str()));
                if !left_out && depth < MAX_DEPTH {
                    folders.push((entry.path(), path, depth + 1));
                }
            } else if meta.is_file() {
                if found.seen.len() == MAX_FILES {
                    return Err(anyhow!("the workspace has over {MAX_FILES} files"));
                }
                found.seen.push(Seen {
                    path,
                    stamp: stamp(&meta),
                    mode: meta.mode() & 0o777,
                    len: meta.len(),
                    written: meta.mtime(),
                });
            }
        }
    }
    Ok(found)
}

fn stamp(meta: &std::fs::Metadata) -> String {
    format!(
        "{}:{}.{}:{}",
        same(meta),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.mode() & 0o777
    )
}

/// What of a [`stamp`] stays when a file is given another name.
fn same(meta: &std::fs::Metadata) -> String {
    format!(
        "{}:{}:{}.{}",
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec()
    )
}

/// Give file `from` of `folder` the name `to`, if that is free.
fn rename_free(folder: &OwnedFd, from: &CString, to: &CString) -> std::io::Result<()> {
    let at = folder.as_raw_fd();
    // SAFETY: an open folder and valid C strings.
    let renamed = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            at,
            from.as_ptr(),
            at,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if renamed == 0 {
        return Ok(());
    }
    let why = std::io::Error::last_os_error();
    if why.kind() == std::io::ErrorKind::AlreadyExists {
        return Err(why);
    }
    // Not every filesystem knows that; a link takes a free name only too.
    // SAFETY: as above.
    checked(unsafe { libc::linkat(at, from.as_ptr(), at, to.as_ptr(), 0) })?;
    // SAFETY: as above; a failure leaves a name that is not followed.
    unsafe { libc::unlinkat(at, from.as_ptr(), 0) };
    Ok(())
}

fn checked(done: libc::c_int) -> std::io::Result<()> {
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn opened(fd: libc::c_int) -> std::io::Result<std::fs::File> {
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Open `path` of `workspace` to read, not through a link nor waiting on
/// what is not a file.
fn open(workspace: &Path, path: &str) -> std::io::Result<std::fs::File> {
    let (folder, name) = folder_in(workspace, path, false)?;
    // SAFETY: an open folder and a valid C string.
    let file = opened(unsafe {
        libc::openat(
            folder.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    })?;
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

fn hash_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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
    let hash = hash_of(&bytes);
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

/// A file to put in place of another.
struct Swap {
    path: String,
    /// The stamp of what is there; `None` when nothing is.
    there: Option<String>,
    /// The content, as kept, and the mode it is to have; `None` for no file.
    wanted: Option<(Arc<Vec<u8>>, u32)>,
}

/// What was set aside: its folder, its name, and the name it has meanwhile.
struct Aside {
    /// Where its folder is, as it is told.
    of: String,
    folder: OwnedFd,
    name: CString,
    aside: CString,
}

impl Aside {
    /// Give the entry `name` of `folder`, which is that of `path`, the name
    /// `aside`.
    fn set(path: &str, folder: OwnedFd, name: CString, aside: String) -> std::io::Result<Self> {
        let aside = CString::new(aside)?;
        let at = folder.as_raw_fd();
        // SAFETY: an open folder and valid C strings.
        checked(unsafe { libc::renameat(at, name.as_ptr(), at, aside.as_ptr()) })?;
        Ok(Self {
            of: path.rsplit_once('/').map_or("", |(of, _)| of).into(),
            folder,
            name,
            aside,
        })
    }

    /// Where it is while it is aside.
    fn told(&self) -> String {
        let name = self.aside.to_string_lossy();
        if self.of.is_empty() {
            name.into_owned()
        } else {
            format!("{}/{name}", self.of)
        }
    }

    /// Give a file its name again, if nothing else took it.
    fn put_back(&self) -> std::io::Result<()> {
        clear_folders(&self.folder, &self.name)?;
        rename_free(&self.folder, &self.aside, &self.name)
    }

    /// The same for a folder, which takes the place of an empty one at most.
    fn rename_back(&self) -> std::io::Result<()> {
        let at = self.folder.as_raw_fd();
        // SAFETY: an open folder and valid C strings.
        checked(unsafe { libc::renameat(at, self.aside.as_ptr(), at, self.name.as_ptr()) })
    }

    fn drop_aside(&self) {
        // SAFETY: an open folder and a valid C string; a failure leaves a
        // file of a name that is not followed.
        unsafe { libc::unlinkat(self.folder.as_raw_fd(), self.aside.as_ptr(), 0) };
    }
}

/// What a [`swap`] did so far.
#[derive(Default)]
struct Done {
    files: Vec<Aside>,
    /// Folders in the place of a file, with nothing in them but files set
    /// aside.
    folders: Vec<Aside>,
    /// Files made: where, and [`same`] of them.
    made: Vec<(OwnedFd, CString, String)>,
}

type Failed = (String, anyhow::Error);

/// Make every swap of `swaps` in `workspace`, or none: the path that could
/// not be, and why. With it, what stays set aside: something took its name.
/// No link is followed. What is there is set aside first and looked at, and
/// a new file takes only a name that is free, so that a file written
/// meanwhile is not lost; what a program writes on into one it holds open is.
fn swap(workspace: &Path, swaps: &[Swap]) -> (Result<(), Failed>, Vec<String>) {
    let mut done = Done::default();
    let token = uuid::Uuid::now_v7().simple().to_string();
    let swapped = swap_out(workspace, swaps, &token, &mut done)
        .and_then(|()| swap_in(workspace, swaps, &token, &mut done));
    let mut left = Vec::new();
    if swapped.is_ok() {
        for aside in &done.files {
            aside.drop_aside();
        }
        for aside in &done.folders {
            // Something was written in it since.
            if clear_folders(&aside.folder, &aside.aside).is_err() {
                left.push(aside.told());
            }
        }
        return (swapped, left);
    }
    // Back as it was: first what was made goes, if it is still that.
    for (folder, name, is) in &done.made {
        if lstat(folder, name).is_ok_and(|now| same(&now) == *is) {
            // SAFETY: an open folder and a valid C string.
            unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) };
        }
    }
    for aside in done.folders.iter().rev() {
        if aside.rename_back().is_err() {
            left.push(aside.told());
        }
    }
    for aside in done.files.iter().rev() {
        if aside.put_back().is_err() {
            left.push(aside.told());
        }
    }
    (swapped, left)
}

fn swap_out(workspace: &Path, swaps: &[Swap], token: &str, done: &mut Done) -> Result<(), Failed> {
    for (n, swap) in swaps.iter().enumerate() {
        let Some(stamp) = &swap.there else {
            continue;
        };
        let set = folder_in(workspace, &swap.path, false)
            .and_then(|(folder, name)| {
                Aside::set(&swap.path, folder, name, format!("{ASIDE}{token}-{n}"))
            })
            .map_err(|e| (swap.path.clone(), e.into()))?;
        let is = lstat(&set.folder, &set.aside);
        done.files.push(set);
        if !is.is_ok_and(|is| is.is_file() && stamp.starts_with(&format!("{}:", same(&is)))) {
            return Err((swap.path.clone(), anyhow!("it changed meanwhile")));
        }
    }
    Ok(())
}

fn swap_in(workspace: &Path, swaps: &[Swap], token: &str, done: &mut Done) -> Result<(), Failed> {
    for (n, swap) in swaps.iter().enumerate() {
        let Some((data, mode)) = &swap.wanted else {
            continue;
        };
        let mut put = || -> anyhow::Result<()> {
            let body = unpacked(data)?;
            let (folder, name) = folder_in(workspace, &swap.path, true)?;
            if lstat(&folder, &name).is_ok_and(|is| is.is_dir()) {
                let ours = format!("{ASIDE}{token}-");
                holds_only(&at(&folder, &name), &ours, 0)?;
                let set = Aside::set(
                    &swap.path,
                    folder.try_clone()?,
                    name.clone(),
                    format!("{ASIDE}{token}-in-{n}"),
                )?;
                let held = holds_only(&at(&set.folder, &set.aside), &ours, 0);
                done.folders.push(set);
                held?;
            }
            let into = folder.as_raw_fd();
            let next = CString::new(format!("{ASIDE}{token}-new-{n}"))?;
            // SAFETY: an open folder and a valid C string.
            let mut file = opened(unsafe {
                libc::openat(
                    into,
                    next.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            })?;
            let named = (|| -> std::io::Result<String> {
                use std::os::unix::fs::PermissionsExt as _;
                file.write_all(&body)?;
                file.set_permissions(std::fs::Permissions::from_mode(*mode))?;
                file.sync_all()?;
                rename_free(&folder, &next, &name)?;
                Ok(same(&file.metadata()?))
            })();
            if named.is_err() {
                // SAFETY: as above; a failure is ignored.
                unsafe { libc::unlinkat(into, next.as_ptr(), 0) };
            }
            done.made.push((folder, name, named?));
            Ok(())
        };
        put().map_err(|why| (swap.path.clone(), why))?;
    }
    Ok(())
}

/// The path of the entry `name` in `folder`, wherever that was moved.
fn at(folder: &OwnedFd, name: &CString) -> PathBuf {
    PathBuf::from(format!(
        "/proc/self/fd/{}/{}",
        folder.as_raw_fd(),
        name.to_string_lossy()
    ))
}

/// The entry `name` in `folder`, itself when it is a link.
fn lstat(folder: &OwnedFd, name: &CString) -> std::io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(at(folder, name))
}

/// Fail unless `folder` holds only folders, and files named `ours…`.
fn holds_only(folder: &Path, ours: &str, depth: usize) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::other("too deep"));
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            holds_only(&entry.path(), ours, depth + 1)?;
        } else if !entry.file_name().to_string_lossy().starts_with(ours) {
            return Err(std::io::Error::other("a folder with files is in its place"));
        }
    }
    Ok(())
}

/// Take away the folder `name` in `folder` when it holds nothing but
/// folders; fine when it is none.
fn clear_folders(folder: &OwnedFd, name: &CString) -> std::io::Result<()> {
    fn clear(path: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(path)? {
            clear(&entry?.path())?;
        }
        std::fs::remove_dir(path)
    }
    if !lstat(folder, name).is_ok_and(|is| is.is_dir()) {
        return Ok(());
    }
    let path = at(folder, name);
    // Any file in it keeps its name, and all that is around it.
    holds_only(&path, "/", 0)?;
    clear(&path)
}

/// Whether something not followed is where `path` goes: a link, say, or a
/// folder that holds one. Files `leaving` do not count.
fn blocked(workspace: &Path, path: &str, leaving: &HashSet<String>) -> bool {
    fn holds(folder: &Path, path: &str, leaving: &HashSet<String>, depth: usize) -> bool {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return true;
        };
        depth > MAX_DEPTH
            || entries.into_iter().any(|entry| {
                let Ok(entry) = entry else {
                    return true;
                };
                let path = format!("{path}/{}", entry.file_name().to_string_lossy());
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    holds(&entry.path(), &path, leaving, depth + 1)
                } else {
                    !leaving.contains(&path)
                }
            })
    }
    let ends = path.match_indices('/').map(|(i, _)| i).chain([path.len()]);
    for end in ends {
        let part = &path[..end];
        let at = workspace.join(part);
        match std::fs::symlink_metadata(&at) {
            Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
            Ok(meta) if meta.is_dir() => {
                if end == path.len() {
                    return holds(&at, part, leaving, 0);
                }
            }
            // A file where a folder was: nothing is under it.
            Ok(_) => return !leaving.contains(part),
        }
    }
    false
}

/// A file that replies changed, as the dialog that asks tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Told {
    pub path: String,
    /// What the replies did to it: `added`, `changed` or `deleted`.
    pub did: &'static str,
    /// What it is now, to be given back with the answer.
    pub now: String,
    /// What it was is kept, and so is what it is, to undo it.
    pub restorable: bool,
    /// Why it is not put back unless chosen: `not_kept`; `blocked`, by
    /// something in its place that is not followed; `since` (it was changed
    /// after them); `between` (something else changed it between two of the
    /// replies); `uncertain` (others were at work meanwhile); `moved` (it is
    /// older than the reply, and may have been elsewhere before); `partial`
    /// (what replies before it did is forgotten); or `only_copy`, of what a
    /// file held that is not put back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    /// Those listed, by their place, that held before what this one does
    /// now, when no file that is not listed does: were this one put back and
    /// none of them, that would be gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<usize>,
    /// The same of what something else wrote, or one that is not listed held.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub holds_foreign: bool,
}

/// What replies changed.
#[derive(Debug, Default, Serialize)]
pub struct Changed {
    pub files: Vec<Told>,
    /// How many are not listed.
    pub more: usize,
    /// What some of them changed is forgotten.
    pub partial: bool,
}

/// What several changes of one path come to.
#[derive(Debug, Clone)]
struct Net {
    before: State,
    after: State,
    doubt: Option<Doubt>,
    /// Something else changed it between two of them.
    between: bool,
}

/// What turns changed, by path.
#[derive(Debug, Default)]
struct Since {
    all: BTreeMap<String, Net>,
    /// Hashes of what a file held meanwhile that the turns did not write, or
    /// may not have.
    foreign: HashSet<String>,
    /// What some of them changed is not known.
    partial: bool,
}

fn net(changes: impl IntoIterator<Item = Change>) -> Since {
    let mut since = Since::default();
    let Since {
        all,
        foreign,
        partial,
    } = &mut since;
    for c in changes {
        if c.path == UNKNOWN {
            *partial = true;
            continue;
        }
        if c.doubt.is_some() {
            foreign.extend(content_of(&c.after));
        }
        if all.get(&c.path).is_some_and(|old| old.after != c.before) {
            foreign.extend(content_of(&c.before));
        }
        match all.entry(c.path) {
            Entry::Vacant(new) => {
                new.insert(Net {
                    before: c.before,
                    after: c.after,
                    doubt: c.doubt,
                    between: false,
                });
            }
            Entry::Occupied(mut old) => {
                let old = old.get_mut();
                old.between |= old.after != c.before;
                old.doubt = either(old.doubt, c.doubt);
                old.after = c.after;
            }
        }
    }
    since
}

/// The graver of two doubts.
fn either(a: Option<Doubt>, b: Option<Doubt>) -> Option<Doubt> {
    a.into_iter().chain(b).min()
}

/// What putting files back came to.
#[derive(Debug, Default, Serialize)]
pub struct Restored {
    /// To undo it by; `None` when nothing was put back.
    pub id: Option<String>,
    pub restored: Vec<String>,
    /// Those that could not be, for which none was.
    pub skipped: Vec<String>,
    /// Files and folders that stay under a name of this module's, as
    /// something else took theirs meanwhile.
    pub aside: Vec<String>,
}

/// What was read of a file that differs.
type Reading = (Seen, std::io::Result<Option<Content>>);

impl Files {
    pub fn new(workspace: PathBuf, pool: SqlitePool) -> Self {
        Self {
            workspace,
            pool,
            known: tokio::sync::Mutex::default(),
            active: std::sync::Mutex::default(),
            next: AtomicU64::default(),
        }
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Active>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Something else is at work: what is found next is nobody's for certain.
    fn crowd(&self) {
        for turn in self.active().values_mut() {
            turn.crowded = true;
        }
    }

    /// From here on only the turns themselves are at work, but for one that
    /// waits.
    fn clear(&self) {
        let mut active = self.active();
        let crowded = active.len() > 1;
        for turn in active.values_mut() {
            turn.crowded = crowded || turn.waiting > 0;
        }
    }

    async fn begin(&self) -> u64 {
        let mut known = self.known.lock().await;
        let looked = self.look(&mut known, &HashSet::new()).await;
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        self.active().insert(
            key,
            Active {
                since: SystemTime::now(),
                crowded: true,
                waiting: 0,
                changes: BTreeMap::new(),
                foreign: HashSet::new(),
            },
        );
        match looked {
            Ok(()) => self.clear(),
            // What differs at the next look may be older, and is laid on the
            // others too.
            Err(e) => {
                self.crowd();
                warn!(error = format!("{e:#}"), "the workspace was not looked at");
            }
        }
        key
    }

    async fn end(&self, key: u64, of: Option<(&str, &str)>) -> anyhow::Result<()> {
        let mut known = self.known.lock().await;
        let looked = self.look(&mut known, &HashSet::new()).await;
        // Still at work until what it did is recorded: what it needs is
        // kept till then.
        let mut changes = match (of, self.active().get(&key)) {
            (Some(_), Some(turn)) => settled(turn, looked.is_err()),
            _ => Vec::new(),
        };
        if looked.is_err() {
            changes.push(Change {
                path: UNKNOWN.into(),
                before: State::Absent,
                after: State::Absent,
                doubt: Some(Doubt::Others),
            });
        }
        let recorded = match of {
            Some((chat, turn)) if !changes.is_empty() => {
                files::record(&self.pool, chat, turn, &changes).await
            }
            _ => Ok(()),
        };
        self.active().remove(&key);
        if looked.is_ok() {
            self.clear();
        }
        recorded?;
        looked
    }

    /// Compare the workspace with what is known of it, which it becomes, and
    /// lay what differs, but at the paths `apart`, on the turns at work.
    async fn look(&self, known: &mut Known, apart: &HashSet<String>) -> anyhow::Result<()> {
        if known.states.is_none() {
            let states: BTreeMap<String, Looked> =
                files::states(&self.pool).await?.into_iter().collect();
            known.now_bytes = states.values().map(|l| l.size).sum();
            known.bytes = files::bytes_kept(&self.pool).await?;
            known.states = Some(states);
        }
        if known.swept.is_none_or(|t| t.elapsed() > SWEEP_EVERY) {
            self.sweep(known).await?;
        }
        let root = self.workspace.clone();
        let Walk { seen, unread } = tokio::task::spawn_blocking(move || walk(&root)).await??;
        let states = known.states.get_or_insert_default();
        let there: HashSet<&str> = seen.iter().map(|s| s.path.as_str()).collect();
        let unread: HashSet<&str> = unread.iter().map(|u| u.trim_end_matches('/')).collect();
        let is_unread = |path: &str| {
            !unread.is_empty()
                && path
                    .match_indices('/')
                    .map(|(at, _)| at)
                    .chain([path.len()])
                    .any(|end| unread.contains(&path[..end]))
        };
        let gone: Vec<String> = states
            .keys()
            .filter(|path| !there.contains(path.as_str()) && !is_unread(path))
            .cloned()
            .collect();
        let mut differ: Vec<Seen> = seen
            .iter()
            .filter(|s| states.get(&s.path).is_none_or(|l| l.stamp != s.stamp))
            .cloned()
            .collect();
        // Small ones first, should not all find room.
        differ.sort_by_key(|s| s.len);

        let full = Arc::new(AtomicBool::new(false));
        let (tell, mut told) = tokio::sync::mpsc::channel::<Reading>(8);
        let root = self.workspace.clone();
        let no_room = Arc::clone(&full);
        let reading = tokio::task::spawn_blocking(move || {
            let mut left = MAX_READ_BYTES;
            for seen in differ {
                let content = if seen.len > left || no_room.load(Ordering::Relaxed) {
                    Ok(None)
                } else {
                    let content = read(&root, &seen);
                    if matches!(content, Ok(Some(_))) {
                        left -= seen.len.min(left);
                    }
                    content
                };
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
                self.keep(known, std::mem::take(&mut batch), apart, &full)
                    .await?;
                size = 0;
            }
            if last {
                break;
            }
        }
        reading.await?;

        for paths in gone.chunks(BATCH_FILES) {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
            for path in paths {
                files::set_state(&mut tx, path, None).await?;
            }
            tx.commit().await?;
            let mut changed = Vec::new();
            for path in paths {
                if let Some(looked) = known.states.get_or_insert_default().remove(path) {
                    known.now_bytes = known.now_bytes.saturating_sub(looked.size);
                    changed.push((
                        Change {
                            path: path.clone(),
                            before: looked.state,
                            after: State::Absent,
                            doubt: None,
                        },
                        i64::MAX,
                    ));
                }
            }
            self.lay(changed, apart);
        }
        self.clear();
        Ok(())
    }

    /// Take in files that differ, with what was read of them, and lay them
    /// at once: were it cut short between, what they were would be lost.
    async fn keep(
        &self,
        known: &mut Known,
        batch: Vec<Reading>,
        apart: &HashSet<String>,
        full: &AtomicBool,
    ) -> anyhow::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let mut coming = 0;
        let mut db = self.pool.acquire().await?;
        for content in batch.iter().filter_map(|(_, c)| c.as_ref().ok()?.as_ref()) {
            if !files::has_content(&mut db, &content.hash).await? {
                coming += content.data.len() as u64;
            }
        }
        drop(db);
        if known.bytes + coming > MAX_BYTES {
            self.sweep(known).await?;
            while known.bytes + coming > MAX_BYTES && files::forget_oldest(&self.pool).await? {
                self.sweep(known).await?;
            }
        }
        let states = known.states.get_or_insert_default();
        let mut taken = Vec::new();
        let (mut bytes, mut now_bytes) = (known.bytes, known.now_bytes);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        for (seen, content) in batch {
            let was = states.get(&seen.path).map_or(0, |l| l.size);
            let mut looked = Looked {
                stamp: seen.stamp.clone(),
                state: State::Unkept {
                    stamp: seen.stamp.clone(),
                },
                size: 0,
            };
            now_bytes = now_bytes.saturating_sub(was);
            match content {
                Ok(Some(content)) => {
                    let size = content.data.len() as u64;
                    let there = files::has_content(&mut tx, &content.hash).await?;
                    let more = if there { 0 } else { size };
                    if now_bytes + size > MAX_NOW_BYTES {
                        full.store(true, Ordering::Relaxed);
                    } else if bytes + more <= MAX_BYTES {
                        if !there {
                            files::keep_content(&mut tx, &content.hash, &content.data).await?;
                        }
                        bytes += more;
                        now_bytes += size;
                        looked.size = size;
                        looked.state = State::Kept {
                            mode: seen.mode,
                            hash: content.hash,
                        };
                    }
                }
                Ok(None) => {}
                // Gone since the walk: the next one says so.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    now_bytes += was;
                    continue;
                }
                Err(e) => {
                    debug!(path = %seen.path, error = %e, "a file of the workspace cannot be read");
                }
            }
            files::set_state(&mut tx, &seen.path, Some(&looked)).await?;
            taken.push((seen, looked));
        }
        tx.commit().await?;
        (known.bytes, known.now_bytes) = (bytes, now_bytes);
        let mut changed = Vec::new();
        for (seen, looked) in taken {
            let after = looked.state.clone();
            let before = states
                .insert(seen.path.clone(), looked)
                .map_or(State::Absent, |l| l.state);
            if before != after {
                let change = Change {
                    path: seen.path,
                    before,
                    after,
                    doubt: None,
                };
                changed.push((change, seen.written));
            }
        }
        self.lay(changed, apart);
        Ok(())
    }

    /// Lay `changed`, each with when it was last written, on every turn at
    /// work.
    fn lay(&self, changed: Vec<(Change, i64)>, apart: &HashSet<String>) {
        let mut active = self.active();
        let several = active.len() > 1;
        for turn in active.values_mut() {
            let since = turn
                .since
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            for (c, written) in &changed {
                if apart.contains(&c.path) {
                    continue;
                }
                let doubt = if several || turn.crowded || set_elsewhere(&c.path) {
                    Some(Doubt::Others)
                } else if c.before == State::Absent && written.saturating_add(CLOCKS) < since {
                    Some(Doubt::Moved)
                } else {
                    None
                };
                if doubt == Some(Doubt::Others) {
                    turn.foreign.extend(content_of(&c.after));
                }
                match turn.changes.entry(c.path.clone()) {
                    Entry::Vacant(new) => {
                        new.insert(Change { doubt, ..c.clone() });
                    }
                    Entry::Occupied(mut old) => {
                        let old = old.get_mut();
                        // Not as it left it: files put back meanwhile.
                        let broken = (old.after != c.before).then_some(Doubt::Others);
                        if broken.is_some() {
                            turn.foreign.extend(content_of(&c.before));
                        }
                        old.doubt = either(either(old.doubt, doubt), broken);
                        old.after = c.after.clone();
                    }
                }
            }
        }
    }

    async fn sweep(&self, known: &mut Known) -> anyhow::Result<()> {
        let needed: Vec<String> = self
            .active()
            .values()
            .flat_map(|turn| turn.changes.values())
            .flat_map(|c| [&c.before, &c.after])
            .filter_map(|state| match state {
                State::Kept { hash, .. } => Some(hash.clone()),
                _ => None,
            })
            .collect();
        files::sweep(&self.pool, KEPT_DAYS, &needed).await?;
        known.bytes = files::bytes_kept(&self.pool).await?;
        known.swept = Some(Instant::now());
        Ok(())
    }

    /// What the turns of `chat` from `turn` on changed and is not as it was
    /// before them.
    pub async fn told(&self, chat: &str, turn: &str) -> anyhow::Result<Changed> {
        let mut known = self.known.lock().await;
        let Since {
            mut all,
            foreign,
            partial,
        } = self.changed_from(&mut known, chat, turn).await?;
        let states = known.states.get_or_insert_default();
        let now = |path: &str| states.get(path).map_or(State::Absent, |l| l.state.clone());
        all.retain(|path, net| now(path) != net.before);
        let mut bytes = 0;
        let most = all
            .keys()
            .take(MAX_TOLD)
            .take_while(|path| {
                // Some characters are sent escaped.
                bytes += path.escape_debug().count().max(path.len());
                bytes <= MAX_TOLD_BYTES
            })
            .count();
        let more = all.len() - most;
        let leaving: HashSet<String> = all
            .iter()
            .filter(|(_, net)| net.before == State::Absent)
            .map(|(path, _)| path.clone())
            .collect();
        let absent: Vec<String> = all
            .keys()
            .take(most)
            .filter(|path| now(path) == State::Absent)
            .cloned()
            .collect();
        let root = self.workspace.clone();
        let in_the_way: HashSet<String> = tokio::task::spawn_blocking(move || {
            absent
                .into_iter()
                .filter(|path| blocked(&root, path, &leaving))
                .collect()
        })
        .await?;
        let before: HashMap<String, State> = all
            .iter()
            .map(|(path, net)| (path.clone(), net.before.clone()))
            .collect();
        let mut told = Vec::new();
        let mut db = self.pool.acquire().await?;
        for (path, net) in all.into_iter().take(most) {
            let now = now(&path);
            let kept = !matches!(now, State::Unkept { .. })
                && match &net.before {
                    State::Absent => true,
                    State::Kept { hash, .. } => files::has_content(&mut db, hash).await?,
                    State::Unkept { .. } => false,
                };
            let why = if !kept {
                Some("not_kept")
            } else if in_the_way.contains(&path) {
                Some("blocked")
            } else if now != net.after {
                Some("since")
            } else if net.between {
                Some("between")
            } else if let Some(doubt) = net.doubt {
                Some(match doubt {
                    Doubt::Others => "uncertain",
                    Doubt::Moved => "moved",
                })
            } else {
                partial.then_some("partial")
            };
            told.push(Told {
                did: match (&net.before, &net.after) {
                    (State::Absent, _) => "added",
                    (_, State::Absent) => "deleted",
                    _ => "changed",
                },
                now: now.to_string(),
                restorable: !matches!(why, Some("not_kept" | "blocked")),
                why,
                holds: Vec::new(),
                holds_foreign: false,
                path,
            });
        }
        keep_only_copies(&mut told, &before, &foreign, states);
        Ok(Changed {
            files: told,
            more,
            partial,
        })
    }

    async fn changed_from(
        &self,
        known: &mut Known,
        chat: &str,
        turn: &str,
    ) -> anyhow::Result<Since> {
        let mut changes = Vec::new();
        let turns = files::leaving(&self.pool, chat, turn)
            .await?
            .unwrap_or_default();
        let forgotten = files::forgotten(&self.pool, &turns).await?;
        for turn in turns {
            changes.extend(files::changes_of(&self.pool, chat, &turn).await?);
        }
        if !changes.is_empty() {
            self.look(known, &HashSet::new()).await?;
        }
        let mut since = net(changes);
        since.partial |= forgotten;
        Ok(since)
    }

    /// Put the files in `chosen` (a path, and what it was shown to be now)
    /// back to what they were before the turns of `chat` from `turn` on:
    /// all, or none when one cannot be.
    pub async fn restore(
        &self,
        chat: &str,
        turn: &str,
        chosen: Vec<(String, String)>,
    ) -> anyhow::Result<Restored> {
        let mut known = self.known.lock().await;
        let mut all = self.changed_from(&mut known, chat, turn).await?.all;
        let mut wanted = Vec::new();
        let mut skipped = Vec::new();
        for (path, shown) in chosen {
            match (all.remove(&path), shown.parse::<State>()) {
                (Some(net), Ok(now)) => wanted.push((path, now, net.before)),
                _ => skipped.push(path),
            }
        }
        self.put_back(&mut known, chat, wanted, skipped).await
    }

    /// Undo restore `id` of `chat`, but for the files in `except`, which
    /// stay to be undone.
    pub async fn undo(&self, chat: &str, id: &str, except: &[String]) -> anyhow::Result<Restored> {
        if !id.starts_with(files::RESTORE) {
            return Err(anyhow!("not a restore"));
        }
        let mut known = self.known.lock().await;
        let wanted: Vec<_> = files::changes_of(&self.pool, chat, id)
            .await?
            .into_iter()
            .filter(|c| !except.contains(&c.path))
            .map(|c| (c.path, c.after, c.before))
            .collect();
        self.look(&mut known, &HashSet::new()).await?;
        let done = self.put_back(&mut known, chat, wanted, Vec::new()).await?;
        if let Some(own) = &done.id {
            files::forget(&self.pool, chat, id, except).await?;
            files::forget(&self.pool, chat, own, &[]).await?;
        }
        Ok(done)
    }

    /// Put each of `wanted` (a path, what it must be now, and what it is to
    /// be) back, and record it; none of them when any is in `skipped` or
    /// cannot be.
    async fn put_back(
        &self,
        known: &mut Known,
        chat: &str,
        wanted: Vec<(String, State, State)>,
        mut skipped: Vec<String>,
    ) -> anyhow::Result<Restored> {
        let states = known.states.get_or_insert_default();
        let mut contents: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
        let mut swaps = Vec::new();
        let mut changes = Vec::new();
        for (path, now, to) in wanted {
            let (there, is) = match states.get(&path) {
                Some(l) => (Some(l.stamp.clone()), l.state.clone()),
                None => (None, State::Absent),
            };
            let body = match &to {
                State::Absent => Some(None),
                State::Unkept { .. } => None,
                State::Kept { mode, hash } => {
                    if !contents.contains_key(hash)
                        && let Some(data) = files::content(&self.pool, hash).await?
                    {
                        contents.insert(hash.clone(), Arc::new(data));
                    }
                    contents
                        .get(hash)
                        .map(|data| Some((Arc::clone(data), *mode)))
                }
            };
            let (Some(body), true) = (body, is == now && !matches!(is, State::Unkept { .. }))
            else {
                skipped.push(path);
                continue;
            };
            swaps.push(Swap {
                path: path.clone(),
                there,
                wanted: body,
            });
            changes.push(Change {
                path,
                before: now,
                after: to,
                doubt: None,
            });
        }
        if !skipped.is_empty() || swaps.is_empty() {
            return Ok(Restored {
                skipped,
                ..Restored::default()
            });
        }
        // Recorded before it is done: whatever happens, it can be undone.
        let id = format!("{}{}", files::RESTORE, uuid::Uuid::now_v7());
        files::record(&self.pool, chat, &id, &changes).await?;
        // Should this be cut short, it is laid on no turn for certain.
        self.crowd();
        let root = self.workspace.clone();
        let (swapped, aside) = tokio::task::spawn_blocking(move || swap(&root, &swaps)).await?;
        if !aside.is_empty() {
            warn!(
                ?aside,
                "what was set aside could not be given its name again"
            );
        }
        if let Err((path, e)) = swapped {
            warn!(%path, error = format!("{e:#}"), "no file was put back, as one could not be");
            files::forget(&self.pool, chat, &id, &[]).await?;
            return Ok(Restored {
                skipped: vec![path],
                aside,
                ..Restored::default()
            });
        }
        let restored: Vec<String> = changes.into_iter().map(|c| c.path).collect();
        // What is put back is not laid on the turns at work.
        let apart = restored.iter().cloned().collect();
        if let Err(e) = self.look(known, &apart).await {
            warn!(error = format!("{e:#}"), "the workspace was not looked at");
        }
        Ok(Restored {
            id: Some(id),
            restored,
            skipped,
            aside,
        })
    }
}

/// The hash of a content that could be missed: not of an empty file.
fn content_of(state: &State) -> Option<String> {
    match state {
        State::Kept { hash, .. } if *hash != hash_of(b"") => Some(hash.clone()),
        _ => None,
    }
}

/// Leave a file of `told` alone, unless chosen, when it is the last to hold
/// what one had `before` that is not put back (moved there, say, and its old
/// place taken since), or what is `foreign`, not written by the replies.
/// `states` is the workspace as it is.
fn keep_only_copies(
    told: &mut [Told],
    before: &HashMap<String, State>,
    foreign: &HashSet<String>,
    states: &BTreeMap<String, Looked>,
) {
    /// Files named for one.
    const MOST: usize = 20;
    /// Rounds it is looked for exactly.
    const ROUNDS: usize = 100;
    let now: Vec<Option<String>> = told
        .iter()
        .map(|t| states.get(&t.path).and_then(|l| content_of(&l.state)))
        .collect();
    let was: Vec<Option<String>> = told
        .iter()
        .map(|t| before.get(&t.path).and_then(content_of))
        .collect();
    let listed: HashSet<&str> = told.iter().map(|t| t.path.as_str()).collect();
    let elsewhere: HashSet<String> = states
        .iter()
        .filter(|(path, _)| !listed.contains(path.as_str()))
        .filter_map(|(_, l)| content_of(&l.state))
        .collect();
    let unlisted: HashSet<String> = before
        .iter()
        .filter(|(path, _)| !listed.contains(path.as_str()))
        .filter_map(|(_, state)| content_of(state))
        .collect();
    let mut held: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, hash) in was.iter().enumerate() {
        if let Some(hash) = hash {
            held.entry(hash).or_default().push(at);
        }
    }
    for (at, t) in told.iter_mut().enumerate() {
        // With another mode only, it holds the same put back.
        let Some(hash) = now[at].as_ref().filter(|_| now[at] != was[at]) else {
            continue;
        };
        if elsewhere.contains(hash) {
            continue;
        }
        if let Some(files) = held.get(hash.as_str()) {
            t.holds = files.iter().copied().take(MOST).collect();
        }
        t.holds_foreign = foreign.contains(hash) || unlisted.contains(hash);
    }
    // One left alone may hold what another does, and may leave what it held
    // itself to a third: until none changes.
    for round in 0.. {
        let mut safe: HashSet<&str> = HashSet::new();
        for (at, t) in told.iter().enumerate() {
            let hash = if t.why.is_none() { &was[at] } else { &now[at] };
            safe.extend(hash.as_deref());
        }
        let mut changed = false;
        for (at, t) in told.iter_mut().enumerate() {
            if t.why.is_none()
                && (!t.holds.is_empty() || t.holds_foreign)
                && let Some(hash) = now[at].as_deref()
                && (round > ROUNDS || !safe.contains(hash))
            {
                t.why = Some("only_copy");
                // Another that holds it may go.
                safe.insert(hash);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// What a turn comes to: its changes but those that changed nothing, all in
/// doubt when the last look failed. So is one that holds what may be
/// another's: moved there by the turn.
fn settled(turn: &Active, failed: bool) -> Vec<Change> {
    let changes = &turn.changes;
    // A file given another name is as old as it was.
    let left: HashSet<&str> = changes
        .values()
        .filter_map(|c| match (&c.before, &c.after) {
            (State::Kept { hash, .. }, State::Absent) => Some(hash.as_str()),
            _ => None,
        })
        .collect();
    // What may be another's and is still where it was found was not moved:
    // a file that holds the same is the turn's own.
    let stays: HashSet<String> = changes
        .values()
        .filter(|c| c.doubt == Some(Doubt::Others))
        .filter_map(|c| content_of(&c.after))
        .collect();
    changes
        .values()
        .filter(|c| c.before != c.after)
        .map(|c| {
            let renamed = c.doubt == Some(Doubt::Moved)
                && matches!(&c.after, State::Kept { hash, .. } if left.contains(hash.as_str()));
            let foreign = content_of(&c.after)
                .is_some_and(|hash| turn.foreign.contains(&hash) && !stays.contains(&hash));
            Change {
                doubt: if failed || foreign {
                    Some(Doubt::Others)
                } else {
                    c.doubt.filter(|_| !renamed)
                },
                ..c.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use lanting_db::agent::connect_in_memory;
    use lanting_db::agent::conversations::{self, Role};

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

        fn path(&self, path: &str) -> PathBuf {
            self.root.path().join(path)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn remove(&self, path: &str) {
            std::fs::remove_file(self.path(path)).unwrap();
        }

        fn text(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.path(path)).ok()
        }

        /// Every name in the workspace, what was set aside too.
        fn names(&self) -> Vec<String> {
            fn list(at: &Path, root: &Path, names: &mut Vec<String>) {
                for entry in std::fs::read_dir(at).unwrap() {
                    let path = entry.unwrap().path();
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                    if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                        names.push(format!("{name}/"));
                        list(&path, root, names);
                    } else {
                        names.push(name.to_string());
                    }
                }
            }
            let mut names = Vec::new();
            list(self.root.path(), self.root.path(), &mut names);
            names.sort();
            names
        }

        fn turn(&self) -> Arc<Turn> {
            Turn::new(Arc::clone(&self.files))
        }

        /// The end of `turn`, as that of a message's reply: their turns.
        async fn done(&self, turn: &Turn) -> (String, String) {
            let pool = &self.files.pool;
            let asked = conversations::record_in_chat(pool, &self.chat, Role::User, "do")
                .await
                .unwrap()
                .unwrap();
            let reply = conversations::record_reply(pool, &self.chat, &asked, "done")
                .await
                .unwrap()
                .unwrap();
            turn.end(Some((&self.chat, &reply))).await;
            (asked, reply)
        }

        /// A message and its reply, which does `work`: their turns.
        async fn reply(&self, work: impl FnOnce(&Self)) -> (String, String) {
            let turn = self.turn();
            turn.begin().await;
            work(self);
            self.done(&turn).await
        }

        async fn told(&self, turn: &str) -> Vec<(String, &'static str, Option<&'static str>)> {
            let told = self.files.told(&self.chat, turn).await.unwrap();
            assert_eq!(told.more, 0);
            told.files
                .into_iter()
                .map(|t| (t.path, t.did, t.why))
                .collect()
        }

        async fn chosen(&self, turn: &str) -> Vec<(String, String)> {
            let told = self.files.told(&self.chat, turn).await.unwrap();
            told.files
                .into_iter()
                .filter(|t| t.restorable)
                .map(|t| (t.path, t.now))
                .collect()
        }

        async fn restore_all(&self, turn: &str) -> Restored {
            let chosen = self.chosen(turn).await;
            self.files.restore(&self.chat, turn, chosen).await.unwrap()
        }

        async fn undo(&self, id: &str, except: &[String]) -> Restored {
            self.files.undo(&self.chat, id, except).await.unwrap()
        }

        async fn restores(&self) -> Vec<(String, String, Vec<String>)> {
            files::restores(&self.files.pool, &self.chat).await.unwrap()
        }
    }

    #[tokio::test]
    async fn what_replies_changed_is_told_put_back_and_put_back_again() {
        use std::os::unix::fs::PermissionsExt as _;
        let case = Case::new().await;
        case.write("kept.txt", "kept");
        case.write("run.sh", "one");
        case.write("docs/old.md", "old");
        let run = case.path("run.sh");
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (_, first) = case.reply(|_| {}).await;
        assert!(case.told(&first).await.is_empty());
        let (asked, second) = case
            .reply(|case| {
                case.write("run.sh", "two");
                case.write("made/new.txt", "new");
                std::fs::remove_dir_all(case.path("docs")).unwrap();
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
        assert_eq!(
            case.names(),
            ["docs/", "docs/old.md", "kept.txt", "made/", "run.sh"]
        );
        assert!(case.told(&second).await.is_empty());

        // Undone whole, or, when some changed since, only as asked.
        let id = done.id.unwrap();
        case.write("docs/old.md", "the owner's since");
        let undone = case.undo(&id, &[]).await;
        assert_eq!(undone.skipped, ["docs/old.md"]);
        assert!(undone.id.is_none() && undone.restored.is_empty());
        assert_eq!(case.text("run.sh").unwrap(), "one");
        let undone = case.undo(&id, &undone.skipped).await;
        assert_eq!(undone.restored, ["made/new.txt", "run.sh"]);
        assert_eq!(case.text("run.sh").unwrap(), "three");
        assert_eq!(case.text("made/new.txt").unwrap(), "new");
        assert_eq!(case.text("docs/old.md").unwrap(), "the owner's since");
        // That one can still be, once it is as it was.
        let left = case.restores().await;
        assert_eq!(left.len(), 1);
        assert_eq!(
            (&left[0].0, left[0].2.as_slice()),
            (&id, &["docs/old.md".to_string()][..])
        );
        case.write("docs/old.md", "old");
        assert_eq!(case.undo(&id, &[]).await.restored, ["docs/old.md"]);
        assert!(case.text("docs/old.md").is_none());
        assert!(case.restores().await.is_empty());
        assert!(case.files.undo(&case.chat, &second, &[]).await.is_err());
    }

    #[tokio::test]
    async fn what_is_not_the_replies_alone_is_not_offered() {
        let case = Case::new().await;
        for name in ["since", "between", "both", "mine", "SOUL.md"] {
            case.write(name, "0");
        }
        // Before the first tool, and after: nobody's.
        let (_, first) = case
            .reply(|case| {
                case.write("since", "1");
                case.write("between", "1");
                case.write("large", &"x".repeat(6 * 1024 * 1024));
                // As the dashboard may, at the same time.
                case.write("SOUL.md", "1");
            })
            .await;
        case.write("between", "owner");
        case.write("mine", "owner");
        case.reply(|case| case.write("between", "2")).await;
        case.write("since", "owner");

        // Another is at work within the turn, begins and ends in it.
        let turn = case.turn();
        turn.begin().await;
        case.write("alone", "1");
        let other = case.turn();
        other.begin().await;
        case.write("both", "1");
        other.end(None).await;
        case.write("after", "1");
        case.done(&turn).await;
        assert_eq!(
            case.told(&first).await,
            [
                ("SOUL.md".to_string(), "changed", Some("uncertain")),
                ("after".to_string(), "added", None),
                ("alone".to_string(), "added", None),
                ("between".to_string(), "changed", Some("between")),
                ("both".to_string(), "changed", Some("uncertain")),
                ("large".to_string(), "added", Some("not_kept")),
                ("since".to_string(), "changed", Some("since")),
            ]
        );
        assert!(case.files.active().is_empty());
    }

    #[tokio::test]
    async fn one_cut_short_leaves_the_others_changes_in_doubt() {
        let case = Case::new().await;
        let turn = case.turn();
        turn.begin().await;
        let other = case.turn();
        other.begin().await;
        case.write("f", "1");
        drop(other);
        let (_, reply) = case.done(&turn).await;
        assert_eq!(
            case.told(&reply).await,
            [("f".to_string(), "added", Some("uncertain"))]
        );
        assert!(case.files.active().is_empty());
    }

    #[tokio::test]
    async fn what_changes_while_an_approval_is_waited_for_is_in_doubt() {
        let case = Case::new().await;
        let turn = case.turn();
        TURN.scope(Arc::clone(&turn), async {
            before("shell").await;
            case.write("mine", "1");
            while_waiting(async { case.write("meanwhile", "1") }).await;
            case.write("then", "1");
        })
        .await;
        let (_, reply) = case.done(&turn).await;
        assert_eq!(
            case.told(&reply).await,
            [
                ("meanwhile".to_string(), "added", Some("uncertain")),
                ("mine".to_string(), "added", None),
                ("then".to_string(), "added", None),
            ]
        );
    }

    #[tokio::test]
    async fn nor_is_it_certain_when_the_wait_is_cut_short_or_looked_into() {
        let case = Case::new().await;
        let turn = case.turn();
        TURN.scope(Arc::clone(&turn), async {
            before("shell").await;
            case.write("mine", "1");
            // Another asks what changed while the approval is waited for.
            let looked = async {
                case.write("meanwhile", "1");
                other_look(&case).await;
                case.write("still", "1");
            };
            while_waiting(looked).await;
            case.write("between", "1");
            // Stopped: the wait never ends.
            let mut wait = Box::pin(while_waiting(std::future::pending::<()>()));
            let soon = Duration::from_millis(300);
            assert!(tokio::time::timeout(soon, &mut wait).await.is_err());
            case.write("owners", "1");
        })
        .await;
        let (_, reply) = case.done(&turn).await;
        assert_eq!(
            case.told(&reply).await,
            [
                ("between".to_string(), "added", None),
                ("meanwhile".to_string(), "added", Some("uncertain")),
                ("mine".to_string(), "added", None),
                ("owners".to_string(), "added", Some("uncertain")),
                ("still".to_string(), "added", Some("uncertain")),
            ]
        );
    }

    #[tokio::test]
    async fn the_only_copy_of_a_file_is_left_alone() {
        let case = Case::new().await;
        for name in ["a", "f", "g"] {
            case.write(name, &format!("what {name} holds"));
        }
        case.write("h", "mine");
        let (_, reply) = case
            .reply(|case| {
                let mv = |from: &str, to: &str| {
                    std::fs::rename(case.path(from), case.path(to)).unwrap();
                };
                mv("a", "b");
                std::fs::create_dir(case.path("data")).unwrap();
                mv("f", "data/f");
                mv("g", "g2");
                case.write("h", "what a holds");
            })
            .await;
        assert!(case.told(&reply).await.iter().all(|t| t.2.is_none()));
        // The owner takes one's place, and something not followed another's.
        case.write("a", "the owner's");
        case.write("f/node_modules/m.js", "x");
        let told = case.files.told(&case.chat, &reply).await.unwrap().files;
        let why: Vec<_> = told.iter().map(|t| (t.path.as_str(), t.why)).collect();
        assert_eq!(
            why,
            [
                ("a", Some("since")),
                // One copy stays, so the other may go.
                ("b", Some("only_copy")),
                ("data/f", Some("only_copy")),
                ("f", Some("blocked")),
                ("g", None),
                ("g2", None),
                ("h", None),
            ]
        );
        assert_eq!(told[1].holds, [0]);
        assert_eq!(told[5].holds, [4]);
        assert!(told[0].holds.is_empty() && told[4].holds.is_empty());
        assert!(!told[1].holds_foreign);
    }

    #[tokio::test]
    async fn what_the_owner_wrote_is_left_alone_where_a_reply_moved_it() {
        // A draft of the reply's, changed by hand, then renamed on request.
        let case = Case::new().await;
        let mv = |from: &str, to: &str| {
            std::fs::rename(case.path(from), case.path(to)).unwrap();
        };
        let (asked, _) = case
            .reply(|case| {
                case.write("draft", "the reply's");
                case.write("other", "its own");
            })
            .await;
        case.write("draft", "by hand");
        case.reply(|_| {
            mv("draft", "final");
            mv("other", "moved");
        })
        .await;
        assert_eq!(
            case.told(&asked).await,
            [
                ("final".to_string(), "added", Some("only_copy")),
                ("moved".to_string(), "added", None),
            ]
        );

        // The same of a file that was there, changed by hand in between.
        let case = Case::new().await;
        let mv = |from: &str, to: &str| {
            std::fs::rename(case.path(from), case.path(to)).unwrap();
        };
        case.write("f", "0");
        let (asked, _) = case.reply(|case| case.write("f", "1")).await;
        case.write("f", "by hand");
        case.reply(|_| mv("f", "g")).await;
        assert_eq!(
            case.told(&asked).await,
            [
                ("f".to_string(), "deleted", Some("between")),
                ("g".to_string(), "added", Some("only_copy")),
            ]
        );

        // Or while an approval was waited for.
        let case = Case::new().await;
        case.write("f", "0");
        let turn = case.turn();
        TURN.scope(Arc::clone(&turn), async {
            before("shell").await;
            while_waiting(async { case.write("f", "by hand") }).await;
            std::fs::rename(case.path("f"), case.path("g")).unwrap();
        })
        .await;
        let (_, reply) = case.done(&turn).await;
        let told = case.files.told(&case.chat, &reply).await.unwrap().files;
        assert_eq!(told[0].why, Some("uncertain"));
        assert_eq!(
            (told[1].path.as_str(), told[1].why),
            ("g", Some("uncertain"))
        );
        assert!(told[1].holds_foreign && told[1].holds.is_empty());
    }

    #[test]
    fn many_only_copies_are_found_in_little_time() {
        let kept = |n: usize| State::Kept {
            mode: 0o644,
            hash: hash_of(&n.to_le_bytes()),
        };
        // Each new file holds what the one after it held before.
        let mut before = HashMap::new();
        let mut states = BTreeMap::new();
        let mut told = Vec::new();
        for n in 0..MAX_TOLD {
            let path = format!("{n:05}");
            before.insert(path.clone(), kept(n));
            let state = kept(n + 1);
            states.insert(
                path.clone(),
                Looked {
                    stamp: String::new(),
                    state: state.clone(),
                    size: 1,
                },
            );
            told.push(Told {
                path,
                did: "changed",
                now: state.to_string(),
                restorable: true,
                why: (n + 1 == MAX_TOLD).then_some("since"),
                holds: Vec::new(),
                holds_foreign: false,
            });
        }
        let begun = Instant::now();
        keep_only_copies(&mut told, &before, &HashSet::new(), &states);
        assert!(told.iter().all(|t| t.why.is_some()));
        assert!(begun.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn what_is_forgotten_of_older_replies_is_told() {
        let case = Case::new().await;
        case.write("f", "original");
        let (asked, first) = case
            .reply(|case| {
                case.write("f", "one");
                case.write("g", "one");
            })
            .await;
        let (_, second) = case.reply(|case| case.write("f", "two")).await;
        assert!(!case.files.told(&case.chat, &asked).await.unwrap().partial);
        let pool = &case.files.pool;
        for (table, turn) in [("file_changes", "turn"), ("conversations", "id")] {
            let at = if turn == "id" { "created_at" } else { "at" };
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET {at} = '2020-01-01T00:00:00.000Z' WHERE {turn} = ?1"
            )))
            .bind(&first)
            .execute(pool)
            .await
            .unwrap();
        }
        files::sweep(pool, KEPT_DAYS, &[]).await.unwrap();
        let told = case.files.told(&case.chat, &asked).await.unwrap();
        assert!(told.partial);
        assert_eq!(told.files.len(), 1);
        assert_eq!(told.files[0].why, Some("partial"));
        let told = case.files.told(&case.chat, &second).await.unwrap();
        assert!(!told.partial && told.files[0].why.is_none());
    }

    #[tokio::test]
    async fn nothing_is_written_over_what_was_not_shown_or_through_a_link() {
        let case = Case::new().await;
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("f"), "outside").unwrap();
        case.write("e", "0");
        case.write("dir/f", "0");
        let (_, reply) = case
            .reply(|case| {
                case.write("e", "1");
                case.write("dir/f", "1");
            })
            .await;
        let chosen = case.chosen(&reply).await;
        assert_eq!(chosen.len(), 2);
        std::fs::remove_dir_all(case.path("dir")).unwrap();
        std::os::unix::fs::symlink(outside.path(), case.path("dir")).unwrap();
        // All or none: `e` stays as it is as well.
        for more in [None, Some("../f"), Some("never")] {
            let mut chosen = chosen.clone();
            chosen.extend(more.map(|path| (path.into(), "absent".into())));
            let done = case.files.restore(&case.chat, &reply, chosen).await;
            let done = done.unwrap();
            assert!(done.restored.is_empty() && done.id.is_none(), "{done:?}");
            assert!(!done.skipped.is_empty());
            assert_eq!(case.text("e").unwrap(), "1");
        }
        let there = std::fs::read_to_string(outside.path().join("f")).unwrap();
        assert_eq!(there, "outside");
        assert_eq!(
            case.told(&reply).await,
            [
                ("dir/f".to_string(), "changed", Some("blocked")),
                ("e".to_string(), "changed", None),
            ]
        );
        assert!(case.restores().await.is_empty());
        assert_eq!(case.names(), ["dir", "e"]);
    }

    #[tokio::test]
    async fn a_file_and_a_folder_of_one_name_take_each_others_place() {
        let case = Case::new().await;
        case.write("a", "file");
        case.write("b/c/deep", "folder");
        let was = case.names();
        let (_, reply) = case
            .reply(|case| {
                case.remove("a");
                case.write("a/x/new", "new");
                std::fs::remove_dir_all(case.path("b")).unwrap();
                case.write("b", "now a file");
            })
            .await;
        assert!(case.told(&reply).await.iter().all(|t| t.2.is_none()));
        let done = case.restore_all(&reply).await;
        assert_eq!(done.restored.len(), 4, "{done:?}");
        assert_eq!(case.names(), was);
        assert_eq!(case.text("a").unwrap(), "file");
        assert_eq!(case.text("b/c/deep").unwrap(), "folder");
        case.undo(&done.id.unwrap(), &[]).await;
        assert_eq!(case.names(), ["a/", "a/x/", "a/x/new", "b"]);
        assert_eq!(case.text("b").unwrap(), "now a file");

        // With something in the folder that is not followed, none is.
        case.write("a/node_modules/m.js", "theirs");
        let told = case.told(&reply).await;
        assert_eq!(told[0], ("a".to_string(), "deleted", Some("blocked")));
        let now = case.names();
        let mut chosen = case.chosen(&reply).await;
        chosen.push(("a".into(), "absent".into()));
        let done = case.files.restore(&case.chat, &reply, chosen).await;
        assert_eq!(done.unwrap().skipped, ["a"]);
        assert_eq!(case.names(), now);
        assert_eq!(case.text("a/x/new").unwrap(), "new");
        assert_eq!(case.text("b").unwrap(), "now a file");
        assert!(case.restores().await.is_empty());
    }

    #[tokio::test]
    async fn a_swap_that_fails_midway_leaves_all_as_it_was() {
        let case = Case::new().await;
        case.write("a", "a");
        case.write("z/old", "old");
        case.write("taken", "somebody's");
        let stamp_of = |path: &str| Some(stamp(&std::fs::metadata(case.path(path)).unwrap()));
        let data = Arc::new(b"\0new".to_vec());
        let one = |path: &str, there: Option<String>, new: bool| Swap {
            path: path.into(),
            there,
            wanted: new.then(|| (Arc::clone(&data), 0o644)),
        };
        let was = case.names();
        // The last one's name is not free, or is not what it was.
        for last in [
            one("taken", None, true),
            one("taken", Some("1:2:3.4:5.6:420".into()), true),
        ] {
            let swaps = [
                one("a", stamp_of("a"), true),
                one("made/by/it", None, true),
                one("z/old", stamp_of("z/old"), false),
                one("z", None, true),
                last,
            ];
            let (swapped, left) = swap(case.root.path(), &swaps);
            assert_eq!(swapped.unwrap_err().0, "taken");
            assert!(left.is_empty());
            let now: Vec<_> = case.names();
            let files: Vec<_> = now.iter().filter(|n| !n.starts_with("made/")).collect();
            assert_eq!(files, was.iter().collect::<Vec<_>>());
            assert_eq!(case.text("a").unwrap(), "a");
            assert_eq!(case.text("z/old").unwrap(), "old");
            assert_eq!(case.text("taken").unwrap(), "somebody's");
        }
    }

    #[tokio::test]
    async fn a_file_from_where_nothing_is_followed_is_in_doubt() {
        let case = Case::new().await;
        case.write("node_modules/only.txt", "the only copy");
        case.write("here.txt", "renamed");
        let old = SystemTime::now() - Duration::from_secs(3600);
        for path in ["node_modules/only.txt", "here.txt"] {
            let file = std::fs::File::options().write(true).open(case.path(path));
            file.unwrap().set_modified(old).unwrap();
        }
        let (_, reply) = case
            .reply(|case| {
                let mv = |from: &str, to: &str| {
                    std::fs::rename(case.path(from), case.path(to)).unwrap();
                };
                mv("node_modules/only.txt", "only.txt");
                mv("here.txt", "there.txt");
            })
            .await;
        assert_eq!(
            case.told(&reply).await,
            [
                ("here.txt".to_string(), "deleted", None),
                ("only.txt".to_string(), "added", Some("moved")),
                ("there.txt".to_string(), "added", None),
            ]
        );
        // Chosen all the same, it can be had again.
        let done = case.restore_all(&reply).await;
        assert!(case.text("only.txt").is_none());
        case.undo(&done.id.unwrap(), &[]).await;
        assert_eq!(case.text("only.txt").unwrap(), "the only copy");
    }

    #[tokio::test]
    async fn what_a_turn_under_way_needs_is_not_swept() {
        let case = Case::new().await;
        case.write("f", "before");
        let turn = case.turn();
        turn.begin().await;
        case.write("f", "after");
        // A look within the turn, and all that is old goes.
        let other = case.turn();
        other.begin().await;
        other.end(None).await;
        {
            let mut known = case.files.known.lock().await;
            case.files.sweep(&mut known).await.unwrap();
        }
        let (_, reply) = case.done(&turn).await;
        case.restore_all(&reply).await;
        assert_eq!(case.text("f").unwrap(), "before");
    }

    #[tokio::test]
    async fn what_cannot_be_looked_at_is_not_held_to_be_gone() {
        let case = Case::new().await;
        case.write("f", "0");
        let turn = case.turn();
        turn.begin().await;
        case.write("f", "1");
        other_look(&case).await;
        // Nothing is followed any more: what was found is still recorded.
        let hidden = case.root.path().with_extension("hidden");
        std::fs::rename(case.root.path(), &hidden).unwrap();
        let (_, reply) = case.done(&turn).await;
        std::fs::rename(&hidden, case.root.path()).unwrap();
        assert_eq!(
            case.told(&reply).await,
            [("f".to_string(), "changed", Some("uncertain"))]
        );
        // And that there may be more.
        let told = case.files.told(&case.chat, &reply).await.unwrap();
        assert!(told.partial);

        // Nor is what a folder holds that cannot be listed.
        case.write("shut/f", "0");
        case.reply(|_| {}).await;
        let seen = walk(case.root.path()).unwrap();
        assert_eq!(seen.seen.len(), 2);
        assert!(seen.unread.is_empty());
    }

    async fn other_look(case: &Case) {
        let mut known = case.files.known.lock().await;
        case.files.look(&mut known, &HashSet::new()).await.unwrap();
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
                case.write(".archive/old/SKILL.md", "x");
                case.write(".part-1/SKILL.md", "x");
                std::os::unix::fs::symlink("/etc/passwd", case.path("link")).unwrap();
            })
            .await;
        let done = case.restore_all(&reply).await;
        assert_eq!(done.restored, ["f"]);
        // The runtime starts again: what is known comes from the database.
        let again = Files::new(case.root.path().to_path_buf(), case.files.pool.clone());
        let undone = again.undo(&case.chat, &done.id.unwrap(), &[]).await;
        assert_eq!(undone.unwrap().restored, ["f"]);
        let told = again.told(&case.chat, &reply).await.unwrap().files;
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((told[0].path.as_str(), told[0].why), ("f", None));
        // Not a turn of this chat, or of its branch.
        assert!(again.told("other", &reply).await.unwrap().files.is_empty());
        conversations::rewind(
            &case.files.pool,
            &case.chat,
            conversations::Rewind::Regenerate(Some(&reply)),
        )
        .await
        .unwrap();
        let told = again.told(&case.chat, &reply).await.unwrap();
        assert!(told.files.is_empty());
    }

    #[test]
    fn contents_read_back_packed_or_plain() {
        let root = tempfile::tempdir().unwrap();
        let noise: Vec<u8> = (0u32..4000)
            .flat_map(|i| Sha256::digest(i.to_le_bytes()).to_vec())
            .collect();
        for (body, packed) in [(b"a".repeat(9000), 1), (noise, 0), (Vec::new(), 0)] {
            std::fs::write(root.path().join("f"), &body).unwrap();
            let seen = walk(root.path()).unwrap().seen.remove(0);
            let content = read(root.path(), &seen).unwrap().unwrap();
            assert_eq!(content.data[0], packed);
            assert_eq!(unpacked(&content.data).unwrap(), body);
        }
    }

    #[tokio::test]
    async fn only_tools_that_may_write_begin_a_turn() {
        let case = Case::new().await;
        TURN.scope(case.turn(), async {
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
