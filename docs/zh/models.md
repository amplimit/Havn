# 模型

[English](../en/models.md) | **简体中文**

Agent 可用的模型列在 `[[llm.models]]` 中，每项写作 `provider:model`。其中 provider 为 `anthropic`、`openai`、`openrouter`、`gemini` 或 `[llm.endpoints]` 中的某个端点（见下文），决定所用的 API 和凭据；模型名是第一个 `:` 之后的全部内容。未设置自己 `model` 的 Agent 使用 `[llm] default_model`，未设置时使用列表第一项，并随其变化而变化。未列出的模型会被拒绝，因此列表为空时 Agent 无法聊天。`lanting model add/remove/default` 和 Dashboard 的模型页面会通过网关编辑此列表，并写回该文件（其他键和注释保持不变）；开启 `trust_header` 时，只能通过该文件修改：

```toml
[llm]
default_model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # 可选

[[llm.models]]
id = "anthropic:claude-sonnet-4-6"
label = "Sonnet 4.6"            # 可选，在 Dashboard 中显示

[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
max_output_tokens = 32000       # 可选，该模型 max_tokens 的上限
```

<a id="prices-and-thinking"></a>
## 价格与思考

模型的 `price` 给出其 token 价格（美元 / 百万 token），供用量页面使用：`price = { input = 3.0, output = 15.0, cache_read = 0.3, cache_write = 3.75 }`（缓存读写未填写时按输入价格计）。Dashboard 的模型页面也可以设置、修改和清除它（开启 `trust_header` 时只能通过文件修改）。价格不会自动获取：没有价格的模型只显示 token 数。费用按查看页面时设定的价格计算，因此修改价格也会改变过去的费用。预算仍以 token 计。

只有模型条目说明了思考方式时，才会要求模型思考，因为各提供方和模型的方式不同，且没有维护相应的列表：`thinking = { style = "toggle" }` 为开或关；`style = "effort"` 接受 `levels`（如 `["low", "medium", "high"]`，按模型自身的叫法）；`style = "budget"` 接受 `budgets`，即 token 数（不适用于 `openai:` 模型，也不适用于 OpenAI API 端点的模型）。`default` 是对话未作选择时的取值（未设置则为关），`mandatory = true` 则为始终思考的模型去掉"关"选项。网关按各 API 的方式发出请求：Anthropic 使用自适应思考，档位通过 `output_config.effort` 指定（当前 Claude 模型接受 `low`、`medium`、`high`、`xhigh`、`max` 等 `effort` 档位；`budget` 方式仅适用于 Haiku 4.5 及更早的模型，当前模型会拒绝），以摘要形式显示，且不带 temperature；OpenAI 兼容接口使用 `reasoning_effort`；OpenRouter 使用 `reasoning`；Gemini 使用 `thinkingConfig`。在一次回复中，推理内容会随每次工具调用一并回传，这是 Anthropic 和 DeepSeek 的要求；模型返回的推理在 Web 聊天中折叠显示。"关"对 Anthropic 和 OpenAI 兼容端点不发送任何参数，因此默认会思考的模型仍会继续思考：请为这类模型设置 `mandatory = true` 及其最低档位（`low`，或其 API 支持时的 `minimal`/`none`）；无法停止思考的 Gemini 模型（2.5 Pro、3 Pro）同理，其"关"即 `thinkingBudget = 0`。可用 `lanting model thinking <id> effort:low,medium,high --default medium`（或 `toggle`、`budget:2048,8192`、`none`）或在模型页面设置，并用 `lanting model check <id>` 或页面上的检查按钮测试：它会向模型发送一个很短的问题（使用调用者的凭据，最多 4096 token），并报告模型是带推理回答、不带推理回答还是拒绝了请求；开启 `trust_header` 时，只检查已列出的模型，且按列出的配置检查。Web 聊天的输入框可为单个对话选择模型和思考方式（Agent 所有者或账户管理员也可在对话中使用 `/think`）；对没有 `thinking` 的模型，思考菜单显示为灰色；对话模型不支持的选择会回退到其默认值。生成标题、摘要和整理记忆时会要求模型不思考。

```toml
[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium" }

[[llm.models]]
id = "anthropic:claude-sonnet-5-5"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium", mandatory = true }
```

<a id="pictures-videos-and-documents"></a>
## 图片、视频与文档

