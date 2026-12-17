# MCP 服务器
<a id="mcp-servers"></a>

[English](../en/mcp.md) | **简体中文**

Agent 可以使用 MCP（Model Context Protocol）服务器提供的工具：运维者安装的二进制文件（在 Agent 的沙箱中运行），以及位于某个 URL 的远程服务器（参见[远程服务器](#remote-servers)）。本地服务器是宿主机上 `/usr/share/lanting/mcp-servers/` 中的二进制文件，Agent 通过其 `/usr` 以只读方式看到它们；Agent 和用户都无法自行添加。只有开启 `policy.permissions.can_use_mcp`（默认关闭）时，Agent 才会运行服务器，并且只运行 `policy.mcp_servers` 中以运维者自定名称列出的服务器：

```json
"permissions": { "can_use_mcp": true },
"mcp_servers": {
  "github": {
    "binary": "github-mcp",
    "args": [],
    "env": { "API_TOKEN": "secret:github" },
    "extra_paths_rw": [],
    "extra_paths_ro": [],
    "timeout_seconds": 60,
    "enabled": true
  }
}
```

- `binary` 是该目录中的文件名，不能是路径（不含 `/` 或 `..`）。
- `args` 原样传给二进制文件，不经过 Shell；`env` 会添加到其环境变量中，但 `LANTING_WORKSPACE` 除外，它由运行时设置。密钥请通过 `env` 而不是 `args` 传递（参见[安全模型](security.md#security-model)），写成 `secret:<name>`：即 Agent 名为该名称的密钥，由其所有者设置（参见[工具密钥](secrets.md#secrets-for-tools)），在服务器启动时解析。所需密钥尚未设置的服务器不会启动（Agent 日志中的警告会指明是哪一个）。只有 Agent 自身设置中按其实际运行方式定义的服务器才会解析引用：多用户模式下，服务器按所有者角色的设置运行，而角色由团队管理员编写；`env` 引用了密钥的这类服务器，只有当 Agent 自己对它的条目与之相同（二进制文件、参数、`env` 和路径）时才能获得密钥，否则不会启动，Agent 的 **Secrets** 区域会注明。以 `secret:` 开头的 `env` 值都是引用，0.2.15 之前设置的服务器也是如此：不是 `secret:<name>` 形式的值，在保存策略或 Agent 的 MCP 设置时会被拒绝。
- 服务器启用期间，`extra_paths_rw` 和 `extra_paths_ro` 会被加入 Agent 每个进程（包括其自身工具）的 Landlock 允许列表；不存在的路径会被跳过。
- `timeout_seconds`（默认 60）限制每次工具调用的时长；超时的调用会向 Agent 返回错误。
- `enabled: false` 保留该条目但不运行服务器。
- `chats: true` 让本地服务器获得所有者的聊天，供搜索这些聊天的服务器使用（issue #429），例如能力包中的服务器。聊天内容不会写入任何工具能读取的文件：服务器启动时以一个 socket pair 的一端作为描述符 3（`LANTING_CHATS_FD=3`），Agent 的其他进程都没有它（服务器自己的子进程会继承它，除非服务器将其标记为 close-on-exec），服务器在其上发出请求，每个请求和每个回答各占一行 JSON：`{"op": "chats"}` 返回所有者的聊天，即 `conversation_search` 为所有者搜索的那些聊天（群聊和 Webhook 除外），每个带有 `id`、`title`、轮数 `turns` 和最后一轮的 id `last`；`{"op": "turns", "chat": "<id>", "after": "<turn id>", "limit": 100}` 返回一个聊天的轮次，包括对方的和 Agent 的，从旧到新，给出 `after` 时从它之后开始，最多 `limit` 轮（上限 500）和 4 MiB 文本（第一轮不受此限），每轮带有 `id`、`time`、`role` 和 `text`，不属于所有者的聊天一轮也不返回；`{"op": "key"}` 返回一个 32 字节的随机密钥（十六进制），归该服务器所有并保存在 Agent 的数据库中，用于加密它保存在 Agent 工具能读取之处的聊天内容（它在工作区中的索引）。它的工具只在所有者自己的聊天中、回答所有者的消息时提供：不提供给其他人，也不在群聊、定时任务、心跳或其他 Agent 的查询中提供，这些场合 Agent 只有 `conversation_search`。只有 Agent 自己的设置能开启它：在多用户模式下，服务器按角色的条目运行，只有当 Agent 自己的条目与之相同（包括 `chats`）时才获得聊天；否则带 `chats` 的角色条目不会启动，与引用密钥的条目一样，Agent 的 MCP 区域会说明原因。远程服务器不接受 `chats`。

运行时在 Agent 启动时、其 Landlock 和 seccomp 规则就位后，启动每个已启用的服务器，作为通过 stdin 和 stdout 使用 MCP 通信的子进程，在 `/` 中启动，并以 `LANTING_WORKSPACE` 告知 Agent 的工作区（不在 Agent 工具会写入的工作区中启动，以免服务器加载工具留在那里的配置或代码；服务器保存在工作区中的内容，例如索引，工具可以读取和修改，因此由服务器自行校验）；除非 `env` 另行设置，其 `HOME=/nonexistent`，并在 Agent 网络经由出站代理时设置代理变量。运行时列出服务器的工具，并以 `mcp__<server>__<tool>` 注册每一个，附带服务器提供的描述和输入 schema；子 Agent 也会获得这些工具。只使用工具，不使用资源或提示词，且只使用结果中的文本：其中的图片、音频和资源会变成一行占位文字。启动失败或无法列出工具的服务器会被跳过，并在 Agent 日志中记录警告，Agent 照常启动；服务器写到 stderr 的内容也会进入该日志，其中 Agent 的密钥会被替换掉。钩子规则可以用前缀指代某个服务器的工具，例如 `mcp__github__*`（参见[工具钩子](policy.md#tool-hooks)）。

<a id="remote-servers"></a>
## 远程服务器

以 `url` 代替 `binary` 的服务器是远程服务器：运行时通过 [Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports#streamable-http) 或较旧的 HTTP+SSE 传输连接它，并像使用本地服务器一样使用其工具：

```json
"mcp_servers": {
  "notion": {
    "url": "https://mcp.notion.com/mcp",
    "auth": { "type": "oauth" }
  },
  "linear": {
    "url": "https://mcp.linear.app/sse",
    "transport": "sse",
    "headers": { "X-Workspace": "core" },
    "auth": { "type": "bearer", "token": "secret:linear" }
  }
}
```

- `url` 为 `http` 或 `https`，不含用户名、密码或 `#fragment`。远程服务器不接受 `binary`、`args`、`env` 或路径；`timeout_seconds` 和 `enabled` 与本地服务器相同。
- `transport` 为 `auto`（默认：先用 Streamable HTTP，失败时改用 HTTP+SSE，这正是 MCP 的向后兼容机制要求客户端采取的做法）、`streamable_http` 或 `sse`。使用 HTTP+SSE 时，服务器的 `endpoint` 事件为消息指定的地址必须与该 URL 同源；重定向也是如此，且最多跟随 5 次。
- `headers` 随每个请求发送，最多 32 个。值为 `secret:<name>` 的就是 Agent 名为该名称的密钥。`Authorization`、`Accept`、`Content-Type`、`Host`、连接相关的请求头，以及以 `Mcp-` 或 `Proxy-` 开头的请求头由兰亭管理。
- `auth` 为 `{"type": "none"}`（默认）、`{"type": "bearer", "token": "..."}`（以 `Authorization: Bearer <token>` 发送），或 `{"type": "oauth"}`（见下文）。令牌、请求头的值和客户端密钥最好写成 `secret:<name>`：直接以文本填写的值会原样保存在 Agent 的设置中，其设置页面和 API 都会显示它；当某个值看起来像密钥时，Dashboard 会给出警告。使用普通 `http` 时，它们以未加密的形式在网络上传输，Dashboard 同样会提示。
- `headers` 和 `auth` 中的引用在 Agent 启动时解析，与 `env` 相同，并且只对 Agent 自身设置中按其实际运行方式定义的服务器（相同的 URL、传输方式、请求头和 `auth`）解析：由所有者角色提供的服务器，或者在角色中的设置与 Agent 自身设置不同的服务器，既拿不到所有者的密钥，也拿不到其 OAuth 令牌，且不会启动。团队管理员无法让所有者的令牌发往其他 URL：那需要所有者的条目也随之改成一致。

运行时在 Agent 启动时连接，与其他请求一样经由 Agent 的网络访问：出站经由网关的出站代理时，若服务器主机在 Agent 的允许域名中，代理放行；若被阻止，则拒绝；否则在聊天中询问所有者（设置页面会提供允许该主机的选项）；代理只隧道转发 443 端口，并且只转发 80 端口上的普通 http。出站允许所有公网地址时，主机仍不得被阻止；没有网络访问的 Agent 无法使用远程服务器。主机被拒绝或询问无人回答时，该服务器会被跳过，与启动失败的服务器一样。远程服务器在 Agent 启动时同时连接，每个限时 90 秒。运行超过 `timeout_seconds` 的工具调用会在服务器端被取消（`notifications/cancelled`）。

**OAuth。** 对于设置了 `"auth": {"type": "oauth"}` 的服务器（其 URL 为 `https`），所有者在 Agent 的设置页面上点击 **connect**。网关按 MCP 规范发现服务器的授权服务器（先是服务器的 `WWW-Authenticate` 质询和受保护资源元数据，然后是授权服务器的元数据），在授权服务器提供动态注册时把自己注册为客户端，并将浏览器引导去授权，附带 PKCE 质询、一次性的 `state`，并以该服务器作为令牌的 `resource`。提供方把浏览器送回打开 Dashboard 时所在源上的 `/api/mcp/oauth/callback`（网关自身的源、`allowed_origins` 之一，或在未启用 `trust_header` 时的某个回环源）；网关在那里检查该 `state` 是否属于同一用户在过去 10 分钟内发起的连接，用 PKCE verifier 交换授权码，并保存令牌，连同授权服务器的元数据和客户端信息（若注册时给了客户端密钥，也一并保存），与 Agent 密钥一样用 `LANTING_AGE_KEY` 加密，并绑定到签发令牌时的服务器 URL。对于不支持动态注册的授权服务器，请设置在那里注册、并以该回调作为重定向 URL 的应用的 `client_id`（以及 `client_secret`，最好写成 `secret:<name>`，它在每次使用时解析，不与令牌一起保存）；`scopes` 设置请求的 scope，未设置时使用服务器指定的 scope。每个用户同时最多有 8 个等待中的连接。

网关自己发出这些请求，不经过 Agent 的出站代理，且只针对 Agent 自身设置中按实际运行方式定义、主机为 Agent 网络可达且未被阻止的服务器：只通过 https 发往公网地址，每个响应最多 1 MB，每个请求最多 30 秒。授权服务器元数据中列出的每个端点（authorization、token、registration、revocation）都必须是公网地址上的 https，并且 authorization 端点自身不得携带 `state`；否则连接会被拒绝，因此元数据无法把浏览器引向 https 页面以外的任何地方。暂不支持位于私有网络上的授权服务器（例如位于 10.x 地址的公司单点登录）；这类服务器仍可使用 bearer 令牌或请求头，只需将其地址加入 `[network] agent_private_access`，并让 Agent 的出站允许所有地址。

运行时只获得访问令牌，且仅用于该 URL 上的该服务器（Agent 的密钥受保护时，运行时获得的是一个占位符，由出站代理把它替换为令牌，参见[工具密钥](secrets.md#secrets-for-tools)）；它会像密钥一样从工具输出和日志中被替换掉（替换为 `[secret:mcp:<server>]`，当前令牌和上一个令牌都会替换）。Agent 运行期间，网关会在令牌到期前 5 分钟刷新它，若令牌有效期的一半更短，则在一半时刷新（最多同时为 8 个 Agent 刷新，每次失败后等待更久，最长一小时）；Agent 启动时也会刷新（最多等待 10 秒，以免缓慢的提供方拖住启动；届时未完成的刷新会继续进行）。刷新前的发现过程限时 30 秒，超时后使用连接时保存的元数据；令牌请求不会被中断，因此轮换后的刷新令牌绝不会丢失，期间被重新连接或断开的授权也不会被覆盖；刷新后，网关把新令牌发给运行时，下一个请求即使用它。只有 Agent 会用到的令牌才会被刷新：属于其自身的服务器、位于签发时的 URL、被运维者允许、主机为其网络可达。提供方拒绝刷新时，令牌会被丢弃，设置页面会提示重新连接；提供方没有给出刷新令牌时，令牌一直使用到过期。从 Agent 设置中移除的服务器，或其 URL、授权方式或客户端发生变化的服务器，会失去其令牌。**disconnect** 会丢弃令牌，并在授权服务器列出了 revocation 端点时，在后台到那里撤销刷新令牌（RFC 7009）；否则请到提供方处撤销授权。删除 Agent 会删除这些令牌。连接和断开以 `agent.mcp.oauth.connected` 和 `agent.mcp.oauth.disconnected` 记入审计。已连接的服务器从 Agent 下次启动时开始使用。

**运维者的控制。** config.toml 中的 `[mcp]`，重启后生效：

```toml
[mcp]
remote = "on"                                   # "off"：任何 Agent 都不使用远程服务器
remote_hosts = ["mcp.notion.com", "linear.app"] # 非空时，仅允许这些主机及其子域名
```

未设置时，`remote` 对网关[运维者](accounts.md#accounts)（单用户网关上就是你）的 Agent 为 `on`，对其他所有人的 Agent 为 `off`；启用 `trust_header` 时对所有人都为 `off`：否则每个成员都可能让网关自己在出站代理之外，向其选择的公网主机发送 https 请求（OAuth 发现、注册、令牌），因此由运维者开启远程服务器，最好同时设置 `remote_hosts`。开启后，除非 `remote_hosts` 列出了部分主机，否则任何主机都被允许，但仍受每个 Agent 的网络策略约束，而让 Agent 无法访问某个主机的正是网络策略：以默认 `[network] default_egress` 创建的 Agent 会就每个新域名询问其所有者。运维者不允许的远程服务器会被排除在每个 Agent 的策略之外，无论由谁设置，也无法添加到 Agent 的 MCP 设置中或在那里修改；已存在的条目保持原样，但不会运行。在多用户模式下，Agent 的服务器还仅限于其所有者角色所列出的那些（如上所述），因此由团队管理员决定成员可以使用哪些远程服务器。

<a id="settings-page"></a>
## 设置页面

Agent 的设置页有一个 **MCP servers** 区域：`can_use_mcp`、带开关、编辑和删除按钮的服务器列表，以及添加服务器的表单：本地服务器（名称、从已安装中选择的二进制文件、以空格分隔的参数、读写和只读路径、是否获得所有者的聊天），或远程服务器（名称、URL、传输方式、请求头、bearer 令牌或 OAuth，以及可选的 client id、client secret 和 scope）。Agent 运行时，每个服务器会显示它是否已启动、它的工具，以及未能启动的原因或此后发生的错误；远程服务器还会显示 Agent 的网络能否访问其主机，OAuth 服务器则显示是否已连接，并提供 **connect** 和 **disconnect**。本地服务器的 `env` 需通过 API 设置：`GET /agents/{id}/mcp` 返回 `can_use_mcp`、`servers`、`available_binaries`、运维者允许的内容（`remote`）、各服务器的启动情况（`status`）、每个已连接服务器的 OAuth 状态（`oauth`：其 URL、连接时间、令牌到期时间，以及失败的刷新）、未按设置运行的服务器及其原因（`refused`），以及 Agent 能否访问每个远程主机（`reach`）；`PATCH /agents/{id}/mcp` 接受 `can_use_mcp` 和 `servers`，后者整体替换 Agent 的服务器列表。`POST /agents/{id}/mcp/{server}/oauth` 开始连接（它返回要将浏览器引向的 `authorization_url`，并且需要请求带有 `Origin`），对同一路径发送 `DELETE` 则断开连接。修改写入 Agent 的策略覆盖配置，每次修改都以 `agent.mcp.updated` 记入审计。修改在 Agent 下次启动时生效。在多用户模式下，Agent 只运行其所有者角色中以相同名称列出的服务器，并使用角色中的设置，因此团队管理员通过角色的 `mcp_servers` 授予服务器（参见[策略](policy.md#policy)）。
