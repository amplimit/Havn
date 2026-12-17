//! Access to files inside an agent's workspace that never follows a path
//! the agent controls.
//!
//! The gateway runs as root and the workspace is writable by the sandboxed
//! agent, which can replace any entry with a symlink, a FIFO or a directory
//! at any moment. Every operation here therefore resolves names relative to
//! an already-open directory handle (through `/proc/self/fd/<fd>/<name>`,
//! which does not re-walk the directory's own path), refuses to follow a
//! symlink in the final component (`O_NOFOLLOW`), never blocks on special
//! files (`O_NONBLOCK`) and only reads or writes regular files. What it
//! creates gets the owner of the directory it is in: under a root gateway
//! that is the agent's own host uid, and the agent must be able to change
//! what the gateway writes for it.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

const NOFOLLOW_FLAGS: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// Why [`WorkspaceDir::read_bytes`] refused a file over its limit, apart
/// from one that is not a regular file (both `InvalidData`).
#[derive(Debug)]
pub struct TooLarge(String);

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TooLarge {}

impl TooLarge {
    /// Whether `e` is one.
    #[must_use]
    pub fn is(e: &io::Error) -> bool {
        e.get_ref().is_some_and(|inner| inner.is::<Self>())
    }
}

/// An open directory inside (or equal to) an agent workspace.
#[derive(Debug)]
pub struct WorkspaceDir {
    dir: File,
}

