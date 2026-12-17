# 配置
<a id="configuration"></a>

[English](../en/configuration.md) | **简体中文**

网关配置位于 `~/.config/lanting/config.toml`：

```toml
listen = "127.0.0.1:8080"
db_path = "~/.local/share/lanting/lanting.db"
```

记忆、技能和过去的聊天都按关键词搜索。早期版本用于向量搜索的 `[embedding]` 自 v0.3.3 起被忽略：仍包含它的配置可以启动，但会给出警告，该段可以删除。

配置修改会实时生效：`allowed_origins`、`[llm] default_model`、`[[llm.models]]` 和 `[channels]` 就地应用，其他修改（`listen`、`db_path`、各种路径、`[[bindings]]` 等）会记录为需要 `lanting gateway restart` 才能生效——网关从不自行重启。在 `[channels]` 中，谁可以联系机器人（`dm_policy`、`allow_from`、`group_policy`、`allow_groups`、`admins`、`bot_username`）对下一条消息生效；新增或移除账户，或修改其 `adapter_token_ref`，会记录为需要重启，因为适配器的会话是凭其令牌接入的（已修改账户的策略仍会立即生效）。`[workspace] browse`、`[tasks] enabled`、`[channel_texts]`、`[transcription]`、`[video]` 和 `[attachments]` 也会就地应用。每个 Agent 的资源限制来自 Agent 的角色策略，而不是全局配置块。

<a id="web-search"></a>
## 网页搜索

Agent 可使用由网关代为执行的 `web_search` 工具，因此没有网络出口的 Agent 也能使用，搜索密钥也不会进入沙箱。该工具返回标题、URL、摘要和发布日期，Agent 会被要求以纯链接形式引用 URL。在默认的 `provider = "auto"` 下，每个 Agent 所有者的搜索使用以下各项中第一个其拥有密钥的后端：

1. Brave、Tavily 或 Exa 的密钥，以凭据形式添加为 `search:brave`、`search:tavily` 或 `search:exa`（`lanting credential add search:brave <key>`）；
2. 其 OpenRouter LLM 密钥，在列出了 `openrouter:` 模型时，通过 OpenRouter 基于 Exa 的网页搜索（每次约 $0.007，消耗 OpenRouter 额度）。搜索使用 `[search] openrouter_model`；未设置时，若默认模型是 OpenRouter 模型则用默认模型，否则用列表中第一个 OpenRouter 模型；
3. 位于 `searxng_url` 的 SearXNG 实例，无需密钥（需启用其 `json` 格式）。

若某个后端失败（配额用尽、服务中断、密钥被拒），会尝试下一个。一个都没有时不提供该工具；`lanting doctor` 和 `GET /search` 会显示所用的后端。每次搜索都会连同查询内容记入审计日志 `web.search`，同一用户的所有 Agent 合计每分钟最多搜索 `per_user_per_minute` 次。策略权限 `can_search_web`（默认开启）可移除该工具。在 `lanting gateway restart` 时生效：

```toml
[search]
provider = "auto"            # 或 off、brave、tavily、exa、openrouter、searxng
searxng_url = "http://127.0.0.1:8888"
max_results = 5              # 1 到 10；Agent 可自行指定数量
per_user_per_minute = 20     # 0 表示不限

[search.base_url]            # 可选：brave、tavily、exa
brave = "https://search-proxy.internal.example"
```

<a id="reading-web-pages"></a>
## 读取网页

Agent 还可使用由网关代为执行的 `web_fetch` 工具：Agent 提供 URL 和想了解的内容，网关读取页面并通过一次模型调用基于页面作答，Agent 得到的是答案而非页面本身。没有网络出口的 Agent 也能使用，长页面也只占用 Agent 上下文中答案的篇幅。

