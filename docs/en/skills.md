# Skills

**English** | [简体中文](../zh/skills.md)

A skill is a directory in the agent's workspace, `skills/<name>/SKILL.md`: YAML front matter with a `name` and a `description` (both required, and optionally `version` and `triggers`), then a Markdown body of at most 100 KB.

```markdown
---
name: code-review
description: Reviews a diff against the team's checklist.
triggers: [review, PR, diff]
---

Look at the diff first. Check that every change has a test.
```

The runtime indexes every `skills/*/SKILL.md` in the agent's database, and looks before each message, heartbeat and cron job whether any was added, changed or removed: a change works from the next one on, however it was made, without a restart. A reply under way keeps the skills it started with. A skill that cannot be used (its file does not parse or cannot be read, its directory is a link, or another has its name) is left out, and the agent's **skills** page says why. For each message, heartbeat and cron job, the three skills that best match its text (keyword search over name, description and body) are added to the system prompt for that turn only, under "Skills available right now", with the directory each is in, for the files it brings. The matches are counted as uses.

- **`skill_manage`** lets the agent create, update, delete, list, pin and unpin its skills. It writes `skills/<name>/SKILL.md` (names of lowercase letters, digits, `-` and `_`, up to 64) and indexes it at once, so a new skill can match from the next message on; delete removes the directory and its index entry. The agent gets the tool with `permissions.can_install_skills` (on by default); without it, skills in the workspace are still read.
- **Installing a skill from the dashboard** (the agent's **skills** page, for its owner, where `permissions.can_install_skills` is on): drop or choose a file, or give an address. A file is a `.md` (taken as the `SKILL.md`), a `.zip` or a `.tar.gz`, up to 25 MB. An address, https and public, is that of such a file, or of a repository on GitHub, GitLab, Gitea or Forgejo, or of a folder in one, as its page is addressed (`https://github.com/<owner>/<repository>/tree/<branch>/<folder>`; a branch with a `/` in its name is not told from the folder). The gateway downloads the archive the host makes of it, without git, and from public addresses only. What it holds is shown first: each `SKILL.md` as plain text, and the list of its files; then those ticked are installed, as they were shown, and work from the next message on. One without a name or a description is given them there. One of the same name is replaced when that is ticked, and the old one moved to `.archive/` in the workspace, as is one removed there. There is no store of skills. **Install only what you trust:** a skill's text is put in the agent's prompt, and the agent may run its scripts, in its sandbox and with its network access and secrets.
- **Installing a skill by hand**: copy its directory into the workspace's `skills/` (by default `~/.local/share/lanting/agents/<agent-id>/workspace/skills/` of the gateway's user, under `workspace_root`), give it the workspace's owner (`chown -R --reference=<workspace> <workspace>/skills/<name>`), and it works from the next message on. Removing the directory takes the skill out of use; its uses and pin are kept for when it is back, as they are when it is given another name in the same directory.
- **Skills for every agent.** The gateway's operator gives every agent the skills in `shared-skills/skills/`, in the directory of the gateway's database (by default `~/.local/share/lanting/`), installed as above on the dashboard's **skills** page (in the sidebar), or put there by hand, readable by all (`chmod -R a+rX`). Change what is in `shared-skills/`, not the directory itself: running agents keep the one they started with. Each agent has that directory read-only: it neither changes them nor retires them. Where an agent has a skill of its own with the same name, the one for every agent is used, and the agent's page says so.
- **Rules on skills.** `shared-skills/rules.toml` says which skills agents may use:

  ```toml
  only_allowed = false             # true: only those in [[allowed]], and those for every agent

  [[blocked]]
  sha256 = "9f86d0…"               # of its SKILL.md, as `sha256sum` gives it
  reason = "sends files away"      # told to whoever installs it, and to the agent

  [[blocked]]
  name = "free-crypto"             # in any case; a skill can be given another name

  [[blocked]]
  source = "github.com/mallory"    # a host, an owner or a repository: nothing is installed from it, nor through a redirect to it

  [[allowed]]
  sha256 = "2c26b4…"               # by hash alone
  ```

  An entry has one of `sha256`, `name` and `source`; a mirror elsewhere is another source. Write the file beside and rename it in place, as an empty one is no rules; the dashboard writes it anew, without comments.

  They are checked when a skill is installed, and by each agent when it looks at its skills, so they hold for one copied into a workspace, or written by the agent, as well. The pages of skills show each one's hash. A hash tells exact copies only: one changed letter in `SKILL.md` gives another, and a file beside it does not count. A rule keeps a skill out of the agent's prompt; it is no sandbox, and an agent with file or shell access can still read the file. When `rules.toml` cannot be read, is a link, or `shared-skills/` is not there for an agent, agents use none of their own skills and nothing is installed until it can. Both take effect from each agent's next message on. On a gateway with `trust_header` there is no account above the teams, so the dashboard shows them and they are changed on the host; on any other the dashboard changes them (`GET /skills`, `PUT /skills/rules`), audited as `shared_skill.installed`, `shared_skill.removed` and `skill_rules.updated`.
- **Curator.** Every 7 days, when the agent has had no message for 2 hours, a curator pass archives skills neither used nor changed for 90 days and used fewer than 5 times, moving them to `.archive/` in the workspace (one put back under `skills/` is active again), then asks the model for a plan to merge overlapping skills, writes each merged skill and archives the ones it absorbed. Pinned skills are left out of both. Each pass writes a report to `.curator/` in the workspace.
- The agent's **skills** page in the dashboard lists its active and archived skills with their uses and last use, pins and unpins them (`POST /agents/{id}/skills/{name}/pin` and `/unpin`, while the agent runs), and shows the curator's reports.