聊天中发送的图片（Agent 收件箱中的 PNG、JPEG、GIF、WebP 或 HEIC）会根据当前轮次模型的 `vision` 设置展示给模型。超过 3.75 MB 或单边超过 8000 像素的图片，以及 HEIC 照片，会以网关在收到时生成的副本展示：单边最多 2048 像素，按照片方向旋转，sRGB，JPEG 格式（透明图片则为 PNG），与原图一起保存为 `.<file>.shown`。原图保留在收件箱中供 Agent 的工具使用。无法生成副本时（文件损坏、超过 6700 万像素、非 HEVC 编码的 HEIC、AVIF），模型会收到一行说明图片未展示。`vision = true` 时始终展示，`vision = false` 时从不展示：模型会收到一行说明它看不到该图片，Agent 会如实告知用户。未设置时则会尝试展示。当提供方直接拒绝包含图片的请求（4xx，但不包括认证、付费或限流类拒绝）时，请求会以说明文字替代每张图片再发送一次；若仍被拒绝，Agent 收到第一次的拒绝结果。若第二次请求成功，且拒绝信息表明该模型不接受图片（如 OpenRouter 返回 404 "No endpoints found that support image input"，或 OpenAI 返回 "image_url is only supported by certain models"），则此后该模型直接收到说明文字，直到其条目变更或网关重启，网关还会记录一条警告，建议设置 `vision = false`。其他原因的拒绝（图片损坏、上下文过长）不会被记住。可用 `lanting model add <id> --vision` 或 `--no-vision`，或在模型页面设置。

聊天中发送的视频（MP4、MOV、WebM 或 MPEG，按扩展名、否则按文件开头的字节判断）在当前轮次的模型接受视频时，会随消息一起发给它：`video = true` 时始终发送，`video = false` 时从不发送；未设置时，按 OpenRouter 对该模型的列示判断（其 `input_modalities`，来自 OpenRouter 的模型列表，在某轮首次带有视频时读取，每天一次；`:nitro` 这样的路由变体算作其对应的模型），在 Gemini 自己的 API 上则对 Gemini 模型发送。只有 OpenRouter 和 Gemini 模型会收到视频。视频只随它被发送的那一轮的请求一起发出，因为一轮中的每个请求都会重新携带整个对话；之后的轮次会收到一行说明那里发过一个视频，因此如果视频和关于它的问题分成两条消息发送，问题所在的轮次得到的只是这行说明。不接受视频的模型同样会收到一行说明，其他格式的视频（说明会提示先转换格式）或超出请求容量的视频也是如此。当 Agent 拥有 `watch_video` 工具时，每行说明都会指出可以用它来回答关于该视频的问题。一个请求中的视频合计最多占 `[attachments] video_bytes`（默认 20 MB），视频和图片合计最多 30 MB 的 base64（22.5 MB 的文件），在 Gemini 自己的 API 上为 18 MB（13.5 MB 的文件），因为该 API 每个请求最多接受 20 MB 的内联数据：先读取该轮的视频，再读取图片，从最新的开始，在剩余容量内放入。视频的 token 数（用于预算，以及让聊天适配模型的上下文窗口）按其 MP4、MOV 或 WebM 头部标明的时长计算（取影片头和各轨道头中最长的；每秒 110 个 token，Gemini 的计法约为 92），头部未标明时按其大小计算（其 base64 每 100 字节计 1 个 token，最多 100,000）。该轮的每个请求都会重新读取并编码视频。发送了视频的请求被直接拒绝时，会以说明行替代视频再发送一次；若拒绝信息表明该模型不接受视频（如 OpenRouter 返回 "No endpoints found that support video input"），则此后一小时内该模型直接收到说明行。经由 OpenRouter 向 Gemini 模型发送带视频的请求时，会优先请求 Google AI Studio（不行再回退到其他提供方）：其提示词缓存会接住该轮中重复发送的视频，价格约为十分之一，而实测时 Vertex 完全没有缓存。可用 `lanting model add <id> --video` 或 `--no-video`，或在模型页面设置。

