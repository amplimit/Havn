# 子 Agent 与询问其他 Agent
<a id="subagents-and-asking-other-agents"></a>

[English](../en/subagents.md) | **简体中文**

Agent 可以把任务交给子 Agent（`subagent_spawn`）：子 Agent 以同一个 Agent 的身份运行，在一个回复中请求的多个子 Agent 会同时运行。对于每个子 Agent，Agent 会在其策略允许的模型（`allowed_models`）中选择一个模型，选择其思考程度（与 `/think` 的取值方式相同，在该模型支持的范围内；默认情况下，如果使用聊天的模型则沿用聊天的选择，否则使用模型自身的默认值），以及它能否看到目前为止的对话（`context: fork`，即最近 10 条消息，为默认值），还是只带着任务从零开始（`isolated`）。子 Agent 显示在启动它的那条回复的步骤中，附带它运行时使用的模型和思考设置以及它自己的步骤，而不会作为单独的聊天出现。子 Agent 可以使用 Agent 的工具，但不包括 `subagent_spawn`、`agent_query`、`set_timezone` 和 `schedule`（以及 `context_toolsets.subagent.disabled` 中列出的名称），每个子 Agent 最多运行 `tool_rounds.subagent` 轮；一个 Agent 中最多同时运行 8 个子 Agent。如果子 Agent 的模型不可用，它会自行回退，而不会使用回复的模型。

Agent 还可以按名字去问所有者的另一个 Agent（`agent_query`）：“问问 test1 关于供应商查到了什么”。被问的 Agent 没在运行时会被启动，以一条消息的形式收到问题，用自己的记忆、文件、工具和模型作答；发问方的一个聊天与它只有一个对话，所以第二个问题会接着第一个问。被问的 Agent 可以再往下问，最多经过四个 Agent，且从不去问一个正在等待的 Agent。一个答复最多等大约九分钟；超时后被问的 Agent 继续做已经开始的事，下次被问时再答，还没来得及处理的问题会被撤回。停止发问的那个回复，也会停止被问的 Agent。问了什么、答了什么，显示在发问回复的步骤里，也以只读方式显示在被问 Agent 的聊天里。

被问的 Agent 像为所有者做事一样去做，规则要求的审批照样需要：审批出现在它自己在 Dashboard 中的聊天里；审批等了 20 秒仍无人处理时，发问方会说明正在等所有者审批。不过，另一个 Agent 的话不是所有者的话。它们不会改动被问 Agent 的记忆，不会让它搜索所有者的聊天，也不能借此设定任务、更改设置或技能；文件工具不会替它们写那些决定 Agent 行为的文件（`SOUL.md`、`HEARTBEAT.md`、`USER.md`、`skills/`、`.lanting/`）；不发送文件，命令留下的进程会被结束。问题或答复中的 URL，只有写下它的一方有权读取时，另一个 Agent 才能读取。这样，一个 Agent 被人诱导的内容不会延续到另一个 Agent 里；但这不是一道墙。`shell` 可以写工作区里的任何文件，命令也可以脱离会话在后台继续运行（`setsid`），所以在要紧的地方，让它等待审批，对这类请求关闭它（`context_toolsets` 中的 `agent_query`，对它启动的子 Agent 同样有效），或者干脆不让这个 Agent 参与。

只有所有者自己的轮次、心跳和所有者的定时任务会去问其他 Agent：别人的对话、群聊或 webhook 调用都不会。

两者都在 Agent 的设置页面（“working with other agents”）中，对应策略中的 `permissions.can_spawn_subagents` 和 `permissions.can_query_other_agents`。在单用户网关上，以及对网关的运维者，两者默认开启，除非 Agent 的策略将其关闭；对其他所有人，两者都遵循所有者的角色，所有者角色关闭的功能 Agent 无法开启。关闭了 `can_query_other_agents` 的 Agent 既不发问也不被问：对会读取别人所写内容的 Agent，或掌握着其他 Agent 不该拿到的东西的 Agent，请关闭它。开启任一功能在 Agent 下次启动时生效；关闭询问其他 Agent 则立即停止。
