# Policy and tool hooks

**English** | [简体中文](../zh/policy.md)

<a id="policy"></a>
## Policy

What an agent may do is one JSON policy (`lanting_core::Policy`). Its top-level keys, with the defaults a key left out takes:

- `max_agents`: how many agents a user may create (1; a user in no team gets 50, or `LANTING_MAX_AGENTS_PER_USER`).
- `allowed_models`: `provider:model` ids the agent may use, or `*` for any of `[[llm.models]]` (`["*"]`); see [Models](models.md).
- `resource_limits`: the agent's cgroup limits, `memory_mb` (512), `cpu_cores` (1.0) and `pids_max` (64).
- `budget`: `max_tokens_per_day` (0, no cap) and `on_exhaust` (`warn_only`, `warn_and_pause` or `fail`; `warn_and_pause`); see [Security Model](security.md#security-model).
- `permissions`: switches for tools and capabilities: `can_use_shell`, `can_access_network`, `can_install_skills`, `can_schedule_cron`, `can_search_web`, `can_fetch_web`, `can_transcribe`, `can_watch_video` and `can_generate_images` (on), `can_use_mcp`, `can_spawn_subagents`, `can_query_other_agents` and `can_run_wake_checks` (off; the last three on for the agents of a single-user gateway and of its operators). `can_view_own_logs`, `can_export_memory` and `can_bind_channels` are part of the schema, but nothing in Lanting checks them.
- `network_policy`: `egress_allowed`, `egress_proxy`, `allowed_domains` and `blocked_domains`; see [Security Model](security.md#security-model) and [Reading web pages](configuration.md#reading-web-pages).
- `context_toolsets`: tool names turned off in one context, as `{"cron": {"disabled": ["shell"]}}`. The contexts are `webchat` (messages, from the dashboard or a chat app), `heartbeat`, `cron`, `subagent` and `agent_query`.
- `admin_visibility`: `can_view_audit_log` lets a team admin holding the role read the team's audit log; `can_view_agent_status`, `can_view_agent_config` and `can_view_conversations` are part of the schema, but nothing in Lanting checks them.
- `mcp_servers`: see [MCP servers](mcp.md#mcp-servers).
- `hooks`: see [Tool Hooks](#tool-hooks).
- `chat_titles`: see [Chat titles](chats.md#chat-titles).
- `tool_rounds`: `max` (100), the tool rounds one message may take, and `subagent` (30), the rounds of a subagent's task, another agent's question, a heartbeat or a cron job. At the limit the model is asked to sum up what it did and what is left.
- `shell`: `timeout_seconds` (300), how long a command runs when it does not say; `max_timeout_seconds` (1800), the most it may ask for; `background` (8), commands running in the background at once.

Policies are set in two places:

- **Team roles.** Each team member holds a role whose policy governs their agents. The operator sets it with `lanting role add <team-id> <name> --policy <file>` and `lanting role set-policy <role-id> <file>`, which replaces the whole policy with the file's (keys left out take the defaults above; `lanting role show <role-id>` prints the current one). Team admins edit it as JSON on the dashboard's team roles page (`PATCH /teams/{id}/roles/{role_id}`). A policy is validated when it is saved. An agent created in a team gets the owner's role in that team; for their other agents, a user in several roles gets the widest of them (every role's hook rules and blocked domains still apply). A user in no team gets the defaults.
- **The agent's override**, `config.policy`. It is laid over the owner's policy key by key, so it changes only the keys it sets; `mcp_servers` and `context_toolsets` it replaces as a whole. The agent settings page writes parts of it (network and web access, MCP servers, tools that need approval, chat titles); `PATCH /agents/{id}` with `config.policy` replaces the stored override as a whole.

On a single-user gateway the override applies as it is, except that it cannot remove the owner's hook rules or domain lists, and subagents and asking the owner's other agents are on unless the override turns them off. In multi-user mode (`trust_header`), and always for the agents of anyone but the gateway's [operator](accounts.md#accounts), it is clamped to the owner's policy: a switch is on only where both have it on, a limit is the lower of the two (a 0, no limit, gives way to the other), `on_exhaust` is the stricter, `allowed_models` keeps only what both allow, domain lists and hook rules add up, egress stays on the proxy when the owner's policy has it there, `admin_visibility` is the owner's, and only MCP servers the owner's policy lists are kept, with the owner's settings.

The policy an agent's tools and sandbox get is resolved when the agent starts, so changes apply on its next start. The gateway's own checks (model calls, budgets, `web_fetch`, queries to other agents) resolve it on every request and see a change at once.

<a id="tool-hooks"></a>
## Tool Hooks

PreToolUse hooks refuse a tool call before it runs when one of its regex patterns matches the call's main input (the shell command, the file path, the URL). A built-in tool's `path` is matched both as written and as the tool resolves it, so a rule for `^private/` also covers `./private/a.txt`; MCP tools resolve paths their own way, and a path under another key (such as `file_path` or `paths`) gets only the check of the input as written. The agent sees the refusal as the tool result and can adjust its plan.

Operators put hooks in the policy (a role's policy, or a per-agent override), under `hooks`:

```json
"hooks": {
  "pre_tool_use": [
    { "tool": "shell", "deny": ["^rm -rf", "^sudo "] },
    { "tool": "web_fetch", "deny": ["://internal\\.corp\\.net"] }
  ]
}
```

An agent workspace can also contain `.lanting/hooks.yaml` with the same `pre_tool_use` list, so an existing file can be pasted into the policy as is. The agent can edit its own workspace, so this file can only add rules: the runtime applies the policy's rules and the file's rules together, and changing or deleting the file never removes a policy rule. Both are read when the agent starts. A per-agent policy override can add hook rules but cannot remove its owner's, and a user with several roles gets every role's rules. A policy holds at most 64 rules and 256 patterns of up to 1024 bytes each, and an invalid policy is rejected when it is saved. The workspace file is read leniently: unknown keys are ignored, and invalid patterns and rules beyond those caps are skipped with a warning. A rule for a tool the agent does not have is logged as a warning when the agent starts.

Hooks are guardrails against model mistakes, not a security boundary. A pattern matches text, and an agent that wants to can run the same action in a form no pattern matches (`rm  -rf`, `cd / && rm -rf`, a script file). To actually prevent an action, use the policy permissions (`can_use_shell`, `can_access_network`), `network_policy`, the mounts an agent gets, and the sandbox described in [Security model](security.md).

A rule can also `ask` instead of `deny`: a call whose flattened input matches an `ask` pattern (and no `deny` pattern) waits until the agent's owner approves it. Every tab of the agent's dashboard chat shows the tool and its whole input with approve, approve for this conversation (the same tool and input, until the agent restarts) and deny, also tabs opened or reloaded while it waits; a channel conversation it came from is told it waits, since a channel's sender (a customer, say) must not approve the agent's actions. A call nobody answers within 10 minutes is refused, and so is one whose input is longer than 4000 characters, and one in a scheduled run or a heartbeat, where nobody can be asked. An `ask` pattern in `.lanting/hooks.yaml` that does not compile asks about every call of its tool. `tool` may end in `*` to cover a prefix, such as every tool of one MCP server:

```yaml
pre_tool_use:
  - tool: mcp__github__*
    ask: ["(?s).*"]
  - tool: shell
    ask: ["\\bdeploy\\b", "^git push"]
```

Agents find files with `file_find` (by name, with a glob) and `file_search` (by content), which need no `shell`. They leave out the files that rules about `file_read` (or `file_*`) deny or ask about, matched against each file's path in the workspace, so a search cannot read what `file_read` may not; they never follow links, and skip `.git`, `.lanting` and the agent's database.

`view_image` shows the agent an image of its workspace (PNG, JPEG, GIF, WebP or HEIC): a screenshot it took, a chart it drew, a picture it downloaded. The gateway reads the file, without following links, and puts it in the tool's result for Anthropic. For OpenAI-compatible providers it goes in a message right after the results, because their tool results carry no images; for Gemini it goes after the function's response. It is subject to the same limits as attached images: a model without `vision` gets a line saying so; one over 3.75 MB or 8000 pixels on a side, or HEIC, goes as a copy the gateway makes for the request (up to 25 MB read; nothing is written); past the count or total size of images it is not shown. Later turns keep a line naming the image instead of the image itself, so the agent views it again when it needs it. Rules about `file_read` (or `file_*`) apply to it, and disabling `file_read` in a context disables it too.

The agent settings page keeps a list of tools whose every call needs approval (`GET` and `PUT /agents/{id}/approvals`). Requests and decisions are audited as `tool.approval.requested` and `tool.approval.decided`, with who decided. Like `deny`, `ask` guards against model mistakes on matching inputs; the sandbox and permissions stay the enforcement.