impl WorkspaceDir {
    /// Open `path` as a directory. The final component must not be a
    /// symlink; the components above it must be gateway-owned (the
    /// workspace root and the agent's directory under it are).
    pub fn open(path: &Path) -> io::Result<Self> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | NOFOLLOW_FLAGS)
            .open(path)?;
        Ok(Self { dir })
    }

    /// Open the subdirectory `name`. `Ok(None)` when it does not exist.
    pub fn subdir(&self, name: &str) -> io::Result<Option<Self>> {
        match Self::open(&self.child(name)?) {
            Ok(dir) => Ok(Some(dir)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Read the regular file `name`, refusing files larger than
    /// `max_bytes`. `Ok(None)` when it does not exist.
    pub fn read_bytes(&self, name: &str, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        require_regular(name, &meta)?;
        if meta.len() > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                TooLarge(format!("{name} is larger than {max_bytes} bytes")),
            ));
        }
        let mut bytes = Vec::new();
        io::Read::by_ref(&mut file)
            .take(max_bytes)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    /// Read the regular file `name` as UTF-8 (lossily), refusing files
    /// larger than `max_bytes`. `Ok(None)` when it does not exist.
    pub fn read_text(&self, name: &str, max_bytes: u64) -> io::Result<Option<String>> {
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        require_regular(name, &meta)?;
        if meta.len() > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name} is larger than {max_bytes} bytes"),
            ));
        }
        let mut bytes = Vec::new();
        io::Read::by_ref(&mut file)
            .take(max_bytes)
            .read_to_end(&mut bytes)?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// The first `max_bytes` of the regular file `name` as UTF-8 (lossily),
    /// and whether there is more. `Ok(None)` when it does not exist.
    pub fn read_text_start(
        &self,
        name: &str,
        max_bytes: u64,
    ) -> io::Result<Option<(String, bool)>> {
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        require_regular(name, &meta)?;
        let mut bytes = Vec::new();
        io::Read::by_ref(&mut file)
            .take(max_bytes)
            .read_to_end(&mut bytes)?;
        let more = meta.len() > bytes.len() as u64;
        // A character cut at the end is left out, not mangled.
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text.to_string(),
            Err(e) if e.error_len().is_none() => {
                String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
            }
            Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
        };
        Ok(Some((text, more)))
    }

    /// Replace the contents of the regular file `name`, creating it if
    /// needed.
    pub fn write_text(&self, name: &str, contents: &str) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o644)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)?;
        require_regular(name, &file.metadata()?)?;
        self.give_to_owner(&file)?;
        file.set_len(0)?;
        file.write_all(contents.as_bytes())
    }

    /// Create the regular file `name` with `contents` unless an entry of
    /// any kind already has that name.
    pub fn create_if_missing(&self, name: &str, contents: &str) -> io::Result<()> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)
        {
            Ok(mut file) => {
                self.give_to_owner(&file)?;
                file.write_all(contents.as_bytes())
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Create the regular file `name` with `contents`; false when an entry
    /// of any kind already has that name. It is written under a passing
    /// name and linked into place whole, so `name` is never seen half
    /// written, not even after a crash.
    pub fn create_new(&self, name: &str, contents: &[u8]) -> io::Result<bool> {
        if self.has(name)? {
            return Ok(false);
        }
        // Not a name anything else could have taken, or guess.
        let part = format!(".part-{}", uuid::Uuid::now_v7().simple());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(&part)?)?;
        let linked = self
            .give_to_owner(&file)
            .and_then(|()| file.write_all(contents))
            .and_then(|()| file.sync_data())
            .and_then(|()| std::fs::hard_link(self.child(&part)?, self.child(name)?));
        let _ = self.remove(&part);
        match linked {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Create the regular file `name` with `contents` and `mode`; an error
    /// when an entry of any kind has that name.
    pub fn create_with_mode(&self, name: &str, contents: &[u8], mode: u32) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(NOFOLLOW_FLAGS)
            .open(self.child(name)?)?;
        file.write_all(contents)?;
        self.give_to_owner(&file)?;
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        file.sync_data()
    }

    /// Move the entry `name` to `to`, as `as_name` there, where no entry but
    /// an empty directory may have that name. A link is moved itself.
    pub fn move_dir(&self, name: &str, to: &Self, as_name: &str) -> io::Result<()> {
        if !std::fs::symlink_metadata(self.child(name)?)?.is_dir() && to.has(as_name)? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        std::fs::rename(self.child(name)?, to.child(as_name)?)
    }

    /// Remove the directory `name` and what it holds, not through links.
    pub fn remove_tree(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_dir_all(self.child(name)?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Whether an entry of any kind has the name `name`.
    pub fn has(&self, name: &str) -> io::Result<bool> {
        match std::fs::symlink_metadata(self.child(name)?) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Create the subdirectory `name` unless an entry of any kind already
    /// has that name (mkdir does not follow a symlink there).
    pub fn create_subdir_if_missing(&self, name: &str) -> io::Result<()> {
        match std::fs::create_dir(self.child(name)?) {
            Ok(()) => {
                let created = Self::open(&self.child(name)?)?;
                self.give_to_owner(&created.dir)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Let every user read this directory, as far as they cannot.
    pub fn open_up(&self) -> io::Result<()> {
        let mode = std::os::unix::fs::PermissionsExt::mode(&self.dir.metadata()?.permissions());
        if mode & 0o055 == 0o055 {
            return Ok(());
        }
        self.set_mode(mode & 0o7777 | 0o055)
    }

    /// Give this directory `mode`, whatever the umask made of it.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        self.dir
            .set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
    }

    /// How many entries of any kind this directory has, counting up to
    /// `max`.
    pub fn entry_count(&self, max: usize) -> io::Result<usize> {
        Ok(std::fs::read_dir(self.proc_path())?.take(max).count())
    }

    /// `StorageFull` unless the filesystem has `bytes` free for an
    /// unprivileged user: the root gateway leaves alone what the
    /// filesystem keeps back for root.
    pub fn require_free(&self, bytes: u64) -> io::Result<()> {
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `fstatvfs` writes the struct for an open directory fd.
        if unsafe { libc::fstatvfs(self.dir.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: initialised by the successful call above.
        let stat = unsafe { stat.assume_init() };
        #[allow(
            clippy::useless_conversion,
            reason = "the field types differ between targets"
        )]
        let free = u64::from(stat.f_bavail).saturating_mul(u64::from(stat.f_frsize));
        if free < bytes {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                format!("{free} bytes free, {bytes} needed"),
            ));
        }
        Ok(())
    }

    /// Give `file`, created or opened in this directory, the directory's
    /// owner and group.
    fn give_to_owner(&self, file: &File) -> io::Result<()> {
        let dir = self.dir.metadata()?;
        let meta = file.metadata()?;
        if (meta.uid(), meta.gid()) != (dir.uid(), dir.gid()) {
            std::os::unix::fs::fchown(file, Some(dir.uid()), Some(dir.gid()))?;
        }
        Ok(())
    }

    /// Remove the entry `name` (unlinking a symlink itself, never its
    /// target). Missing entries are fine.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_file(self.child(name)?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Names and metadata of the regular files among the first `max`
    /// entries directly in this directory whose names `accept` (symlinks
    /// and other entry types are skipped). Every entry counts towards
    /// `max`, so a directory with millions of them costs at most `max`
    /// lookups.
    pub fn regular_files(
        &self,
        accept: impl Fn(&str) -> bool,
        max: usize,
    ) -> io::Result<Vec<(String, Metadata)>> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(self.proc_path())?.take(max) {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !accept(&name) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(self.child(&name)?) else {
                continue;
            };
            if meta.file_type().is_file() {
                files.push((name, meta));
            }
        }
        Ok(files)
    }

    /// Names and metadata of the entries among the first `max` directly in
    /// this directory, of any type, without following links, and whether
    /// there were more. Every entry counts towards `max`, a name that is not
    /// UTF-8 (left out) too, so a directory with millions of them costs at
    /// most `max` lookups.
    pub fn entries(&self, max: usize) -> io::Result<(Vec<(String, Metadata)>, bool)> {
        let mut found = Vec::new();
        let mut more = false;
        for (seen, entry) in std::fs::read_dir(self.proc_path())?.enumerate() {
            if seen == max {
                more = true;
                break;
            }
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if let Ok(meta) = std::fs::symlink_metadata(self.child(&name)?) {
                found.push((name, meta));
            }
        }
        Ok((found, more))
    }

    /// Where the link `name` points, as written; never followed.
    pub fn link_target(&self, name: &str) -> io::Result<String> {
        Ok(std::fs::read_link(self.child(name)?)?
            .to_string_lossy()
            .into_owned())
    }

    fn proc_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.dir.as_raw_fd()))
    }

    fn child(&self, name: &str) -> io::Result<PathBuf> {
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid workspace entry name {name:?}"),
            ));
        }
        Ok(self.proc_path().join(name))
    }
}

