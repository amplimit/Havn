# Configuration

**English** | [简体中文](../zh/configuration.md)

Gateway config lives at `~/.config/lanting/config.toml`:

```toml
listen = "127.0.0.1:8080"
db_path = "~/.local/share/lanting/lanting.db"
```

Memory, skills and past chats are searched by keyword. `[embedding]`, which earlier releases read for vector search, is ignored since v0.3.3: a config that still has it starts, with a warning, and the section can be removed.

Config edits are picked up live: `allowed_origins`, `[llm] default_model`, `[[llm.models]]` and `[channels]` apply in place, while every other change (`listen`, `db_path`, paths, `[[bindings]]`, ...) is logged as needing a `lanting gateway restart` to apply — the gateway never restarts itself. Of `[channels]`, who may reach a bot (`dm_policy`, `allow_from`, `group_policy`, `allow_groups`, `admins`, `bot_username`) applies to its next message; adding or dropping an account, or changing its `adapter_token_ref`, is logged as needing a restart, as an adapter's session was let in by its token (a changed account's policies still apply at once). `[workspace] browse`, `[tasks] enabled`, `[channel_texts]`, `[transcription]`, `[video]` and `[attachments]` apply in place too. Per-agent resource limits come from the agent's role policy, not a global config block.

## Web search

Agents get a `web_search` tool that the gateway runs for them, so it works for agents without network egress and the search key never enters the sandbox. The tool returns titles, URLs, excerpts and publication dates, and agents are told to cite the URLs as plain links. With the default `provider = "auto"`, each agent owner's searches use the first of these they have a key for:

1. a Brave, Tavily or Exa key, added as a credential under `search:brave`, `search:tavily` or `search:exa` (`lanting credential add search:brave <key>`);
2. their OpenRouter LLM key, through OpenRouter's Exa-backed web search (about $0.007 per search on OpenRouter credits), when an `openrouter:` model is listed. The search runs through `[search] openrouter_model`, else the default model if it is an OpenRouter one, else the first listed OpenRouter model;
3. a SearXNG instance at `searxng_url`, which needs no key (enable its `json` format).

If a backend fails (quota, outage, rejected key), the next one is tried. Without any of them the tool is not offered; `lanting doctor` and `GET /search` show which backend is used. Each search is recorded in the audit log as `web.search` with its query, and a user's agents may run `per_user_per_minute` searches per minute together. The policy permission `can_search_web` (on by default) removes the tool. Applies on `lanting gateway restart`:

```toml
[search]
provider = "auto"            # or off, brave, tavily, exa, openrouter, searxng
searxng_url = "http://127.0.0.1:8888"
max_results = 5              # 1 to 10; the agent can ask for a number
per_user_per_minute = 20     # 0 lifts the limit

[search.base_url]            # optional: brave, tavily, exa
brave = "https://search-proxy.internal.example"
```

<a id="reading-web-pages"></a>
## Reading web pages

Agents also get a `web_fetch` tool that the gateway runs for them: the agent gives a URL and what it wants to know, the gateway reads the page and answers from it with a model call, and the agent gets the answer rather than the page. It works for agents without network egress, and a long page costs the agent's context only the answer.

- The gateway upgrades `http` to `https`, refuses URLs with a user name or password, and connects only to public addresses (checked after DNS resolution and on every redirect, with the same ranges as the agent firewall plus the gateway host's own addresses). It follows redirects on the same host; a redirect to another host is returned to the agent, which can read it with another call.
- HTML is converted to Markdown with links made absolute, PDFs to text, Word documents, spreadsheets and presentations (with their speaker notes) to Markdown as when they are sent in a chat, and text and JSON are read as they are; a PDF without a text layer (a scan) is answered as one, since `web_fetch` reads text only; legacy charsets such as GBK are decoded. Pages are read up to 10 MB, and the answer covers 100,000 characters of the page at a time; the result tells the agent the offset to read further. Converted pages are cached for 15 minutes, per agent.
- Pages are parsed in a child of the gateway binary, started before its async runtime, with no network (its own network namespace), no new privileges, 1 GB of address space, 20 s of CPU time and no file writes, and killed after 30 s; under a root gateway it runs as `nobody`. A gateway running as another user needs unprivileged user namespaces for the child, and `web_fetch` fails without them; the gateway checks this at start and logs a warning. The child can still read files its user may read, so keep the gateway's files private. The page URL goes to it on stdin, not in its arguments. A page that crashes or stalls the parser fails that call only. Converted text is kept up to 8 MB per page, and the 15-minute cache holds at most 128 MB.
- The answer comes from `[fetch] model` when the agent's `allowed_models` allow it and its owner has a credential for that provider, else from the agent's own model, and is billed like the agent's own calls: to the agent owner's credentials and the agent's token budget. The whole call is limited to 75 s.
- An agent can read only URLs the gateway saw arrive from outside its model: in messages users sent it (WebChat and channels), in `web_search` results, as links on pages it read that way, or as a redirect target, for 24 hours since the gateway started. Its model's own text and other tools' output (a shell command, a file, an MCP server) never add one, so the model cannot put data from the agent into a URL of its choosing. Domains on the policy's `network_policy.allowed_domains` (a domain matches its subdomains) can be read without that, with any path and query; links and redirects on pages read only because their domain is allowed are not recorded, since such a page may echo what the model put in the URL. `blocked_domains` are never read. A refused URL is not echoed back.
- Each call that passes the policy and rate checks is recorded in the audit log as `web.fetch` with the URL, and a user's agents may read `per_user_per_minute` pages per minute together. The policy permission `can_fetch_web` (on by default) removes the tool; upgrading turns it off for roles and agent overrides that had turned off `can_search_web` or `can_access_network`. Applies on `lanting gateway restart`:

```toml
[fetch]
model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # optional, one of [[llm.models]]
per_user_per_minute = 30     # 0 lifts the limit
```

Allowed and blocked domains are set at several levels and only add up: an agent gets every level's entries, and a blocked domain wins over an allowed one.

- The operator blocks domains for every agent with `[network] blocked_domains = ["example.com"]` (applies on restart).
- Team admins set `network_policy.allowed_domains` and `blocked_domains` in a role's policy; they apply to the members' agents. A member in several roles gets the blocked domains of all of them.
- Each user keeps lists for all their own agents (`GET` and `PUT /me/domains`, or the agent settings page), and each agent has its own (`PATCH /agents/{id}/web` with `allowed_domains` and `blocked_domains`). Neither can remove an entry set above it.

An entry is a domain such as `example.com` (covering its subdomains) or `*.example.com`, in ASCII (punycode for international names), with at least one dot; a list holds at most 500. Lists apply to `web_fetch` at once: the gateway resolves them on every call. If a user's own lists cannot be read, that user's agents cannot use `web_fetch` until they can.
