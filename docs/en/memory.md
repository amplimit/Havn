# Memory

**English** | [简体中文](../zh/memory.md)

## Facts

Each fact the agent saves is private or public. Private facts about its owner (who they are, what they like, what they work on) are in every private chat of the owner's, on any channel, never in a group's; elsewhere the agent reaches them only with `memory_search`, which waits for the owner's review unless they allowed it (see [Tools in other people's conversations](chats.md#tools-in-other-peoples-conversations)). Public facts, what anyone who can talk to the bot may know (a name, how to address them, a language, public work), are in the prompt of every chat, other people's and groups' too, as is `SOUL.md`, the file the agent's settings page edits under "bootstrap files" (scheduled tasks and webhooks have `SOUL.md` only): up to 100 of them, the most recently used first, each cut to 2,000 characters, as many as fit in 4,000 (one that does not fit is left out, the next ones still given), and they do not age out. Everything the agent saves is private. In the owner's own private chats it may suggest that a fact be public (`suggest_public`); only the owner makes a fact public, from the dashboard: under the reply that saved it, or on the memory page, which filters by private, suggested public and public. A fact the agent only repeats keeps its visibility; a change by the agent to a public fact goes back to private, suggested public, until the owner approves the new text, and a fact it forgets is no longer shown. The owner's switch, either way, is audited as `memory.visibility`, and what others read while a fact was public cannot be taken back. This holds for the agent's memory tools: its file tools and shell commands can change its own files (`SOUL.md` among them), and, unless the agent runs under the namespace spawner with Landlock, its database too (it is outside the workspace, where Landlock keeps the tools from it), so file and shell access in chats that carry untrusted content is the boundary. A fact made private again gets its whole lifetime from then. `USER.md` is no longer read: on upgrade, a non-empty one became one public `identity` fact (key `USER.md`) and was renamed `USER.md.bak` (`USER.md.bak.1`, ... when that name was taken); if reading or saving it failed (logged), it is not tried again and the file is left as `USER.md`, unread; the agent's file tools can still read that file in any chat, so delete it if what it says should not stay in the workspace.

## Topic pages

What needs more room than a fact goes on a topic page: a project's state, how a setup works, what was decided and why.

- **Pages.** There is one page a topic, named by a slug (lower-case letters, digits and `-`). Each page has a title, a one-line summary and an optional domain, and it links to other pages with `[[slug]]`.
- **The agent's tools.** The agent writes a page with `page_write` and reads one with `page_read`, which also lists the pages it links to and the pages that link to it. To change a page that exists, `page_write` needs the version `page_read` gave, so a page changed since is not overwritten. `page_forget` forgets a page.
- **Searching.** In the owner's own private chats, `memory_search` finds pages by their words, as it finds facts, unless it is asked for some kinds of facts only.
- **The index.** Like the saved facts, the index of pages is in every private chat of the owner's: one line a page, grouped by domain. It lists the pages written last, up to 200 of them and 8,000 characters, and says when there are more. A page itself is read when needed.
- **Who can change them.** Pages are private. Only the owner's conversations write or forget them. In someone else's conversation, `page_read` waits for the owner's review, as `memory_search` does.
- **History.** Each write keeps the version it replaced, and a forget keeps the last version; the newest 20 versions of a page are kept.
- **Size limits.** A page is at most 100 KB, and an agent keeps at most 500 pages. The pages the agent wrote hold together no more than the owner's chats with it, or 64 KB when those hold less; a write past that which makes a page larger is refused. Pages the owner wrote do not count.

## Dreaming

A dreaming pass reads what the agent knows about its owner against the owner's own chats with it. In turn, it:

- **Checks facts.** It corrects a fact that a message of the owner's shows is wrong or out of date; the old value is kept as history. It marks a fact as only inferred when the owner's message shows it was a guess or a plan.
- **Merges facts** of one kind that say the same thing.
- **Adds facts** the chats state and memory does not hold: preferences and corrections, what the owner uses and works on, decisions, what failed. It reads the turns not read yet (the first pass looks back 7 days). A chat the owner wrote in within the last hour (or within `idle_minutes`, when that is shorter) waits for a later pass, and so do the turns after its first unread one; a pass started with **run now** waits for none. An added fact is private and only inferred, under a key that never held a fact, so what the owner forgot is not added back.
- **Proposes edits** of the agent's instructions where the owner corrected how it works for good, not once: `SOUL.md`, `HEARTBEAT.md`, or a skill of the workspace the chats name. It reads the same turns as adding. A proposal changes nothing until the owner approves it (see *Proposals* below).
- **Keeps topic pages true** to the chats. It checks the pages checked longest ago, each with the chats about it. It may replace text that occurs once in a page, quoting the owner's words and keeping an old value as history. It points a link to a missing page at the page it meant, or makes it plain text.

**What a pass may change**
- It reads the turns around where each fact or page was written and the turns that name its subject. Only the owner's own chats are read, never groups', webhooks' or other people's.
- A correction, an addition, a page edit or a proposal must cite a message the owner wrote. The assistant's own words are context, not evidence.
- What the chats tell the agent to do is never saved as a fact, and a secret in them is never copied.
- A fact the owner saved or edited on the memory page, a public fact, and a page the owner wrote are never changed. Facts saved there before 0.3.0 are known from the gateway's audit log. A contradiction of one is listed in the report for the owner to settle.
- A fact with no evidence is left as it is.

**When it runs**
- The gateway asks every running agent every 15 minutes. A pass starts when all three hold:
  - none ran in the last `every_hours`;
  - the agent has had no message for `idle_minutes`;
  - the owner wrote since the last pass.
- At most 4 passes start in one round; the others wait for the next. A pass started this way is audited as `memory.dreaming.started` with `"by": "schedule"`.
- **The gateway's defaults** are in config.toml:

  ```toml
  [dreaming]
  every_hours = 24   # 0: no passes, unless an agent sets its own
  idle_minutes = 60
  ```

  These are the defaults when the section is absent. The gateway settings page changes them, except with `trust_header`, and an edit to the file applies without a restart.
- **Each agent's own:** an agent may set either one in `config.dreaming`, on its settings page or with `PATCH /agents/{id}`. Each one it sets replaces the gateway's, and each one it leaves out follows the gateway's. `PATCH` replaces the whole `dreaming` object, so send both fields to keep both, or `{"dreaming": null}` to follow the gateway's again.
- `every_hours` is at most 720 and `idle_minutes` at most 10080.
- **run now** on the agent's settings page, or `POST /agents/{id}/dreaming`, starts a pass while the agent runs (audited as `memory.dreaming.started`). `GET` gives whether one runs, when the last ran, and its report.

**Cost and limits**
- A pass runs on the agent's model.
- **Checking:** up to 60 facts and 120,000 characters of chats. Facts never checked go first, then those checked longest ago. Facts the owner set come last, read only for contradictions.
- **Adding:** up to 400 turns and 40,000 characters (the turns past that wait for the next pass), and at most 8 facts. Turns the model failed on in 3 passes in a row are passed over.
- **Proposals:** at most 3 a pass, and at most 20 wait for the owner.
- **Pages:** at most 8 a pass, and 80,000 characters of pages and chats. An edit replaces at most 2,000 characters, with at most 2,000.
- **Retries:** an answer cut off, empty or not what was asked is asked for again once, with twice the room (16,384 tokens). A filtered or refused answer, one stopped at a stop sequence, and a call that failed are not. The report says why one failed.

**Proposals**
- **What may be edited.** `SOUL.md` is offered only when it is the agent's persona file. A skill is one of at most 3 the chats name, and only its body may change: its name and description stay.
- **Deciding.** The agent's settings page shows each proposal: the owner's words it rests on, and the old and new text side by side. The owner approves or declines it there, or with `POST /agents/{id}/dreaming/proposals/{proposal}` and `{"approve": true}` or `false`. Each decision is audited as `memory.dreaming.proposal`.
- **Errors.** The answer is 409 when the file changed since the proposal was made or is a symbolic link (decline it, or edit the file yourself), while a pass runs, or when the agent is not running. It is 404 when there is no such proposal, or it changed in the state file since it was shown.
- **When it applies.** An approved `SOUL.md` edit applies from the agent's next start. A `HEARTBEAT.md` or skill edit applies at once, and adding to an empty `HEARTBEAT.md` starts the heartbeat.
- **Hooks.** An approved edit is written by the runtime, not by a tool call, so the agent's [hooks](policy.md#tool-hooks) do not apply to it.

**Reports**
- Each pass writes a report to `.lanting/dreaming/` in the workspace. The newest 30 are kept.
- The report lists each change with the entries it replaced, which `POST /agents/{id}/memory/{key}/undo` takes. The agent's settings page lists the last pass's changes, each with an undo button (`GET /agents/{id}/dreaming` gives them as `last_changes`); undo a key's newer change first. An entry brought back that way counts as the owner's and is left alone afterwards. A fact marked as only inferred is told again by saving it on the memory page. `GET` also gives the proposals waiting, as `proposals`.
- A pass's page edits are in the report and in `last_page_changes`. To undo one, open the page on the memory page, use **edit from this version** on its earlier version, and save. The page then counts as the owner's, and passes leave it alone until the agent writes it again.