聊天中发送的文档（PDF、Word `.docx`、电子表格 `.xlsx`、`.xlsm`、`.xls` 和 `.ods`、演示文稿 `.pptx`、`.pptm` 和 `.ppsx`）会把其文本保存在旁边，即 `<file>.txt`，Agent 会连同消息一起收到它。演示文稿的文本按幻灯片放映顺序逐张给出：每张幻灯片的编号和标题（以及是否隐藏）、其文本框和项目符号、表格和图片描述，然后是演讲者备注；日期、页脚和幻灯片编号会被略去。PDF 的文本逐页读取。其中几乎没有可读文本的页面（除空格外少于 32 个字符：扫描页、图片页，或使用文本读取器无法映射的字体的文本）会被绘制为图片，最多 20 张，单边最多 1600 像素，按页码保存在旁边，即 `.<file>.page-<n>.jpg`；几乎全白的页面（空白背面、分隔页：每 10,000 个像素中有墨迹的少于 5 个）不保存图片，也不计入其中，Agent 收到的说明行会注明这类页面有多少。说明行会列出每张图片的名称，供 Agent 用 `view_image` 查看（模型需具备 `vision`），并说明其中有多少页文本很少：当所有页面都没有文本时，会说明它很可能是扫描件。已读出的文本与其他 PDF 一样保存。页面在另一个转换子进程中绘制（参见[读取网页](configuration.md#reading-web-pages)），且仅针对含有此类页面的 PDF，使用 [hayro](https://github.com/LaurenzV/hayro)（一个用 Rust 编写的 PDF 渲染器）：每页生成后立即传出，因此在子进程超时之前生成的页面都会保留（10 秒后，或会使图片超过 24 MB 时，它不再开始新的页面），并且只从中取所请求的页面。页面无法绘制时，Agent 会被告知。文本无法读取的 PDF 从第一页开始绘制。完全无法读取的文档，会告知 Agent 它已加密、已损坏（读取器处理失败），或过大、过慢而无法读取（读取器被某项限制终止）。Agent 自己的文件不会被转换：`file_read` 只读取文本文件。

<a id="older-configs-and-output-limits"></a>
## 旧配置与输出上限

从没有模型列表的旧版网关升级后首次启动时，Agent 和策略中的模型名会被改写为 `provider:model`，provider 按旧版网关从名称推断的方式确定；若 `config.toml` 中还没有 `[llm] models`，现有 Agent 使用的模型会被加入其中（若存在未指定模型的 Agent，则以旧版网关为其分配的 `anthropic:claude-opus-4-6` 打头）。全新安装或没有 Agent 的升级安装以空列表启动：首次聊天前请用 `lanting model add` 添加模型。

无论 Agent 请求多少，每次 LLM 调用的 `max_tokens` 都受 `[llm] max_tokens_ceiling` 限制（默认 128000，即已知模型中最大的输出上限；在 `lanting gateway restart` 时生效）。进行中的调用会在其计费的各上限中预留至多这么多输出 token，因此在共享凭据设置了较小上限时，请调低该值，以免某个用户的大 `max_tokens` 占用其他所有人的剩余预算：

```toml
[llm]
max_tokens_ceiling = 16000   # 0 会被拒绝
```

<a id="other-endpoints"></a>
## 其他端点

如需将某个提供方的调用发往使用相同 API 的其他端点（内部 LLM 网关，或测试中的 mock），请在 `[llm.base_url]` 下设置其基础 URL。提供方的凭据也会发送到那里，因此凡不在网关主机上的地址都应使用 `https`。只有运维者的配置可以设置它，Agent 和 API 用户不能，且在 `lanting gateway restart` 时生效。各键及默认值为 `anthropic`（`https://api.anthropic.com`）、`openai`（`https://api.openai.com/v1`）、`openrouter`（`https://openrouter.ai/api/v1`）和 `gemini`（`https://generativelanguage.googleapis.com/v1beta`）：

```toml
[llm.base_url]
anthropic = "https://llm-gateway.internal.example"
```

<a id="local-models"></a>
## 本地模型

本地模型服务（Ollama、llama.cpp 的 server、vLLM、LM Studio）或任何其他 OpenAI / Anthropic API 服务，可在 `[llm.endpoints]` 下以自定义名称添加，其模型随后以该名称作为 provider（如 `ollama:qwen3`，用于 `[[llm.models]]`、`lanting model add`、模型页面和 Agent 配置），内置提供方保持不变。`api` 为 `openai`（Chat Completions，地址为 `<base_url>/chat/completions`，发送 `max_tokens`，思考通过 `reasoning_effort` 指定，即按档位或开/关）或 `anthropic`（Messages，地址为 `<base_url>/v1/messages`）；下文的 `claude-cli` 则改为运行 Claude Code。若需要密钥，则存为 `llm:<name>`（`lanting credential add llm:ollama <key>`，或在凭据页面列表中选择该端点），且只查找这个名称，不查找不带前缀的名称；调用者没有该密钥时，请求不带密钥发送，但仍计入 Agent 的预算并显示在用量页面。名称以小写字母开头，后跟最多 31 个小写字母、数字、`-` 或 `_`，且不能与内置提供方重名。`base_url` 为 http(s) URL：明文 `http` 只能用于网关主机或你自己的网络，因为提示词、回复和密钥都会以明文传输（对其他主机使用明文 `http` 时网关会记录警告）。端点仅由运维者配置，在 `lanting gateway restart` 时生效：在此之前，引用了启动后新增、删除或修改的端点的模型列表不会重新加载（网关会记录原因），模型页面和 `lanting model` 也不会保存运行中的网关无法调用、或 config.toml 无法据以启动的配置：

```toml
[llm.endpoints.ollama]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"

[llm.endpoints.lan-vllm]
api = "openai"
base_url = "http://192.168.1.20:8000/v1"

[[llm.models]]
id = "ollama:qwen3:8b"
context_window = 32768          # 与服务启动时的设置一致
```

<a id="claude-code"></a>
## Claude Code

**将 Claude Code 用作模型。** `api = "claude-cli"` 的端点用 `claude` 命令（Claude Code）作答，所用的是在网关主机上以运行网关的用户身份执行过 `claude /login` 的人的订阅计划（参考 unit 为 root：先 `sudo claude`，再 `/login`）。它使用 `command` 而不是 `base_url`：`PATH` 中的命令名（未设置时为 `claude`）或绝对路径。在 systemd 下，网关的 `PATH` 不包含 Claude Code 安装程序存放它的 `~/.local/bin`，因此请写出该路径（`/root/.local/bin/claude`）；用 npm 安装的还需要该 `PATH` 中有 `node`。兰亭只负责运行该命令：订阅计划是否允许 Agent 在其所有对话中使用它，由登录者依据 [Anthropic 关于 Claude Code 的条款](https://code.claude.com/docs/en/legal-and-compliance) 自行判断。模型是端点名称之后的部分：别名（`sonnet`、`opus`、`haiku`）或模型的完整名称（字母、数字、`.`、`_`、`-`、`[`、`]`）。思考只能按档位设置（`thinking = { style = "effort", levels = ["low", "medium", "high"] }`，档位须是 `claude --effort` 接受的值）；聊天选择的档位以 `--effort` 传入，“关”则不传任何档位，但这不会阻止当前的模型思考。Claude Code 不提供模型的推理过程，因此聊天中和检查（模型页面或 `lanting model check`）中都不会显示推理。

每次调用都在网关用户缓存下的一个独立目录中运行 `claude -p`（`~/.cache/lanting/claude-runs`，权限 `0700`，调用结束后删除；网关在此期间停止而遗留的目录会在下次调用时删除）：
- 仅作为模型：不使用 Claude Code 自己的工具、MCP 服务器、技能、斜杠命令或记忆，不读取任何目录的 `CLAUDE.md`，也不使用用户或项目的设置（`--setting-sources local`），并以 Agent 的提示词取代 Claude Code 自己的提示词；
- 环境中只有该命令所需的变量（`HOME`、`PATH`、区域设置、代理和 CA 文件、`CLAUDE_CONFIG_DIR`），Agent 的输出上限以 `CLAUDE_CODE_MAX_OUTPUT_TOKENS` 传入，并关闭其自动更新：绝不传入 `LANTING_AGE_KEY`，也不传入 `ANTHROPIC_API_KEY` 或其他密钥，因为它们会取代登录状态；
- 仅限文本：Agent 的工具在系统提示词中描述，此前的对话作为一条消息发送，每一轮都放在以随机单词结尾的标签之间，因此 Agent 读到的网页或工具输出无法冒充单独的一轮；模型写出的调用会作为工具调用返回，由 Agent 像执行其他模型的调用一样执行，在写出过程中不会显示。图片、音频和其他文件不会发送（模型会被告知有内容未显示，也不会为它读取图片），因此 `claude-cli` 模型不会作为转写或视频的可选模型。

网关上最多同时进行 4 次运行，因为它们共享同一个订阅计划的限额，每次运行最长 15 分钟；已给出回答却没有结束的运行会被终止。触及订阅计划限额的运行视为限流，并按命令给出的原话说明；在限额重置之前，不会再为该模型启动该命令的运行（仍会尝试其他模型，因为限额可能只针对某个模型）：若该模型的条目列出了 `fallback`，在此期间由它作答。缺少登录或登录已过期时会如实说明，并给出重新登录的命令；超出模型可接受长度的提示词会作为提示词过长报告，从而缩短聊天。用量与其他模型一样以 token 记录；不要为它设置 `price`，因为订阅计划不按 token 计费；`context_window` 请设为该模型在该订阅计划下的上下文窗口（Claude Code 报告 Max 订阅计划下 Sonnet 5.5 为 1,000,000 个 token）；设得更小只会让聊天更早被缩短。

```toml
[llm.endpoints.claude]
api = "claude-cli"
command = "/root/.local/bin/claude"

[[llm.models]]
id = "claude:sonnet"
context_window = 200000          # 或订阅计划给出的值
thinking = { style = "effort", levels = ["low", "medium", "high"] }
```
