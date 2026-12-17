# Models

**English** | [简体中文](../zh/models.md)

The models agents may use are listed in `[[llm.models]]`, each as `provider:model`, where the provider is `anthropic`, `openai`, `openrouter`, `gemini` or an endpoint of `[llm.endpoints]` (see below) and picks the API and the credentials used; the model name is everything after the first `:`. Agents without a `model` of their own use `[llm] default_model`, or the first entry when it is unset, and follow it when it changes. A model that is not listed is refused, so with an empty list agents cannot chat. `lanting model add/remove/default` and the dashboard's models page edit this list through the gateway, which writes it back to this file (other keys and comments are kept); with `trust_header` on, only the file can change it:

```toml
[llm]
default_model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # optional

[[llm.models]]
id = "anthropic:claude-sonnet-4-6"
label = "Sonnet 4.6"            # optional, shown in the dashboard

[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
max_output_tokens = 32000       # optional cap on max_tokens for this model
```

## Prices and thinking

A model's `price` gives what its tokens cost, in US dollars per million tokens, for the usage page: `price = { input = 3.0, output = 15.0, cache_read = 0.3, cache_write = 3.75 }` (cache reads and writes cost what input does when left out). The dashboard's models page sets, changes and clears it too (with `trust_header` on, only the file can). Nothing is fetched: a model without one is shown in tokens only. Costs are worked out with the prices set when the page is looked at, so a changed price changes past costs too. Budgets stay in tokens.

