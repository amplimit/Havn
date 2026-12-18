# Dashboard
<a id="dashboard"></a>

[English](../en/dashboard.md) | **简体中文**

网关自带与其版本对应的 Dashboard，无需另行安装或启动：
打开 `http://localhost:3000`，创建一个 Agent，即可开始聊天。
它在 config.toml 的 `dashboard_listen` 上提供服务
（默认 `"127.0.0.1:3000"`，设为 `""` 则不提供），管理 API 位于同源的
`/api` 下，网页聊天位于 `/ws` 下。

在你开启登录之前，它不要求登录：任何能打开它的人都可以做任何事。未设置 `trust_header` 时，它只响应发往
`localhost`、`127.0.0.1` 或 `[::1]`（或 `allowed_origins` 中列出的 origin）的请求，
因此主机名解析到 127.0.0.1 的网页无法使用它；`listen` 上的管理 API 也做同样的检查。
从其他机器访问时，请使用 SSH 隧道
（`ssh -L 3000:127.0.0.1:3000 <server>`），或在前面放一个代理并让大家登录：
使用 [兰亭自己的账号](accounts.md#accounts)，或[你们的单点登录](accounts.md#multi-user-mode-behind-an-sso-proxy)。

它可以显示为 English 或中文，由每个用户在侧边栏底部选择，
并随用户保存在网关上（`PUT /me/language`，加上
`{"language": "zh"}`，`null` 表示跟随浏览器的语言），因此换到
另一个浏览器也会沿用；在用户选择之前，由浏览器的语言决定。网关
自己给出的回答（错误、拒绝）保持网关原本的说法。Dashboard 的
语言与 Agent 的语言（`config.language`，见 [语言](chats.md#language)）相互独立，
后者决定兰亭为该 Agent 编写内容所用的语言。

在语言下方，每个用户可以用同样的方式选择外观：浅色、深色或跟随系统
（`PUT /me/theme`，加上 `{"theme": "dark"}`，`null` 表示跟随系统），
在用户选择之前，由系统的设置决定。

从源码构建的网关，如果先构建了 Dashboard（在 `apps/dashboard` 中运行
`npm ci && npm run build`，需要 Node.js 22.13+；install.sh 检测到 npm 时会自动执行），
就会将其嵌入；否则该端口会提示如何构建。开发服务器（`npm run dev`）请参阅
[apps/dashboard/README.md](../../apps/dashboard/README.md)。

<a id="usage"></a>
## 用量

Dashboard 的 **usage** 页面（`GET /usage?days=30`）显示调用者的模型调用用量，时间范围从 7 天到一年：调用次数和 token 数，以及对 `[[llm.models]]` 条目设有 `price` 的模型（见“配置”）以美元计的费用，包括总计以及按天、按 Agent 和按模型的细分。天数按完整的 UTC 日计算。每次调用都计入所请求的模型（以 `[[llm.models]]` 中的名称为准），从提供商提示词缓存读取和写入的输入 token 分开计价；这两点都从 v0.2.9 开始记录，因此此前的调用计入提供商返回的名称（通常不是已配置的名称，因此没有定价），其缓存 token 按输入价格计算。仍在进行中、或提供商未报告用量的调用，按为其预留的量（即上限）计算，页面会显示这类调用的数量。通过搜索后端（Brave、Tavily、Exa）进行的搜索单独统计，不算作模型调用。删除凭据时，其上的用量会保留，计为不经凭据的用量。未设置 `trust_header` 时，网关的运维者（其第一个用户，在网关首次启动时创建：在单用户网关上就是你；见[账号](accounts.md#accounts)）可以查看任意用户或所有人的用量（`?user=<id>` 或 `?user=all`），并附有按用户的合计；设置 `trust_header` 时，每个人只能看到自己的用量。团队管理员保留团队的用量页面。

<a id="metrics"></a>
## 指标

在 config.toml 中设置 `metrics_listen`（例如 `"127.0.0.1:9464"`；默认为空，即不提供），网关便会在该地址的 `/metrics` 上以文本格式提供 Prometheus 指标，且无需登录：请将其限制在回环地址或只有你的 Prometheus 能访问的网络上（不是回环地址时网关会发出警告，但仍会提供服务，这一点与 `listen` 不同）。它必须使用独立的端口，并在 `lanting gateway restart` 时生效；如果端口被占用，网关会提示并在没有指标的情况下运行。计数器在网关启动时从零开始：

- `lanting_build_info{version}`、`lanting_uptime_seconds`；
- `lanting_agents_connected` 和 `lanting_channel_adapters_connected`，当前值；
- `lanting_llm_calls_total{provider, model, outcome}`，为 Agent 发起的 LLM 调用，对提供商的每次调用只计一次，无论尝试了多少个凭据（网关缩短后重新发送的请求会再计一次；`web_fetch` 尝试的每个模型也各计一次）。通过 OpenRouter 进行的网页搜索不计入此处，网关自身的调用（例如检查模型）也不计入。`outcome` 为 `ok`、`no_credential`、`unavailable`、`upstream_error`、`transport_error`、`budget_exhausted` 或 `other_error`；
- `lanting_llm_tokens_total{provider, model, direction}`，有应答的调用的输入 token（含缓存读取和写入）和输出 token；
- `lanting_channel_messages_total{channel, direction}`，适配器传入的消息（全部，包括被拒绝的）以及写给适配器的回复（分段发送的回复每段都计数；适配器重连后重写的回复只计一次）；
- `lanting_cron_runs_total{outcome}`，定时任务的运行次数：`success`、`failure`（也包括无法发送给其 Agent 或其输出无法保存的情况），或被唤醒检查 `skipped`。

每个提供商最多记录 1000 个模型，渠道最多 1000 个；超出后新出现的一律计为 `__other__`。

<a id="browsing-an-agents-workspace"></a>
## 浏览 Agent 的工作区

Agent 的所有者可以在 Dashboard（Agent 的 **workspace** 页面）中浏览其工作区中的文件：目录、就地显示的文本和图片，以及可下载的任意文件。该功能只读，且默认关闭，需网关允许：

```toml
[workspace]
browse = true   # 默认 false
```

Dashboard 的 **settings** 页面可开启或关闭它并写入 config.toml（开启 `trust_header` 时只能通过文件修改）；修改立即生效。开启时，每个 Agent 都有该页面，除非其所有者在 Agent 设置页面关闭（`PUT /agents/{id}/workspace/access`）；关闭时，所有 Agent 都没有该页面，Agent 的设置也无法开启它。只有所有者可以浏览，且不能从其他站点的页面访问。工作区中的链接会列出其指向但从不跟随；Agent 的数据库和 `.lanting` 从不列出或发送（按名称判断：Agent 复制到别处的副本会像普通文件一样显示，因为 Agent 本来就能读取它们）；超过 50 MB 的文件不会发送；图片就地显示，其他内容均作为下载发送。变更记入审计日志 `workspace.browse.changed` 和 `agent.workspace_browse.changed`。
