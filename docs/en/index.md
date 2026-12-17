# Overview

**English** | [简体中文](../zh/index.md)

Open infrastructure for running autonomous AI agents. Single binary, single SQLite file, Linux-native process isolation.

Lanting is a self-hosted server that runs a gateway and per-user agents. Identity, network exposure, encryption keys, and external chat-platform integrations come from the operator's own stack. Lanting focuses on what nobody else does well: kernel-level agent isolation, typed memory, skill curation, credential proxying, and a usable single-binary deployment.

<a id="key-features"></a>
## Key Features

- **Linux-native process isolation** — namespace + Landlock LSM + seccomp-bpf + cgroup v2 per agent. No Docker daemon, no per-user VMs, near-zero overhead.
- **Single gateway, many agents** — one process handles message routing, channel adapters, credential resolution, LLM proxy, and per-agent lifecycle.
- **Gateway-proxied LLM calls** — agent processes never see API keys.
- **Typed memory with audit trail** — facts categorized by kind (identity / preference / project / event), each private or public, aged by recall freshness, with a supersedes chain for full history.
- **Skill curation** — agents create skills from successful workflows; an idle-triggered curator consolidates and ages the library.
- **Channel adapter protocol** — stable HTTP + WebSocket API for external adapter daemons (Telegram, Lark, Discord, ...) without any platform-specific code in core.
- **Policy-as-data** — roles, quotas, and constraints are JSON, enforced at registry build time and every tool dispatch.
- **Single binary, single directory** — one `lanting` CLI, one SQLite gateway DB, one SQLite per agent. No Postgres, no Redis.

## Architecture

```
                    Reverse proxy (operator's auth stack)
                                  │
                                  ▼
┌──────────────────────────────────────────────────────────┐
│                        Gateway                           │
│  Channel Adapters · Message Router · LLM Proxy           │
│  Credential Resolver · Cron Scheduler · Config Reload    │
│  Agent Spawner (namespace + Landlock + seccomp + cgroup)  │
└────────────────────────┬─────────────────────────────────┘
                         │ Unix socket
          ┌──────────────┼──────────────┐
          ▼              ▼              ▼
     ┌─────────┐   ┌─────────┐   ┌─────────┐
     │ Agent 1 │   │ Agent 2 │   │ Agent 3 │
     │ PID ns  │   │ PID ns  │   │ PID ns  │
     │ LLM loop│   │ LLM loop│   │ LLM loop│
     │ Tools   │   │ Tools   │   │ Tools   │
     │ Memory  │   │ Memory  │   │ Memory  │
     └─────────┘   └─────────┘   └─────────┘
```

## Project Structure

```
crates/
  lanting-core/       Shared types — IDs, messages, policy, errors
  lanting-proto/      Wire protocol (agent↔gateway + channel adapter)
  lanting-db/         SQLite pool, migrations, repositories
  lanting-gateway/    Gateway server — routing, auth, LLM proxy, cron
  lanting-runtime/    Agent runtime — LLM loop, tools, memory, curator
  lanting-spawner/    Agent spawner — namespaces, cgroups, Landlock, seccomp
  lanting-init/       PID-1 shim for agent namespace setup
  lanting-cli/        CLI — setup, agent/credential/user/team management
apps/
  dashboard/       Next.js dashboard + WebChat
```

## Design Philosophy

Lanting is **infrastructure, not SaaS**. The test: does it require kernel primitives, the LLM proxy, or the per-agent SQLite? If yes, Lanting does it. If no, the operator wires it up.

| Concern | Where it lives |
|---------|----------------|
| User authentication | Operator's reverse proxy (Authelia, Keycloak, Cloudflare Access, Tailscale, …), or Lanting's own [accounts](accounts.md#accounts) where there is none |
| TLS termination | Reverse proxy |
| Outbound delivery to Slack/Telegram | External channel adapter daemons |
| Cost in USD | The usage page, computed from the price configured for each model; invoicing is outside Lanting |
| Skill sharing | GitHub / git clone |

## Target Deployment

- **One person** — a small VPS, gateway and agents together, managed with the CLI or the dashboard.
- **A team or an organisation** — a single server for all users, with single sign-on or built-in accounts, a hierarchy of teams with team leads, and roles, model keys and budgets per team. Server capacity depends on the number of agents in use: an agent keeps running after its first use, within the memory, CPU and process limits of its role. See [Deploying Lanting at a company](deploy.md).
- **Several customers per server** — one unprivileged LXD container per customer, each with its own gateway; see [Several customers on one server](multi-tenant.md)
- **Not supported** — a gateway runs on a single server with a single SQLite database; clustering and failover across servers are not available. Where one server is insufficient, departments or customers can each be given a separate server.
