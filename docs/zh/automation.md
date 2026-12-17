# 心跳、定时任务与 Webhook

[English](../en/automation.md) | **简体中文**

<a id="heartbeat"></a>
## 心跳

网关每隔 Agent 配置中的 `config.heartbeat.interval_seconds`（默认 1800，即 30 分钟；最小 60）向每个运行中的 Agent 发送一次心跳，第一次在 Agent 连接后经过一个间隔发送。Agent 设置页以分钟为单位设置该值，也可以通过 `PATCH /agents/{id}` 并传入 `{"config": {"heartbeat": {"interval_seconds": 3600}}}` 设置；网关每次检查时都会读取它，因此修改无需重启。

收到心跳时，Agent 会读取工作区中的 `HEARTBEAT.md`（可在设置页编辑），每次都重新读取，因此编辑会在下一次心跳时生效。文件不存在或为空时，心跳什么也不做，也不产生模型调用。否则，模型会被要求先保存它了解到的关于所有者的稳定新事实（`memory_remember`），再按 `HEARTBEAT.md` 执行，若两者都没有产生需要告知的内容，则回答 `HEARTBEAT_OK`。

- 心跳使用 Agent 的系统提示词、近期事件和匹配的技能，以及心跳自身的历史运行记录（最近 40 条消息，属于它自己的独立线程，而非任何聊天）。
- 它拥有 Agent 的工具，但不包括 `conversation_search` 以及 `context_toolsets.heartbeat.disabled` 中的工具，最多运行 `tool_rounds.subagent` 个回合，并可以所有者身份修改记忆。钩子会要求询问的调用会被拒绝，且它不能修改定时任务。
- 以 `HEARTBEAT_OK` 结尾的回复不会投递。其他回复会保存在所有者 Web 聊天中名为 Heartbeat 的聊天里，并按 `config.heartbeat.deliver`（设置页也可设置）指定的位置发送：
  - `"last"`（默认）：所有者最近一次与该 Agent 对话的地方，即 Web 聊天或其已连接的某个聊天应用账号（设置页的 Agent 聊天应用区域）。若所有者从未在任何地方发过消息，则为 Web 聊天。
  - `"web"`：仅 Web 聊天。
  - 某个渠道，例如 `"telegram"`：通过 Agent 的机器人发送到所有者在该渠道上已连接的账号。若没有连接账号，则为 Web 聊天。

  Agent 的机器人不能向其发送消息的聊天应用账号（尚未准入该机器人的 `allowlist` 账号）会被排除。

  在 Web 聊天中，回复会出现在所有者已打开的标签页中的 Heartbeat 聊天里。在聊天应用中，回复也会保留在那里的聊天中，因此在那里的回复会接续它。其他人与该 Agent 的聊天永远不会收到心跳回复。

<a id="webhooks"></a>
## Webhook

Webhook 是一个地址，供其他系统（告警、CI 构建、表单、GitHub）调用，让 Agent 根据其发送的内容采取行动。Agent 所有者在其设置页（**webhooks**；`POST /agents/{id}/webhooks`，携带 `name`、`instructions` 和 `deliver`）创建 Webhook，每个 Agent 最多 20 个：每个 Webhook 有一个 id 和一个密钥，密钥只显示一次。调用地址为网关 `listen` 地址上的 `POST /hooks/<id>`，因此若调用方在主机之外，请将该路径置于反向代理之后；与 API 不同，它不限于主机自身的名称。调用须以下列方式之一携带密钥，按以下顺序检查（以最先出现的一种为准），否则返回 401；Webhook 不存在时同样返回 401：

- `Authorization: Bearer <secret>`（若代理设置了自己的 `Authorization`，其余方式将不可见），或 `X-Lanting-Token: <secret>`；
- `X-Hub-Signature-256: sha256=<hex>`（即 GitHub 的发送方式，在 GitHub 中将该密钥设为 Webhook 的 secret），或 `X-Lanting-Signature-256`：以密钥对请求体计算的 HMAC-SHA256。

