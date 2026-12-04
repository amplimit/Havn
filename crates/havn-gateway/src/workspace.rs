//! Per-agent workspace directory management.
//!
//! Each agent owns a directory at `<workspace_root>/<agent_id>/workspace/`
//! containing the bootstrap files defined in spec §5.3 plus a `skills/`
//! subdirectory. Files are created empty — the runtime silently skips
//! empty bootstrap files at session start (spec §5.3: "Empty files are
//! skipped silently"). A `README.md` explains the layout to anyone who
//! opens the workspace by hand.

use std::path::Path;

const README: &str = "# This agent's workspace

This directory contains files the agent reads at every session start:

- `SOUL.md` — Persona + identity (tone, values, communication style, name, purpose).
- `HEARTBEAT.md` — Periodic self-tick instructions (spec §9.6).

Both are optional and user-editable. Empty files are silently skipped.
What the agent should know about you is in its memory (the dashboard's
memory page), each fact private or public; an earlier `USER.md` became a
public fact there and is kept as `USER.md.bak`.
Mid-session edits do not retroactively change a running session — see the
frozen-prompt invariant in spec §9.4. (`HEARTBEAT.md` is the deliberate
exception: re-read on every heartbeat tick.)

`skills/` holds workspace-installed and agent-created skills.
The agent's database (conversations, typed memory, skill index) is not
here: it is `../db/agent.db`, which only the agent's runtime reads and
writes, not the programs its tools run.

Earlier drafts of havn shipped four bootstrap files (SOUL, IDENTITY, USER,
MEMORY, HEARTBEAT). v0.6 collapsed them into SYSTEM.md; v0.7 renamed it to
SOUL.md. The runtime still tolerates the old filenames for existing workspaces.
";

const BOOTSTRAP_FILES: &[&str] = &["SOUL.md", "HEARTBEAT.md"];

/// Create the workspace directory and all bootstrap files if they don't already exist.
/// Idempotent — safe to call on an existing workspace.
pub async fn ensure(workspace_dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    tokio::fs::create_dir_all(workspace_dir).await?;
    // Only the gateway goes through the agent's directory: no other host
    // user reaches the workspace, or runs a setuid file an agent left in
    // it.
    if let Some(agent_dir) = workspace_dir.parent() {
        tokio::fs::set_permissions(agent_dir, std::fs::Permissions::from_mode(0o700)).await?;
    }
    let workspace_dir = workspace_dir.to_path_buf();
    // The workspace is agent-writable: create missing entries without
    // following anything the agent may have put there.
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let ws = crate::agent_files::WorkspaceDir::open(&workspace_dir)?;
        ws.create_subdir_if_missing("skills")?;
        ws.create_if_missing("README.md", README)?;
        for name in BOOTSTRAP_FILES {
            ws.create_if_missing(name, "")?;
        }
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn creates_full_layout() {
        let dir = tempdir();
        let workspace = dir.join("workspace");
        ensure(&workspace).await.expect("create");
        for name in BOOTSTRAP_FILES {
            assert!(workspace.join(name).exists(), "{name} missing");
        }
        assert!(workspace.join("README.md").exists());
        assert!(workspace.join("skills").is_dir());
    }

    #[tokio::test]
    async fn only_the_gateway_enters_the_agent_directory() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempdir();
        let workspace = dir.join("agent").join("workspace");
        ensure(&workspace).await.expect("create");
        let mode = std::fs::metadata(dir.join("agent"))
            .expect("agent dir")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[tokio::test]
    async fn idempotent_does_not_overwrite_user_content() {
        let dir = tempdir();
        let workspace = dir.join("workspace");
        ensure(&workspace).await.expect("first");

        let soul = workspace.join("SOUL.md");
        tokio::fs::write(&soul, "user content")
            .await
            .expect("write");

        ensure(&workspace).await.expect("second");
        let after = tokio::fs::read_to_string(&soul).await.expect("read");
        assert_eq!(after, "user content");
    }

    #[tokio::test]
    async fn does_not_create_legacy_bootstrap_files() {
        // v0.7 creates SOUL.md (not SYSTEM.md). Legacy filenames like
        // IDENTITY.md / MEMORY.md / SYSTEM.md are not created — the
        // runtime's BootstrapFiles loader still reads them when present.
        let dir = tempdir();
        let workspace = dir.join("workspace");
        ensure(&workspace).await.expect("create");
        for legacy in ["SYSTEM.md", "IDENTITY.md", "MEMORY.md"] {
            assert!(
                !workspace.join(legacy).exists(),
                "{legacy} should not be created in v0.7"
            );
        }
    }

    fn tempdir() -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("havn-test-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&p).expect("mkdir");
        p
    }
}
