# 策略与工具钩子

[English](../en/policy.md) | **简体中文**

<a id="policy"></a>
## 策略

Agent 能做什么由一份 JSON 策略（`lanting_core::Policy`）决定。其顶层键如下，括号内为省略该键时的默认值：

- `max_agents`：一个用户可创建的 Agent 数量（1；不属于任何团队的用户为 50，或 `LANTING_MAX_AGENTS_PER_USER`）。
- `allowed_models`：Agent 可使用的 `provider:model` id，或用 `*` 表示 `[[llm.models]]` 中的任意模型（`["*"]`）；参见[模型](models.md)。
- `resource_limits`：Agent 的 cgroup 限制，`memory_mb`（512）、`cpu_cores`（1.0）和 `pids_max`（64）。
- `budget`：`max_tokens_per_day`（0，不设上限）和 `on_exhaust`（`warn_only`、`warn_and_pause` 或 `fail`；默认 `warn_and_pause`）；参见[安全模型](security.md#security-model)。
- `permissions`：工具和功能开关：`can_use_shell`、`can_access_network`、`can_install_skills`、`can_schedule_cron`、`can_search_web`、`can_fetch_web`、`can_transcribe`、`can_watch_video` 和 `can_generate_images`（默认开），`can_use_mcp`、`can_spawn_subagents`、`can_query_other_agents` 和 `can_run_wake_checks`（默认关；后三项对单用户网关的 Agent 和运维者的 Agent 默认开）。`can_view_own_logs`、`can_export_memory` 和 `can_bind_channels` 属于 schema 的一部分，但兰亭中没有任何地方检查它们。
- `network_policy`：`egress_allowed`、`egress_proxy`、`allowed_domains` 和 `blocked_domains`；参见[安全模型](security.md#security-model)和[读取网页](configuration.md#reading-web-pages)。
- `context_toolsets`：在某个上下文中关闭的工具名，形如 `{"cron": {"disabled": ["shell"]}}`。上下文包括 `webchat`（来自 Dashboard 或聊天应用的消息）、`heartbeat`、`cron`、`subagent` 和 `agent_query`。
- `admin_visibility`：`can_view_audit_log` 允许持有该角色的团队管理员读取团队审计日志；`can_view_agent_status`、`can_view_agent_config` 和 `can_view_conversations` 属于 schema 的一部分，但兰亭中没有任何地方检查它们。
- `mcp_servers`：参见 [MCP 服务器](mcp.md#mcp-servers)。
- `hooks`：参见[工具钩子](#tool-hooks)。
- `chat_titles`：参见[聊天标题](chats.md#chat-titles)。
- `tool_rounds`：`max`（100），一条消息可使用的工具回合数；`subagent`（30），子 Agent 任务、其他 Agent 的提问、心跳或 cron 任务的回合数。达到上限时，模型会被要求总结已完成的工作和剩余事项。
- `shell`：`timeout_seconds`（300），命令未指定时的运行时长；`max_timeout_seconds`（1800），命令可申请的最长时长；`background`（8），可同时在后台运行的命令数。

策略在两处设置：

- **团队角色。** 每个团队成员持有一个角色，其策略约束该成员的 Agent。运维者通过 `lanting role add <team-id> <name> --policy <file>` 和 `lanting role set-policy <role-id> <file>` 设置，后者会用文件内容整体替换策略（省略的键取上述默认值；`lanting role show <role-id>` 打印当前策略）。团队管理员可在 Dashboard 的团队角色页面以 JSON 编辑（`PATCH /teams/{id}/roles/{role_id}`）。策略在保存时校验。在团队中创建的 Agent 采用所有者在该团队中的角色；对于所有者的其他 Agent，身兼多个角色的用户取其中最宽的权限（但每个角色的钩子规则和阻止域名仍然生效）。不属于任何团队的用户使用默认值。
- **Agent 的覆盖配置**，即 `config.policy`。它按键叠加在所有者的策略之上，因此只改变它设置的键；`mcp_servers` 和 `context_toolsets` 则整体替换。Agent 设置页会写入其中的部分内容（网络与网页访问、MCP 服务器、需要审批的工具、聊天标题）；带 `config.policy` 的 `PATCH /agents/{id}` 会整体替换已存储的覆盖配置。

在单用户网关上，覆盖配置原样生效，但它不能移除所有者的钩子规则或域名列表，并且除非覆盖配置将其关闭，子 Agent 和询问所有者的其他 Agent 默认开启。在多用户模式（`trust_header`）下，以及对网关[运维者](accounts.md#accounts)以外所有人的 Agent（无论是否开启登录），覆盖配置会被限制在所有者的策略之内：开关只有两边都开启时才开启；限制取两者中较低的值（0 表示不限，让位于另一方）；`on_exhaust` 取更严格的；`allowed_models` 只保留两边都允许的；域名列表和钩子规则累加；所有者策略要求出站走代理时保持走代理；`admin_visibility` 取所有者的；只保留所有者策略中列出的 MCP 服务器，并使用所有者的设置。

Agent 的工具和沙箱所用的策略在 Agent 启动时解析，因此修改在其下次启动时生效。网关自身的检查（模型调用、预算、`web_fetch`、对其他 Agent 的查询）在每次请求时解析策略，修改会立即生效。

<a id="tool-hooks"></a>
## 工具钩子

PreToolUse 钩子在工具调用运行前，若其某个正则模式匹配到调用的主要输入（Shell 命令、文件路径、URL），就拒绝该调用。内置工具的 `path` 既按原样匹配，也按工具解析后的路径匹配，因此针对 `^private/` 的规则同样覆盖 `./private/a.txt`；MCP 工具按自己的方式解析路径，而位于其他键下的路径（如 `file_path` 或 `paths`）只会按原样检查。Agent 会把拒绝信息作为工具结果看到，并可据此调整计划。

运维者把钩子放在策略中（角色的策略，或单个 Agent 的覆盖配置）的 `hooks` 下：

```json
"hooks": {
  "pre_tool_use": [
    { "tool": "shell", "deny": ["^rm -rf", "^sudo "] },
    { "tool": "web_fetch", "deny": ["://internal\\.corp\\.net"] }
  ]
}
```

Agent 工作区中也可以包含 `.lanting/hooks.yaml`，其中是同样的 `pre_tool_use` 列表，因此现有文件可以原样粘贴进策略。由于 Agent 可以编辑自己的工作区，这个文件只能增加规则：运行时会同时应用策略中的规则和文件中的规则，修改或删除该文件永远不会移除策略规则。两者都在 Agent 启动时读取。单个 Agent 的策略覆盖可以增加钩子规则，但不能移除其所有者的规则；身兼多个角色的用户会获得每个角色的规则。一份策略最多包含 64 条规则和 256 个模式，每个模式最长 1024 字节，无效的策略在保存时会被拒绝。工作区文件的读取较为宽松：未知键会被忽略，无效模式以及超出上述上限的规则会被跳过并给出警告。针对 Agent 不具备的工具的规则，会在 Agent 启动时记录警告。

钩子是防范模型失误的护栏，而不是安全边界。模式匹配的是文本，一个有意为之的 Agent 可以用任何模式都匹配不到的形式执行同样的操作（`rm  -rf`、`cd / && rm -rf`、脚本文件）。要真正阻止某个操作，请使用策略权限（`can_use_shell`、`can_access_network`）、`network_policy`、Agent 获得的挂载，以及[安全模型](security.md)中所述的沙箱。

规则也可以用 `ask` 代替 `deny`：展平后的输入匹配 `ask` 模式（且不匹配任何 `deny` 模式）的调用会等待 Agent 所有者批准。Agent 的 Dashboard 聊天的每个标签页都会显示该工具及其完整输入，并提供批准、在本对话中批准（相同工具和输入，直到 Agent 重启）和拒绝三个选项，在等待期间新打开或重新加载的标签页也会显示；如果调用来自某个渠道会话，该会话会被告知正在等待，因为渠道的发送者（比如客户）不应批准 Agent 的操作。10 分钟内无人回应的调用会被拒绝；输入超过 4000 个字符的调用，以及在定时任务或心跳中、无人可问的调用，也会被拒绝。`.lanting/hooks.yaml` 中无法编译的 `ask` 模式会对其工具的每次调用发起询问。`tool` 可以以 `*` 结尾来匹配前缀，例如某个 MCP 服务器的所有工具：

```yaml
pre_tool_use:
  - tool: mcp__github__*
    ask: ["(?s).*"]
  - tool: shell
    ask: ["\\bdeploy\\b", "^git push"]
```

Agent 通过 `file_find`（按名称，使用 glob）和 `file_search`（按内容）查找文件，两者都不需要 `shell`。它们会排除那些被关于 `file_read`（或 `file_*`）的规则拒绝或需要询问的文件（按文件在工作区中的路径匹配），因此搜索无法读到 `file_read` 不可读取的内容；它们从不跟随链接，并跳过 `.git`、`.lanting` 和 Agent 的数据库。

`view_image` 向 Agent 展示其工作区中的一张图片（PNG、JPEG、GIF、WebP 或 HEIC）：它截的图、画的图表、下载的图片。网关读取该文件（不跟随链接），并将其放入发给 Anthropic 的工具结果中。对于 OpenAI 兼容的提供商，由于其工具结果不能携带图片，图片会放在紧随结果之后的一条消息中；对于 Gemini，则放在函数响应之后。它与附件图片受相同的限制：不支持 `vision` 的模型会收到一行说明；超过 3.75 MB、单边超过 8000 像素或为 HEIC 格式的图片，会以网关为该请求生成的副本发送（最多读取 25 MB；不写入任何文件）；超出图片数量或总大小限制的则不展示。后续轮次只保留一行注明该图片的文字，而不保留图片本身，因此 Agent 需要时会再次查看。关于 `file_read`（或 `file_*`）的规则同样适用于它，在某个上下文中禁用 `file_read` 也会一并禁用它。

Agent 设置页维护一个每次调用都需要审批的工具列表（`GET` 和 `PUT /agents/{id}/approvals`）。请求和决定以 `tool.approval.requested` 和 `tool.approval.decided` 记入审计，并记录决定者。与 `deny` 一样，`ask` 防范的是匹配输入上的模型失误；真正的强制执行仍靠沙箱和权限。
