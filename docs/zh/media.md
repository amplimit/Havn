# 语音、视频与图片

[English](../en/media.md) | **简体中文**

<a id="voice-messages"></a>
## 语音消息

当设置了 `[transcription]` 时，送达 Agent 收件箱的语音消息和音频文件（Ogg/Opus、MP3、M4A、WAV、WebM、FLAC；最大 20 MB），无论来自聊天应用还是在 Web 聊天中上传，都会由网关转写。转写保存在文件旁边（`<file>.txt`），Agent 会连同文件一起收到它，并标注为用户提供的音频的转写；如果没有设置 `[transcription]`，或转写失败，Agent 会收到文件和一行说明未转写的文字。转写永远不会被当作命令：命令必须打字输入。此配置节无需重启即可生效。

设置了 `[transcription]` 时，Agent 还会获得一个由网关代为运行的 `transcribe` 工具：Agent 指定其工作区中的一个音频文件（录音、工具下载的音频，或从视频中截取的音频），得到其转写，标注为机器生成，生成方式和计量方式都与上文相同。网关自己读取该文件，最大 20 MB，必须是不经过任何链接即可到达的普通文件，并按扩展名、否则按文件开头的字节判断其类型。Agent 可以通过这种方式发送自己的任意文件，因此其工作区中的任何内容都可能到达转写提供方；不是音频的文件不会得到有用的结果。使用端点时，MP4 或 WebM 视频按原样发送（OpenAI 的端点会接收两者的声音）；使用模型时遇到视频（WebM 视频也包括在内），以及无论使用哪种方式遇到其他任何视频（`.mov`、`.mkv`、`.avi` 等），Agent 都会被告知先提取声音。音频时长没有单独的限制：一次调用（包括等待时间）超过 80 秒就会被放弃，并告诉 Agent 把音频切成几段；超过 20,000 个字符的转写会被截断，Agent 会被告知。在所有 Agent 之间，除发来的语音消息外，最多同时进行两次调用，同一用户的各 Agent 一次只进行一次；文件在轮到该调用时才读取。同一用户的各 Agent 合计每分钟最多调用 10 次，每次调用都以 `audio.transcribe` 连同路径记入审计日志。策略权限 `can_transcribe`（Agent 设置页面上的 "transcribe audio"）可移除该工具，在多用户模式下角色也可以禁止它。未设置它的策略（包括在它出现之前写的策略）沿用 `can_fetch_web` 的值，而后者默认开启：被禁止读取网页的角色或 Agent，在设置 `can_transcribe` 之前同样被禁止转写。针对 `file_read`（或 `file_*`）的规则也适用于它，在某个上下文中禁用 `file_read` 也会禁用它。在他人的对话中，它在运行前等待所有者，展示路径，且其返回的内容不会保留给那里之后的轮次（见[他人对话中的工具](chats.md#tools-in-other-peoples-conversations)）；在所有者自己的聊天、定时任务和心跳中，它与 Agent 的其他工具一样运行。未设置 `[transcription]` 时不提供该工具，在该配置节被删除后发起的调用会得到网关不转写音频的说明；在添加该配置节之前启动的 Agent，会在下次启动时获得该工具。

转写的用量计入 Agent 的每日 token 预算，发给它的语音消息也是如此：模型的 token 使用 Agent 所有者的凭据，端点的用量使用运维者的密钥。端点调用在发送前按声音可能的时长预订用量，宁可估长（WAV 按其采样率、声道数和采样大小计算，其他文件按其格式的低码率由文件大小估算，Ogg 和 WebM 按每秒 1.5 KB），每秒声音计 10 个 token，另加每秒 5 个 token 用于文本，预算不足时拒绝调用。之后按端点报告的用量结算（token，或按每秒 10 个 token 计的秒数），否则保持该估算值；已发送但失败或超时的调用也保持估算值，因为端点可能已经完成了处理，只有未能发送的调用不计入。它在用量页面上显示在提供方 `transcription` 和该端点的模型之下。

```toml
[transcription]
kind        = "endpoint"                   # 兼容 OpenAI 的 /audio/transcriptions 接口
base_url    = "https://api.openai.com/v1"  # 默认值；也可以是 Groq、本地 whisper.cpp 服务器等
model       = "gpt-4o-mini-transcribe"     # 默认值
api_key_env = "OPENAI_API_KEY"             # 默认值：存放密钥的环境变量，位于网关的环境中（/etc/lanting/lanting.env）

# 或者：使用 [[llm.models]] 中一个接受音频的模型来转写，使用 Agent
# 所有者的凭据，并受 Agent 的策略和预算约束
# kind  = "model"
# model = "openrouter:google/gemini-3.8-flash"
```

端点的密钥从环境变量读取，绝不从 config.toml 读取；当该变量未设置或为空时（本地服务器），不发送密钥。使用 `kind = "model"` 时，请选择接受音频的 OpenRouter 或 Gemini 模型（Anthropic 模型不接受音频，OpenAI 自己的 API 只接受 WAV 和 MP3，而 Telegram 语音消息是 Ogg/Opus）；该模型必须已列出并允许该 Agent 使用，其 token 计入 Agent 的预算。对发来的文件的转写耗时超过 90 秒会被放弃；最多同时进行四个转写。

<a id="videos"></a>
## 视频

设置了 `[video]` 时，Agent 会获得一个由网关代为运行的 `watch_video` 工具：Agent 指定其工作区中的一个视频，并就它提一个问题，网关把视频和问题放在一个请求中发给 `[video]` 的模型；该模型被要求依据视频所展示和所说的内容作答，时间以 MM:SS 表示，看不出来时如实说明。Agent 得到的回答标注为机器生成。Agent 自己的模型不必接受视频，因此使用任何模型的 Agent 都可以提问。网关读取文件的方式与 `transcribe` 相同（必须是不经过任何链接即可到达的普通文件，最大 `max_mb`，默认 20 MB，最多 30：发送视频期间，网关会在内存中持有其 base64 约三份，20 MB 的视频约占 80 MB 内存），接受 MP4、MOV、WebM 和 MPEG，按扩展名、否则按文件开头的字节判断；其他视频（`.mkv`、`.avi`、MPEG 传输流等）会被拒绝，并告诉 Agent 先转换格式；音频文件会被拒绝，并告诉它去转写；其他任何文件（图片、内容是 TypeScript 的 `.ts` 文件）则被告知不是视频。Agent 可以用 `start` 和 `end`（秒数、MM:SS 或 HH:MM:SS）指定视频的一部分：网关不剪辑视频，因此发送并计费的是整个视频，只是模型会被要求只看那一部分。一次调用（包括等待时间）超过 80 秒就会被放弃，超过 20,000 个字符的回答会被截断，Agent 会被告知。在所有 Agent 之间一次只运行一个调用，其余的在这 80 秒内排队等候；同一用户的各 Agent 合计每分钟最多调用 10 次。每次读取了文件的调用都以 `video.watch` 记入审计日志，附带路径和所问的片段，但不包括问题本身。模型的 token 计入 Agent 的每日 token 预算，使用 Agent 所有者的凭据：调用在发送前按视频时长预订用量，计法与聊天中发送的视频相同（见[模型](models.md#pictures-videos-and-documents)），之后按提供方报告的用量结算；已发送后才被放弃的调用，其输入保持预订，因为提供方可能已经读取了视频。策略权限 `can_watch_video`（Agent 设置页面上的 "watch videos"）可移除该工具，在多用户模式下角色也可以禁止它；未设置它的策略沿用 `can_transcribe` 的值，若后者也未设置，则沿用 `can_fetch_web` 的值。针对 `file_read`（或 `file_*`）的规则也适用于它，在某个上下文中禁用 `file_read` 也会禁用它；在他人的对话中，它在运行前等待所有者，且其返回的内容不会保留给那里之后的轮次，与 `transcribe` 相同。未设置 `[video]` 时不提供该工具；在添加该配置节之前启动的 Agent，会在下次启动时获得该工具。

```toml
[video]
kind   = "model"
model  = "openrouter:google/gemini-3.8-flash"  # [[llm.models]] 中一个接受视频的模型
max_mb = 20                                    # 默认值：发送的视频最大多少 MB，最多 30
```

请选择接受视频的 OpenRouter 或 Gemini 模型：OpenRouter 的模型以 `video_url` data URL 的形式收到视频，Gemini 的模型以内联数据收到，而 Gemini 的 API 每个请求最多接受 20 MB 内联数据（含 base64 编码），因此 `gemini:` 模型最多收到约 15 MB 的视频，更大的会被拒绝（经由 OpenRouter 访问同一模型则可用满 `max_mb`）；其他提供方的模型会被拒绝。超出 1 到 30 范围的 `max_mb` 会被限制在该范围内，并在读取配置时给出警告。该模型必须已列出并允许该 Agent 使用。此配置节无需重启即可生效。

<a id="pictures"></a>
## 图片

设置了 `[images]` 时，Agent 会获得一个由网关代为运行的 `generate_image` 工具：Agent 描述一张图片，还可以指定工作区中的一张图片加以修改（PNG、JPEG 或 WebP，最大 15 MB，读取方式与 `transcribe` 读取文件相同），以及形状和名称；网关让 `[images]` 的模型生成图片，放入工作区的 `images/`，并发送到 Agent 正在回复的对话中（在定时任务中只保存）。Agent 不持有任何密钥，它自己的模型也不必会生成图片。

```toml
[images]
model   = "openrouter:google/gemini-nano-banana-3"  # provider:model
per_day = 20                                        # 默认值：一个 Agent 每天（UTC）生成的图片数
```

提供方可以是 `openrouter`、`openai` 或 `gemini`，使用 Agent 所有者的凭据；也可以是 `api = "openai"` 且提供 `/images/generations` 的 `[llm.endpoints]` 服务器，例如 LocalAI、SGLang 或 vLLM-Omni；要修改图片，它还须支持以 `image[]` 携带图片的 `/images/edits`，并非所有服务器都支持。该模型不回复聊天，因此不必列在 `[[llm.models]]` 中；策略的 `allowed_models` 若列出了模型，则也须列出它。图片按张计价，token 预算难以反映，因此一个 Agent 每天最多生成 `per_day` 张，同一用户的各 Agent 一次只生成一张，用量页面也会单独计数。提供方报告的一张图片所用的 token 计入 Agent 的每日 token 预算和凭据的上限。提供方因内容、请求或凭据而拒绝的，不计为一张图片；因其他原因没有得到的（超过 280 秒、代理放弃等待、应答中没有图片）则计入，因为可能已经产生费用。每张图片都以 `image.generated` 记入审计日志，附带其路径，但不包括描述。策略权限 `can_generate_images`（Agent 设置页面上的 "make pictures"）可移除该工具，在多用户模式下角色也可以禁止它；未设置它的策略沿用 `can_transcribe` 的值，若后者也未设置，则沿用 `can_fetch_web` 的值。针对 `file_read` 的规则适用于它所修改的图片；在他人的对话中，它在运行前等待所有者。图片凭该工具自己的许可发送到对话中，即使那里禁用了 `send_file`；停止回复不会停止正在生成的图片。此配置节无需重启即可生效；在添加它之前启动的 Agent，会在下次启动时获得该工具。

Dashboard 的**媒体**页面显示 `[images]`、`[transcription]` 和 `[video]`，把它们写入 config.toml（文件的其余部分保持不变），可以移除其中一个，也可以用你的凭据各试一次（转写服务则使用网关的密钥）：一张小图片、一秒钟的提示音、两秒钟的红色视频。它不会写入以 `LANTING_` 开头的 `api_key_env`，那些变量属于网关自己。启用 `trust_header` 时它只显示这些配置，且不显示转写服务的地址和变量名，因为它们属于运维者。其背后的接口是 `GET /settings/media`、`PUT /settings/media/{images|transcription|video}` 加上 `{"version": ..., "set": {...} | null}`（审计为 `settings.media.changed`），以及 `POST /settings/media/{...}/check` 加上 `{"version": ...}`。