A model is asked to think only when its entry says how, since providers and models take it differently and no list of them is kept: `thinking = { style = "toggle" }` is on or off; `style = "effort"` takes `levels` (`["low", "medium", "high"]`, as the model names them); `style = "budget"` takes `budgets`, numbers of tokens (not for `openai:` models, nor those of an endpoint of the OpenAI API). `default` is a chat's choice when it made none (off without one), and `mandatory = true` leaves off out for a model that always thinks. The gateway asks for it as each API takes it: Anthropic adaptive thinking, with `output_config.effort` for a level (current Claude models take `effort` levels such as `low`, `medium`, `high`, `xhigh`, `max`; a `budget` style is only for Haiku 4.5 and older models, which current ones refuse), shown summarized and without temperature; OpenAI-compatible `reasoning_effort`; OpenRouter `reasoning`; Gemini `thinkingConfig`. Within a reply, the reasoning goes back with each tool call, as Anthropic and DeepSeek want it; the reasoning a model returns is shown folded in the web chat. Off sends nothing to Anthropic and OpenAI-compatible endpoints, so a model that thinks by default keeps doing so: give such a model `mandatory = true` and its lowest levels (`low`, or `minimal`/`none` where its API takes them); likewise for Gemini models that cannot stop thinking (2.5 Pro, 3 Pro), where off is `thinkingBudget = 0`. Set it with `lanting model thinking <id> effort:low,medium,high --default medium` (or `toggle`, `budget:2048,8192`, `none`) or on the models page, and try it with `lanting model check <id>` or the page's check button, which sends the model a very short question (on the caller's credentials, at most 4096 tokens) and says whether it answered with reasoning, without, or was refused; with `trust_header` on, only listed models are checked, as listed. The web chat's composer picks the model and the thinking of one chat (`/think` in a chat too, for the agent's owner or an account's admins); the thinking menu is greyed out for a model without `thinking`, and a choice the chat's model does not take falls back to its default. Titles, summaries and memory curation are asked not to think.

```toml
[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium" }

[[llm.models]]
id = "anthropic:claude-sonnet-5-5"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium", mandatory = true }
```

## Pictures, videos and documents

Pictures sent in a chat (PNG, JPEG, GIF, WebP or HEIC in the agent's inbox) are shown to the model of the turn according to its `vision`. A picture over 3.75 MB or 8000 pixels on a side, or a HEIC photo, is shown as a copy the gateway makes when it arrives: at most 2048 pixels on a side, turned as the photo says, in sRGB, a JPEG (a PNG when it is transparent), kept next to the original as `.<file>.shown`. The original stays in the inbox for the agent's tools. When no copy can be made (a broken file, over 67 million pixels, HEIC that is not HEVC-coded, AVIF), the model gets a line saying the image is not shown. With `vision = true` they are always shown, and with `vision = false` never: the model gets a line saying it cannot see the image, and the agent tells the person so. Left unset, they are tried. When a provider refuses a request that shows images outright (a 4xx other than an authentication, payment or rate refusal), the request is sent once more with a note in place of each image; if that is refused too, the agent gets the first refusal. When the second try goes through and the refusal said the model takes no images (as OpenRouter answers 404 "No endpoints found that support image input", or OpenAI "image_url is only supported by certain models"), that model gets the note at once from then on, until its entry changes or the gateway restarts, and the gateway logs a warning suggesting `vision = false`. A refusal for any other reason (a broken image, a context too long) is not remembered. Set it with `lanting model add <id> --vision` or `--no-vision`, or on the models page.

Videos sent in a chat (MP4, MOV, WebM or MPEG, by extension or else by their first bytes) go to the model of the turn with the message when it takes video: with `video = true` always, with `video = false` never, and left unset as OpenRouter lists the model (its `input_modalities`, from OpenRouter's model list, read once a day when a turn first carries a video; a routing variant such as `:nitro` counts as its model), or, on Gemini's own API, for a Gemini model. Only OpenRouter and Gemini models are sent videos. A video goes only with the requests of the turn it was sent in, as every request of a turn carries the whole conversation again; later turns get a line saying a video was sent there, so a video and a question about it sent as two messages give the question's turn that line. A model that does not take video gets a line too, and so does a video of another kind (the line says to convert it first) or one past the room of a request. Each line says that `watch_video` can answer questions about the video when the agent has that tool. A request's videos together take at most `[attachments] video_bytes` (20 MB by default), and its videos and images together at most 30 MB of base64 (22.5 MB of files), 18 MB on Gemini's own API (13.5 MB of files), which takes 20 MB of inline data a request: the turn's videos are read first, then images, the newest first, in what room is left. A video's tokens are counted, for budgets and to fit the chat to the model's window, by how long it runs as its MP4, MOV or WebM header says (the longest of its movie's and tracks' headers; 110 tokens a second, where Gemini counts about 92), or, when it does not say, by its size (a token for 100 bytes of its base64, at most 100,000). Each request of the turn reads and encodes the video again. A request that sent a video and is refused outright goes once more with the line in its place; when the refusal said the model takes no video (as OpenRouter answers "No endpoints found that support video input"), that model is sent the line at once for an hour. Through OpenRouter, a request carrying a video to a Gemini model asks for Google AI Studio first (falling back to the others): its prompt cache takes the turn's repeats of the video, at about a tenth of the price, where Vertex took none when measured. Set it with `lanting model add <id> --video` or `--no-video`, or on the models page.

Documents sent in a chat (PDF, Word `.docx`, spreadsheets `.xlsx`, `.xlsm`, `.xls` and `.ods`, presentations `.pptx`, `.pptm` and `.ppsx`) have their text kept next to them as `<file>.txt`, which the agent gets with the message. A presentation's text goes slide by slide, in the order the slides are shown: each slide's number and title (and whether it is hidden), its text boxes and bullets, tables and image descriptions, then its speaker notes; dates, footers and slide numbers are left out. A PDF's text is read page by page. Its pages with little or no text that can be read (fewer than 32 characters other than spaces: a scanned page, a page of pictures, or text in fonts the text reader cannot map) are drawn as images, up to 20 of them, at most 1600 pixels on a side, and kept next to it as `.<file>.page-<n>.jpg` by their page number; a page that draws nearly all white (a blank back, a divider: fewer than 5 inked pixels in 10,000) is kept as no image and not counted among them, and the agent's line says how many such pages there are. The agent's line names each image, for it to look at with `view_image` (with a model that has `vision`), and says how many of its pages have little text: as likely scanned when none of its pages has text. The text that was read is kept as for any PDF. The pages are drawn in another converter child (see [Reading web pages](configuration.md#reading-web-pages)), only for a PDF that has such pages, by [hayro](https://github.com/LaurenzV/hayro), a PDF renderer in Rust: each page is passed on as it is made, so the pages made before the child ran out of time (it starts no page after 10 seconds, or that would pass 24 MB of images) are kept, and only the pages asked for are taken from it. When pages could not be drawn, the agent is told so. A PDF whose text cannot be read is drawn from its first page. A document that cannot be read at all is told to the agent as encrypted, as damaged (its reader failed on it), or as too large to read or too slow (a limit stopped the reader). The agent's own files are not converted: `file_read` reads text files only.

## Older configs and output limits

On the first start after an upgrade from a gateway without the list, agent and policy model names are rewritten to `provider:model` with the provider older gateways inferred from the name, and if `config.toml` has no `[llm] models` yet, the models existing agents use are added to it (led by `anthropic:claude-opus-4-6`, the model older gateways gave agents without one, if there are such agents). A new install, or an upgraded one without agents, starts with an empty list: add a model with `lanting model add` before the first chat.

`max_tokens` on every LLM call is capped by `[llm] max_tokens_ceiling` (default 128000, the largest output limit of a known model; applied on `lanting gateway restart`), whatever agents ask for. A running call holds a reservation of up to that many output tokens against the caps it is billed to, so with small caps on a shared credential, lower it to keep one user's large `max_tokens` from tying up everyone else's remaining budget:

```toml
[llm]
max_tokens_ceiling = 16000   # 0 is rejected
```

## Other endpoints

To send a provider's calls to another endpoint that speaks the same API (an internal LLM gateway, or a mock in tests), set its base URL under `[llm.base_url]`. The provider's credentials are sent there as well, so use `https` for anything not on the gateway host. Only the operator's config can set it, not agents or API users, and it applies on `lanting gateway restart`. The keys and their defaults are `anthropic` (`https://api.anthropic.com`), `openai` (`https://api.openai.com/v1`), `openrouter` (`https://openrouter.ai/api/v1`) and `gemini` (`https://generativelanguage.googleapis.com/v1beta`):

```toml
[llm.base_url]
anthropic = "https://llm-gateway.internal.example"
```

## Local models

A local model server (Ollama, llama.cpp's server, vLLM, LM Studio) or any other server of the OpenAI or Anthropic API is added under `[llm.endpoints]` with a name of its own, which its models then use as their provider (`ollama:qwen3`, in `[[llm.models]]`, `lanting model add`, the models page and agent configs), leaving the built-in providers as they are. `api` is `openai` (Chat Completions at `<base_url>/chat/completions`, sent `max_tokens`, with thinking as `reasoning_effort`, so by effort or on/off) or `anthropic` (Messages at `<base_url>/v1/messages`); `claude-cli`, below, runs Claude Code instead. Its key, if it wants one, is stored as `llm:<name>` (`lanting credential add llm:ollama <key>`, or the endpoint in the credentials page's list), and only that name is looked up, not the bare one; without one of the caller's, calls go to it without a key, and still count against the agent's budget and on the usage page. A name is a lowercase letter, then up to 31 lowercase letters, digits, `-` or `_`, and not a built-in provider's. `base_url` is an http(s) URL: plain `http` only to the gateway host or your own network, as prompts, replies and any key cross it unencrypted (the gateway logs a warning for plain `http` to another host). Endpoints are the operator's config only, and apply on `lanting gateway restart`: until then a model list that names an endpoint added, removed or changed since the start is not reloaded (the gateway logs why), and the models page and `lanting model` do not save one the running gateway could not call, or that config.toml could not be started with:

```toml
[llm.endpoints.ollama]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"

[llm.endpoints.lan-vllm]
api = "openai"
base_url = "http://192.168.1.20:8000/v1"

[[llm.models]]
id = "ollama:qwen3:8b"
context_window = 32768          # what the server was started with
```

## Claude Code

**Claude Code as a model.** An endpoint of `api = "claude-cli"` answers with the `claude` command (Claude Code), signed in with the plan of whoever ran `claude /login` on the gateway's host as the user the gateway runs as (root for the reference unit: `sudo claude`, then `/login`). It takes `command` instead of `base_url`: a name on `PATH` (`claude` when unset) or an absolute path. The gateway's `PATH` under systemd does not hold `~/.local/bin`, where Claude Code's installer puts it, so give that path (`/root/.local/bin/claude`); one installed with npm also needs `node` on that `PATH`. Lanting only runs the command: whether a plan allows its use by an agent, for every conversation the agent has, is for the one who signed in to judge, under [Anthropic's terms for Claude Code](https://code.claude.com/docs/en/legal-and-compliance). The model is the part after the endpoint's name: an alias (`sonnet`, `opus`, `haiku`) or a model's full name (letters, digits, `.`, `_`, `-`, `[`, `]`). Thinking is set by effort only (`thinking = { style = "effort", levels = ["low", "medium", "high"] }`, levels `claude --effort` takes); the level a chat picks is passed as `--effort`, and off sends none, which does not stop a current model from thinking. Claude Code does not provide the model's reasoning, so none is shown in chats or by a check (on the models page or `lanting model check`).

Each call runs `claude -p` in a directory of its own under the gateway user's cache (`~/.cache/lanting/claude-runs`, `0700`, removed after it; one left by a gateway stopped meanwhile is removed at the next call):
- as a model only: none of Claude Code's own tools, MCP servers, skills, slash commands or memory, no `CLAUDE.md` of any directory, and none of the user's or a project's settings (`--setting-sources local`), with the agent's prompt in place of Claude Code's;
- with no environment but what the command needs (`HOME`, `PATH`, the locale, proxies and CA files, `CLAUDE_CONFIG_DIR`), the agent's output limit as `CLAUDE_CODE_MAX_OUTPUT_TOKENS`, and its own updates off: never `LANTING_AGE_KEY`, nor `ANTHROPIC_API_KEY` or another key, which would take the place of the sign-in;
- text only: the agent's tools are described in the system prompt and the conversation so far is sent as one message, each turn between tags that end in a random word, so a page or a tool's output the agent read cannot pass for a turn of its own; the calls the model writes come back as tool calls, run by the agent as any other model's are, and are not shown while they are written. Images, audio and other files are not sent (the model is told one is not shown, and images are not read for it), so a `claude-cli` model is not offered for transcription or video.

At most 4 runs go at once on the gateway, as they share one plan's limits, and one may take 15 minutes; one that gave its answer and does not end is stopped. A run that hits a limit of the plan is a rate limit, said as the command said it, and no run of that command for that model is started until the time it resets (another model is tried, as a limit may be one model's): the model's `fallback`, if its entry lists one, answers meanwhile. A sign-in that is missing or expired is said so, with the command that signs in again; a prompt longer than the model takes is said as one, so the chat is shortened. Usage is recorded in tokens as for any model; set no `price` for it, as a plan is not billed by the token, and give the `context_window` the model has under the plan (Claude Code reported 1,000,000 tokens for Sonnet 5.5 on a Max plan); a smaller one only shortens chats sooner.

```toml
[llm.endpoints.claude]
api = "claude-cli"
command = "/root/.local/bin/claude"

[[llm.models]]
id = "claude:sonnet"
context_window = 200000          # or what the plan gives
thinking = { style = "effort", levels = ["low", "medium", "high"] }
```
