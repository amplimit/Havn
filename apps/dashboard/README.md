# lanting dashboard

Next.js dashboard for the lanting gateway. Includes:

- **agent list** (`/`) — start / stop / delete with live status pills
- **agent creation** (`/agents/new`) — name + model picker
- **chat view** (`/agent?id=`) — WebSocket connection to `/ws/chat/:agent_id`
- **credentials** (`/credentials`) — provider keys with optional `max_tokens_per_day` cap

## Design

Visual system follows `../../DESIGN.md` (Stripe-inspired). Because the
proprietary `sohne-var` font is unavailable, we substitute Inter Variable with
Inter's `ss01` stylistic set toggled on — the closest open match for
"geometric, modern letterforms at light weights." All other tokens (colors,
shadows, radii, spacing) are reproduced verbatim.

## Words

Every word the dashboard shows is in `messages/en/<page>.ts` and
`messages/zh/<page>.ts`, read with use-intl's `useTranslations("<page>")`
(`components/Sidebar.tsx` shows how). `npm run type-check` fails when a page
uses a key the English lacks or leaves out an argument, when the Chinese lacks
a key or has one more, or when it takes other `{arguments}` or `<tags>` than
the English. A literal with `<`, `{` or `}` (`secret:<name>`) goes in as an
argument, not in the message.

## Release

`npm run build` exports static pages to `out/`. Build it before the
gateway: `lanting-gateway` embeds `out/` and serves it on `dashboard_listen`
with the API under `/api` and the web chat under `/ws` (see the
[dashboard docs](../../docs/en/dashboard.md#dashboard)). The release workflow and
install.sh do both. Pages that show one agent or team take its id from the
address (`/agent/settings?id=<agent-id>`), since a static page cannot.

## Dev

```bash
cd apps/dashboard
npm install                       # one-time
npm run dev                       # http://localhost:3000
```

`npm run dev` runs `server.mjs`: `next dev` with hot reload, proxying
`/api/*` (REST) and `/ws/*` (WebChat WebSocket) to a running gateway, so the
browser only talks to the dashboard's origin. Give the gateway
`dashboard_listen = ""`, or another port, so the two do not both want 3000.
Settings, read at startup:

| Variable | Default | Meaning |
|---|---|---|
| `PORT` | `3000` | Dashboard port |
| `LANTING_DASHBOARD_HOST` | `127.0.0.1` | Listen address |
| `LANTING_GATEWAY_URL` | `http://127.0.0.1:8080` | Gateway address (http only) |
| `LANTING_DASHBOARD_TRUSTED_PROXIES` | empty | Comma-separated peer addresses allowed to set the identity header |
| `LANTING_DASHBOARD_IDENTITY_HEADER` | unset | Optional check: refuse to start unless the gateway's `trust_header.header` has this name |

The proxy presents WebSocket upgrades to the gateway with
`Origin: http://127.0.0.1:<PORT>`. The default port is in the gateway's
default `allowed_origins`; if you change `PORT`, add
`http://127.0.0.1:<PORT>` to `allowed_origins` in the gateway config.

## The development server behind a proxy

The development server has no login of its own either: anyone who can
reach it acts as the single-user operator, or as whatever identity header
they are allowed to send. Keep it on `127.0.0.1`. To try it multi-user:

- **An authenticating reverse proxy** on the same host. The
  proxy logs the user in and sets the identity header (the gateway's
  `trust_header.header`, for example `X-Forwarded-User`) to the user's
  external id (`lanting user add --external-id`) or lanting user id on every
  request it forwards, replacing any value the client sent, including on
  routes it does not authenticate. Set `LANTING_DASHBOARD_TRUSTED_PROXIES`
  to the exact address the proxy connects from (for example `127.0.0.1`;
  no ranges or host names). The dashboard learns the header name from the
  gateway (`GET /auth/info`) at startup and every 10 seconds, forwards it
  only from those addresses, and drops other common identity headers
  (`X-User-ID`, `Remote-User`, `X-Forwarded-Email`, ..., and every name
  the gateway reported before) from every peer. Each forwarded request
  names the header it was filtered for in `X-Lanting-Identity-Header`; the
  gateway refuses it if that is not its own.
  While the gateway has not reported the name, `/api` and `/ws` get 503.
  See the [accounts docs](../../docs/en/accounts.md#multi-user-mode-behind-an-sso-proxy)
  for proxy recipes.
  Trusting `127.0.0.1` trusts every process on the host, including other
  OS users and agents run with `LANTING_SPAWNER=subprocess`.

Setting `LANTING_DASHBOARD_HOST=0.0.0.0` exposes the dashboard without
authentication to every network the host is on, including the per-agent
interfaces that sandboxed agents with network access can reach. Do that
only behind a firewall that admits nothing but the proxy.