请求体为文本（UTF-8，最大 256 KB，超出返回 413；Agent 获得前 32,000 个字符），类型不限：JSON、表单、一行纯文本均可。每个 Webhook 每分钟接受 30 次调用；超出返回 429。网关重启期间，调用返回 503。调用通过校验后返回 202 及其 `run_id`；随后 Agent（未运行时会被启动）在全新的上下文中处理它，使用子 Agent 的工具回合上限和 `cron` 上下文的工具，但没有 `schedule`、`set_timezone`、子 Agent 或向其他 Agent 提问的能力（来自外部的内容不应在调用结束后继续存留，也不应在之后以所有者身份运行）；Agent 会被告知所有者要求它如何处理调用（`instructions`），并以标记为外部来源的 JSON 字符串形式获得调用携带的内容。调用携带的内容被视为来自所有者以外的人（参见[他人对话中的工具](chats.md#tools-in-other-peoples-conversations)）：读取类工具返回的内容（包括 `memory_search`）以及执行操作的调用需等待所有者批准——所有者会在其与该 Agent 每个机器人的聊天中以及 Web 聊天中被询问，并被告知在那里选择"始终"将对该 Webhook 之后的所有调用生效；所有者保存的事实不会提供给它，也不会有任何内容存入记忆。同一个 Webhook 的调用逐个处理，最多 5 个排队等待（超出的会被丢弃，其聊天中会说明），一个 Agent 最多同时处理 4 个 Webhook 调用，其余的等待。等待所有者批准的调用在此期间保留其排队位置（审批最多等待 10 分钟）。

每个 Webhook 在所有者的 Web 聊天中都有一个独立的对话（"Webhook: <name>"），其中保存每次调用（取前 4,000 个字符，以来自外部的引用形式呈现）以及 Agent 对它的处理结果，后者作为 Agent 的消息，而不会作为所有者的消息。该对话不会被所有者的 `conversation_search` 搜索到，不算作所有者最近一次发言的位置，绝不会被定时任务当作所有者的对话，其摘要也不会向记忆保存任何内容，即便所有者在其中发言也是如此。`deliver` 还会像心跳那样发送结果（参见"心跳"）：`web`（默认）只保留在该对话中，`last` 发送到所有者最近一次发言的会话，填写某个渠道名则发送给该渠道上的所有者。以 `[SILENT]` 开头的回答只保留在对话中，不会发送。创建、修改（`PATCH /agents/{id}/webhooks/{hook}`，可改其 `instructions` 和 `deliver`）、调用和删除 Webhook 分别记入审计日志 `webhook.created`、`webhook.updated`、`webhook.called` 和 `webhook.deleted`。由于签名调用需要用密钥校验，密钥按原样保存在网关的数据库中；如需更换，请删除该 Webhook 并重新创建一个。

<a id="time-zones"></a>
## 时区

每一轮对话都会告知 Agent 当前的日期、时间和星期，采用其所有者的时区，因此"今天"、"明天 9 点"和星期几都能正确理解。未设置时区的用户使用网关主机的时区（`TZ`、`/etc/timezone` 或 `/etc/localtime`，否则为 UTC）。用户可在 Agent 设置页面或通过 `PUT /me/timezone`（`{"timezone": "Asia/Shanghai"}`，或 `null` 表示使用主机时区）设置时区；用户说明自己所在位置时，Agent 也可用其 `set_timezone` 工具设置。修改会立即作用于所有者正在运行的 Agent。

<a id="scheduled-tasks"></a>
## 定时任务

所有者策略包含 `can_schedule_cron` 的 Agent 可使用 `schedule` 工具，用户因此可以在聊天中要求提醒和周期任务（"17:00 提醒我给 Anna 打电话"、"每个工作日 9 点总结新闻"）。Agent 可创建、列出、暂停、恢复和删除自己的任务：可在某个时间执行一次（按用户时区的本地时间，或带偏移量），或在若干分钟后执行，或按以文字或 cron 表达式描述的日历计划执行，最短间隔 5 分钟，每个 Agent 最多 20 个活动任务。在渠道会话（Telegram）中创建的任务会将结果发送到该会话，并执行与 Agent 自身消息相同的白名单检查；在 Dashboard 聊天中创建的任务会显示在其已打开的标签页中。若某次运行失败，其所在会话（或 Dashboard 聊天）每天（UTC）会收到一次通知。任务只在用户的轮次中变更，不会在定时运行或心跳中变更；在渠道会话中，Agent 只列出和修改该会话的任务。已运行的一次性任务显示为已完成，不能恢复；已完成的一次性任务 7 天后删除。每次变更都记入审计日志 `agent.schedule`，Agent 设置页面会列出各任务及其下次和上次运行时间，可立即运行、暂停或删除。**立即运行**（`POST /agents/{id}/cron/{job_id}/run`，审计为 `cron.run_now`）会立刻运行任务，无论是否暂停，且跳过其唤醒检查：周期任务保持原计划，尚未运行的一次性任务就此完成（立即运行过的提醒不会在原定时间再次运行）。其结果的去向与定时运行相同。需要 Agent 正在运行、所有者策略允许 `can_schedule_cron`，且该任务没有仍在进行的运行（15 分钟内未产生结果的运行不再计入）。每次运行的输出文件以其时间和运行 id 命名。

Cron 任务（`POST /agents/{id}/cron`）也可以按某个时区的日历时间运行，使用五段式 cron 表达式或文字描述：`{"cron": "0 8 * * 1-5"}`，或 `{"every": "daily 08:00"}`（还有 `weekdays`、`weekends`、`weekly mon 10:00`、`monthly 1 09:00`、`hourly :15`）。时区为给定的 `timezone`，否则为任务创建时所有者的时区；任务会一直保留该时区。夏令时切换前后时间保持为本地时间：被切换跳过的时间会在切换后立即运行，被重复的时间只运行一次。网关停机期间到期的任务会在恢复后运行一次；此前错过的其他运行会被跳过。Agent 的 `set_timezone` 调用会记入审计日志 `user.timezone.updated`，每个用户每分钟最多 3 次；子 Agent 和跨 Agent 查询不提供该工具。

Cron 任务可以带有 `wake_check` 脚本。它以专用的 `lanting-wakecheck` 用户（由 `install.sh` 创建；网关须以 root 运行才能切换到该用户）在主机上运行，环境变量精简到最少。没有该用户时会跳过脚本，任务总是被唤醒。由于它在主机上运行，需要权限 `can_run_wake_checks`：对[运维者](accounts.md#accounts)自己的 Agent（单用户网关上就是你的）默认开启，除非该 Agent 的策略将其关闭；对其他人默认关闭，直到运维者在某个角色中开启它（`lanting role set-policy`）。只应为可以把主机托付给他们的人开启，其中也包括该团队的管理员，因为由他们决定谁拥有这个角色。创建任务时以及每次运行脚本前都会检查该权限；没有权限时，任务按没有脚本的方式运行。
