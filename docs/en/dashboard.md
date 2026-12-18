# Dashboard

**English** | [简体中文](../zh/dashboard.md)

The gateway serves the dashboard of its own release, with nothing else to
install or start: open `http://localhost:3000`, create an agent, and start
chatting. It is served on `dashboard_listen` in config.toml
(`"127.0.0.1:3000"` by default, `""` for none), with the management API under
`/api` and the web chat under `/ws` on the same origin.

It asks for no login until you turn it on: whoever can open it can do
everything. Without `trust_header` it answers only requests
addressed to `localhost`, `127.0.0.1` or `[::1]` (or to an origin listed in
`allowed_origins`), so a web page whose host name leads to 127.0.0.1 cannot
use it; the management API on `listen` checks the same. From another machine use an SSH tunnel
(`ssh -L 3000:127.0.0.1:3000 <server>`), or put a proxy in front and let
people sign in, [with accounts of Lanting's own](accounts.md#accounts) or
[with your single sign-on](accounts.md#multi-user-mode-behind-an-sso-proxy).

It is in English or 中文, as each user chooses at the foot of the sidebar,
kept with the user on the gateway (`PUT /me/language` with
`{"language": "zh"}`, `null` for the browser's) so it follows them to
another browser; until they choose, the browser's language decides. What the
gateway answers itself (an error, a refusal) stays as it says it. The
dashboard's language is apart from an agent's (`config.language`, see
[Language](chats.md#language)), which sets what Lanting writes for the agent.

Below the language, each user chooses the theme the same way: light, dark,
or as the system (`PUT /me/theme` with `{"theme": "dark"}`, `null` for the
system's), and until they choose, the system's decides.

A gateway built from source embeds the dashboard when it is built first
(`npm ci && npm run build` in `apps/dashboard`, with Node.js 22.13+;
install.sh does this when it finds npm); without it, the port says how. See
[apps/dashboard/README.md](../../apps/dashboard/README.md) for the development
server (`npm run dev`).

## Usage

The dashboard's **usage** page (`GET /usage?days=30`) shows what the caller's model calls used, for 7 days to a year: calls and tokens, and their cost in US dollars for the models whose `[[llm.models]]` entry has a `price` (see Configuration), in all and by day, agent and model. Days are whole UTC days. Each call is counted under the model asked for, as `[[llm.models]]` names it, and input tokens read from and written to a provider's prompt cache are priced apart; both are recorded from v0.2.9, so calls from before are counted under the name the provider answered with (often not a configured one, so unpriced) and their cache tokens at the input price. A call still running, or whose provider reported no usage, counts at what was reserved for it, its most, and the page says how many there are. Searches through a search backend (Brave, Tavily, Exa) are counted apart, not as model calls. Usage on a credential is kept when it is deleted, counted as made without one. Without `trust_header`, the gateway's operator (its first user, made when it first starts: you, on a single-user gateway; see [Accounts](accounts.md#accounts)) can look at any user's, or everyone's (`?user=<id>` or `?user=all`), with a total by user; with `trust_header`, everyone sees only their own. A team's admins keep the team's usage page.

## Metrics

Set `metrics_listen` in config.toml (for example `"127.0.0.1:9464"`; empty, the default, serves none) for the gateway to serve Prometheus metrics at `/metrics` there, in the text format, with no login: keep it on loopback or a network only your Prometheus reaches (the gateway warns when it is not loopback, but serves it, unlike `listen`). It must be a port of its own, and applies on `lanting gateway restart`; if the port is taken, the gateway says so and runs without metrics. The counters start at zero when the gateway starts:

- `lanting_build_info{version}`, `lanting_uptime_seconds`;
- `lanting_agents_connected` and `lanting_channel_adapters_connected`, now;
- `lanting_llm_calls_total{provider, model, outcome}`, the LLM calls made for agents, each call to a provider counted once whatever credentials it tried (a request the gateway sends again, shortened, counts again; so does each model `web_fetch` tries). Web search through OpenRouter is not counted here, and the gateway's own calls, such as checking a model, are not counted. `outcome` is `ok`, `no_credential`, `unavailable`, `upstream_error`, `transport_error`, `budget_exhausted` or `other_error`;
- `lanting_llm_tokens_total{provider, model, direction}`, the input (cache reads and writes included) and output tokens of the calls that answered;
- `lanting_channel_messages_total{channel, direction}`, the messages adapters passed in (all of them, those turned away too) and the replies written to adapters (each part of a reply sent in parts counts; one written again after an adapter reconnects counts once);
- `lanting_cron_runs_total{outcome}`, the runs of scheduled tasks: `success`, `failure` (also one that could not be sent to its agent, or whose output could not be kept), or `skipped` by their wake check.

A counter keeps at most 1000 models per provider, and 1000 channels; past that, a new one is counted as `__other__`.

## Browsing an agent's workspace

An agent's owner can browse the files in its workspace from the dashboard (the agent's **workspace** page): folders, text and images shown in place, any file downloaded. It is read-only, and off unless the gateway allows it:

```toml
[workspace]
browse = true   # default false
```

The dashboard's **settings** page turns it on or off and writes it to config.toml (with `trust_header` on, only the file can); it applies at once. With it on, every agent's page is there unless its owner turns it off on the agent's settings page (`PUT /agents/{id}/workspace/access`); with it off, no agent's is, and an agent's settings cannot turn it on. Only the owner can browse, and not from another site's page. Links in the workspace are listed with where they point and never followed; the agent's database and `.lanting` are never listed or sent (by name: a copy the agent makes elsewhere is shown like any file, as the agent can read them anyway); files over 50 MB are not sent; images are shown in place and everything else is sent as a download. Changes are audited as `workspace.browse.changed` and `agent.workspace_browse.changed`.