fn require_regular(name: &str, meta: &Metadata) -> io::Result<()> {
    if meta.file_type().is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name} is not a regular file"),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lanting-agent-files-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn reads_and_writes_regular_files() {
        let root = scratch();
        let ws = WorkspaceDir::open(&root).expect("open");
        assert_eq!(ws.read_text("SOUL.md", 1024).expect("read"), None);
        ws.write_text("SOUL.md", "first version").expect("write");
        ws.write_text("SOUL.md", "second").expect("rewrite");
        assert_eq!(
            ws.read_text("SOUL.md", 1024).expect("read").as_deref(),
            Some("second")
        );
        ws.create_if_missing("SOUL.md", "ignored").expect("exists");
        assert_eq!(
            ws.read_text("SOUL.md", 1024).expect("read").as_deref(),
            Some("second")
        );
        ws.remove("SOUL.md").expect("remove");
        ws.remove("SOUL.md").expect("remove missing");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_new_file_is_created_whole_and_never_over_another() {
        let root = scratch();
        let ws = WorkspaceDir::open(&root).expect("open");
        assert!(ws.create_new("a.jpg", b"first").expect("create"));
        assert!(!ws.create_new("a.jpg", b"second").expect("taken"));
        assert_eq!(std::fs::read(root.join("a.jpg")).expect("a"), b"first");
        let outside = scratch().join("secret");
        std::fs::write(&outside, "host secret").expect("outside file");
        symlink(&outside, root.join("b.jpg")).expect("symlink");
        assert!(!ws.create_new("b.jpg", b"owned").expect("taken"));
        assert_eq!(
            std::fs::read_to_string(&outside).expect("outside"),
            "host secret"
        );
        // Nothing is left under the passing name.
        let names: Vec<String> = std::fs::read_dir(&root)
            .expect("list")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.starts_with(".part-")), "{names:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn symlinks_are_never_followed() {
        let root = scratch();
        let outside = scratch().join("secret");
        std::fs::write(&outside, "host secret").expect("outside file");
        symlink(&outside, root.join("USER.md")).expect("symlink");
        let ws = WorkspaceDir::open(&root).expect("open");

        assert!(
            ws.read_text("USER.md", 1024).is_err(),
            "read through symlink"
        );
        assert!(
            ws.write_text("USER.md", "owned").is_err(),
            "write through symlink"
        );
        ws.create_if_missing("USER.md", "owned")
            .expect("leaves the link alone");
        assert_eq!(
            std::fs::read_to_string(&outside).expect("outside"),
            "host secret"
        );

        ws.remove("USER.md").expect("unlink the symlink");
        assert!(outside.exists(), "the target survives");

        let dangling = root.join("HEARTBEAT.md");
        symlink(root.join("../created-by-gateway"), &dangling).expect("dangling");
        ws.create_if_missing("HEARTBEAT.md", "x")
            .expect("leaves the link alone");
        assert!(!root.join("../created-by-gateway").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn symlinked_directories_are_not_entered() {
        let root = scratch();
        let elsewhere = scratch();
        std::fs::write(elsewhere.join("report.md"), "host data").expect("file");
        symlink(&elsewhere, root.join(".curator")).expect("dir symlink");
        let ws = WorkspaceDir::open(&root).expect("open");
        assert!(ws.subdir(".curator").is_err());
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&elsewhere).ok();
    }

    #[test]
    fn listing_skips_non_regular_entries() {
        let root = scratch();
        std::fs::write(root.join("a.md"), "a").expect("a");
        symlink("/etc/hostname", root.join("b.md")).expect("b");
        std::fs::create_dir(root.join("c.md")).expect("c");
        let ws = WorkspaceDir::open(&root).expect("open");
        let names: Vec<String> = ws
            .regular_files(|name| name.ends_with(".md"), 10)
            .expect("list")
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, vec!["a.md".to_string()]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn oversized_and_special_files_are_refused() {
        let root = scratch();
        std::fs::write(root.join("big.md"), "x".repeat(2048)).expect("big");
        let ws = WorkspaceDir::open(&root).expect("open");
        assert!(ws.read_text("big.md", 1024).is_err());
        let fifo = std::ffi::CString::new(root.join("pipe.md").to_str().expect("utf8")).expect("c");
        // SAFETY: mkfifo with a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
        assert!(
            ws.read_text("pipe.md", 1024).is_err(),
            "FIFO must not block or be read"
        );
        assert!(ws.read_text("../escape", 1024).is_err());
        std::fs::remove_dir_all(&root).ok();
    }
}