- 网关会把 `http` 升级为 `https`，拒绝包含用户名或密码的 URL，并只连接公网地址（在 DNS 解析后及每次重定向时检查，范围与 Agent 防火墙相同，另加网关主机自身的地址）。同一主机内的重定向会被跟随；跳转到其他主机的重定向会返回给 Agent，由它再发起一次调用读取。
- HTML 转换为 Markdown 并将链接改为绝对地址，PDF 转换为文本，Word 文档、电子表格和演示文稿（连同演讲者备注）按与在聊天中发送时相同的方式转换为 Markdown，文本和 JSON 按原样读取；没有文本层的 PDF（扫描件）会被告知是扫描件，因为 `web_fetch` 只读取文本；GBK 等旧字符集会被解码。页面最多读取 10 MB，答案每次覆盖页面的 100,000 个字符；结果会告知 Agent 继续读取的偏移量。转换后的页面按 Agent 缓存 15 分钟。
- 页面在网关二进制的一个子进程中解析，该子进程在异步运行时启动之前创建，没有网络（独立的网络命名空间）、不能获取新权限、地址空间为 1 GB、CPU 时间 20 秒、不能写文件，30 秒后被终止；网关以 root 运行时，子进程以 `nobody` 身份运行。以其他用户运行的网关需要非特权用户命名空间来创建子进程，否则 `web_fetch` 会失败；网关在启动时检查这一点并记录警告。子进程仍可读取其用户有权读取的文件，因此请保持网关文件的私密性。页面 URL 通过 stdin 传给子进程，而不是放在参数中。导致解析器崩溃或卡住的页面只会让该次调用失败。转换后的文本每页最多保留 8 MB，15 分钟缓存最多占用 128 MB。
- 若 Agent 的 `allowed_models` 允许且其所有者拥有该提供方的凭据，答案由 `[fetch] model` 生成，否则使用 Agent 自身的模型，并像 Agent 自身的调用一样计费：计入 Agent 所有者的凭据和 Agent 的 token 预算。整次调用限时 75 秒。
- Agent 只能读取网关看到来自其模型之外的 URL：用户发给它的消息中（WebChat 和渠道）、`web_search` 结果中、以这种方式读取的页面上的链接，或重定向目标，有效期为网关启动后的 24 小时内。模型自身的文本和其他工具的输出（shell 命令、文件、MCP 服务器）都不会新增可读 URL，因此模型无法把 Agent 中的数据塞进它自选的 URL。策略 `network_policy.allowed_domains` 中的域名（一个域名同时匹配其子域名）无需满足上述条件即可读取，路径和查询不限；仅因域名被允许而读取的页面上的链接和重定向不会被记录，因为这类页面可能回显模型放进 URL 的内容。`blocked_domains` 中的域名永远不会被读取。被拒绝的 URL 不会被回显。
- 每次通过策略和速率检查的调用都会连同 URL 记入审计日志 `web.fetch`，同一用户的所有 Agent 合计每分钟最多读取 `per_user_per_minute` 个页面。策略权限 `can_fetch_web`（默认开启）可移除该工具；升级时，对已关闭 `can_search_web` 或 `can_access_network` 的角色和 Agent 覆盖配置，会一并关闭此权限。在 `lanting gateway restart` 时生效：

```toml
[fetch]
model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # 可选，须为 [[llm.models]] 之一
per_user_per_minute = 30     # 0 表示不限
```

允许和屏蔽的域名可在多个层级设置，且只会叠加：Agent 获得所有层级的条目，屏蔽优先于允许。

- 运维者用 `[network] blocked_domains = ["example.com"]` 为所有 Agent 屏蔽域名（重启后生效）。
- 团队管理员在角色策略中设置 `network_policy.allowed_domains` 和 `blocked_domains`，作用于成员的 Agent。属于多个角色的成员会获得所有角色的屏蔽域名。
- 每个用户可为自己的所有 Agent 维护列表（`GET` 和 `PUT /me/domains`，或 Agent 设置页面），每个 Agent 也有自己的列表（`PATCH /agents/{id}/web`，带 `allowed_domains` 和 `blocked_domains`）。二者都不能移除上级设置的条目。

条目为 `example.com`（涵盖其子域名）或 `*.example.com` 这样的域名，使用 ASCII（国际化域名用 punycode），至少包含一个点；每个列表最多 500 条。列表对 `web_fetch` 立即生效：网关在每次调用时解析。若无法读取某用户自己的列表，该用户的 Agent 在恢复之前都无法使用 `web_fetch`。
