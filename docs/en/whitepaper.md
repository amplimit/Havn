# Security whitepaper

**English** | [简体中文](../zh/whitepaper.md)

For whoever decides whether Lanting may hold a company's data. It says what Lanting does today, not what is planned, and where it stops. The details are on [Security model](security.md) and the pages it links to.

## What Lanting is

Lanting runs AI agents for the people of a company on a server of the company's own. Each person has agents of their own, which they talk to on a web dashboard or in a chat app, and which can use tools: run commands in a sandbox, read and write files in their workspace, search the web, use MCP servers. One process, the gateway, holds the database, the model keys and the people's accounts, and starts each agent as an isolated process on the same machine.

## Where the data is, and what leaves the server

Everything Lanting keeps is on the server: the gateway's database (accounts, teams, policies, encrypted keys, the audit log), one database per agent (its chats and memory), and each agent's workspace of files. Lanting sends nothing to its makers and has no telemetry.

What leaves the server, as far as you allow it:

- **Model calls** go to the provider you configure, with the conversation they need; so do pictures to make and voice to transcribe, to the providers set for them. With a model server in your own network, none of it leaves. See [Models](models.md).
- **Web search queries** go to the search backend, and **pages an agent reads** are fetched from their sites, with Lanting and its version in the `User-Agent`. Both can be turned off per role (`can_search_web`, `can_fetch_web`).
- **An agent's own network access** is off, limited to domains you allow, or open to the public internet, per agent and within its role.
- **Remote MCP servers** an agent is given: the agent reaches them through its own network, and the gateway itself makes their OAuth requests. **Skills installed from an address** are downloaded by the gateway.
- **Chat apps** (Telegram, Lark, Discord) carry the messages of the people who use them, through an adapter you run.
- **Releases**: once a day the gateway asks GitHub whether a newer one is out (`update_check = false` turns it off), and `lanting update` downloads it.

## Who can get in

- **Sign-in is off until you turn it on.** Then the dashboard answers only on the server itself and to the origins you list, and whoever can open it can do everything. Turned on, everyone signs in, either with accounts of Lanting's own or through your single sign-on behind a proxy; never both. Accounts have passwords of at least 12 characters, kept as Argon2id hashes; nobody signs up by themselves, nobody sees or sets another's password, and repeated wrong passwords slow down. With single sign-on, Lanting takes the user from a header only from the proxy addresses you list. See [Accounts and multi-user mode](accounts.md).
- **The network.** Without single sign-on the gateway listens on loopback only; with it, it may listen beyond, behind your proxy. The dashboard is reached through a reverse proxy with a certificate. Webhooks (`/hooks/<id>`) take only requests that carry each webhook's own secret, as a token or a signature. Browser connections are checked against an allowlist of origins.
- **The server.** The gateway's API on the server asks for no login and acts as the operator, so anyone who can run commands on the server, not only root, can do everything through the gateway, and root can read the databases directly. Give shell access to the server only to those you would give all of Lanting's data.

## Who sees what

- **Each person's agents are their own.** Their chats, memory, files and secrets are read and changed through the agent's owner only; no page of the dashboard shows them to the operator or to team admins, and the values of secrets and keys are never shown to anyone.
- **The operator and team admins are people to trust.** With accounts, the operator can make anyone a sign-in link and use it: they then see everything that person sees (the person is signed out, and the audit log has it). Team admins set their team's role policies, among them hooks that make tool calls wait for approval and MCP servers that run inside members' agents, and read the team's audit log, which shows what such calls were given (below).
- **Roles decide what agents may do**: which tools, network, models, and how many tokens a day. An agent's own settings can only narrow its owner's role, except that they can allow more domains; with accounts, the operator's own agents are not held to a role. See [Policy](policy.md).
- **Someone else talking to an agent** (in a group, through a bot) gets only what its owner allows: tools that read the owner's files or memory ask the owner first, every time or as the owner set it. Facts about the owner are private unless the owner makes them public. See [Chats](chats.md#tools-in-other-peoples-conversations) and [Memory](memory.md).
- **People asking each other through their agents**: the person asked sees the answer their agent prepared and decides whether it goes, unless they chose to answer that person at once. An agent asking on for its owner waits for the owner to send each question. Only people who share a team, or whom the operator connects, can reach each other; team admins decide who is in their teams. See [Asking other people](people.md).

## How agents are kept apart

Each agent is a separate process, confined by the Linux kernel:

- **Namespaces**: its own processes, mounts, network and user ids. It runs as a host user id of its own, not root on the host, with no capabilities.
- **Landlock**: it can read and write only its workspace and what is mounted for it; of the host it sees installed programs, read-only, and a few configuration directories they need. Agents do not start on a kernel without Landlock, unless the operator sets `LANTING_ALLOW_NO_LANDLOCK=1`.
- **seccomp**: dangerous system calls are refused: mounting, kernel modules, tracing or reading other processes, bpf, perf, setting the clock, and creating user namespaces.
- **cgroups**: memory, CPU and processes per agent, from its role. Disk space is not limited.
- **Network**: traffic to the server itself, other agents, private and link-local addresses (cloud metadata included) is dropped at the head of the firewall's mangle table, where no other rule can let it through; only the DNS servers and internal addresses the operator lists, and the egress proxy's port on the server, are let through. Through the egress proxy, an agent reaches only the domains it is allowed, and its owner is asked about new ones.

Every command a tool runs gets a nested sandbox of its own, so it cannot read the memory or environment of the agent's MCP servers. See [Security model](security.md).

## Keys and secrets

- **Model keys** are encrypted at rest with [age](https://age-encryption.org/) under `LANTING_AGE_KEY`, decrypted only in the gateway's memory. Agents never see them: the gateway makes every model call for them.
- **Secrets for tools** (a GitHub token, an API key an MCP server needs) are set by the agent's owner and encrypted the same way. Their values, as they are, are replaced in what a tool prints before the model or anyone sees it; a copy encoded otherwise is not. A secret can be protected (off by default) so that it never enters the agent at all: the egress proxy puts it into requests to the hosts it is for. See [Secrets for tools](secrets.md).
- **Backups** do not contain `LANTING_AGE_KEY`, so keys and secrets in them stay encrypted. Chats, memory and workspaces are in them as they are: keep backups as you keep the server.

## Cost and abuse

Token caps are enforced by the gateway before a call is sent: per key, per person on a shared key, and per agent per day from its role (a role set to `warn_only` only logs). Parallel calls cannot overspend a cap. When people ask each other through their agents, what the agents spend is counted on whoever asked first. See [Usage](dashboard.md#usage).

## The audit log

The gateway records who did what, and when: sign-ins and failed ones, changes to accounts, teams, roles, policies, keys and secrets, approvals, requests between people, and more. It records actions, not chat messages, and never the values of keys or secrets; some entries carry what an action was about: a search query, an address read, a file name, the input of a tool call that waited for approval. Each person reads their own entries; a team's admins read the team's when their role allows it.

## What it does not protect against

- **The model being talked into things.** A page an agent reads or a message it gets can lead it astray within what its tools and network allow; a page of links can draw data out of an agent that follows them. Lanting limits what that can reach (roles, network, approvals, secrets kept out of the agent); hooks on tool calls are guardrails, not a security boundary.
- **Domains behind a shared front.** The egress proxy checks the host name asked for, not what a TLS tunnel carries: allow only domains you would allow everything behind.
- **The tools and MCP servers of one agent.** A command can see the command lines of the agent's MCP servers and the paths they share; code an MCP server runs for the agent runs with that server's rights.
- **The shared kernel.** Agents share the server's kernel; a kernel vulnerability could let one out. Keep the kernel updated, and give separate customers separate containers or servers: see [Several customers on one server](multi-tenant.md).
- **Whoever runs the server.** Anyone who can run commands on it, the operator and team admins (above), and anyone holding a chat adapter's token, which can speak as any of its senders.
- **Settings that turn protection off.** `LANTING_SPAWNER=subprocess`, for development, runs agents without any isolation, as the gateway; `LANTING_ALLOW_NO_LANDLOCK=1` runs them without Landlock, and on a kernel whose Landlock is older than ABI 3 it applies only in part, with a line in the log. Neither setting is for production.
- **Claude Code as a model.** It runs on the server as the gateway's user, outside the agent sandbox, with its own tools turned off.
- **A reloaded firewall.** A `firewall-cmd --reload` or similar flush removes Lanting's network rules; restart the gateway after one.

## Vulnerabilities

Report a vulnerability privately, through GitHub's private vulnerability reporting on the repository's **Security** tab, not in a public issue. Fixed vulnerabilities are published as [GitHub security advisories](https://github.com/amplimit/lanting/security/advisories). All published so far:

| Advisory | Severity | Published | Affected | Fixed in | What |
|---|---|---|---|---|---|
| [GHSA-wg63-9rg2-2m9p](https://github.com/amplimit/lanting/security/advisories/GHSA-wg63-9rg2-2m9p) | Critical | 2026-12-14 | 0.3.2 to 0.3.4 | 0.3.5 | With Claude Code as a model, `@path` in a message had it read a file on the server |
| [GHSA-9r9q-v7xw-qgg5](https://github.com/amplimit/lanting/security/advisories/GHSA-9r9q-v7xw-qgg5) | High | 2026-12-14 | up to 0.3.4 | 0.3.5 | In multi-user mode, a member's wake-check script could act as any user |
| [GHSA-7ccv-xq4g-jw77](https://github.com/amplimit/lanting/security/advisories/GHSA-7ccv-xq4g-jw77) | Medium | 2026-12-08 | up to 0.3.2 | 0.3.3 | An agent's tools could read and write its own database |
| [GHSA-592p-qqw4-x8x5](https://github.com/amplimit/lanting/security/advisories/GHSA-592p-qqw4-x8x5) | Medium | 2026-11-14 | up to 0.1.6 | 0.1.7 | Agent root mapped to host root; tools could read MCP servers' environment; agents could create user namespaces |
| [GHSA-4h75-6j5h-9cph](https://github.com/amplimit/lanting/security/advisories/GHSA-4h75-6j5h-9cph) | High | 2026-11-13 | up to 0.1.5 | 0.1.6 | Agents could read private keys under the host's `/etc/ssl/private` |
| [GHSA-fmhr-69cj-jrhf](https://github.com/amplimit/lanting/security/advisories/GHSA-fmhr-69cj-jrhf) | Critical | 2026-11-12 | up to 0.1.1 | 0.1.2 | An agent could take over another agent's gateway session |
| [GHSA-9w9q-m8q6-qrvx](https://github.com/amplimit/lanting/security/advisories/GHSA-9w9q-m8q6-qrvx) | Critical | 2026-11-12 | up to 0.1.1 | 0.1.2 | Anyone who could reach the dashboard server could act as any user |
| [GHSA-c957-x7w5-7m36](https://github.com/amplimit/lanting/security/advisories/GHSA-c957-x7w5-7m36) | Critical | 2026-11-12 | up to 0.1.1 | 0.1.2 | The gateway followed agent-controlled paths as root |
| [GHSA-hmm6-8qfq-6pq7](https://github.com/amplimit/lanting/security/advisories/GHSA-hmm6-8qfq-6pq7) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | The dashboard listened on all interfaces without authentication |
| [GHSA-2q8w-ww43-c2mq](https://github.com/amplimit/lanting/security/advisories/GHSA-2q8w-ww43-c2mq) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | Agents with network could reach the server's services and private networks |
| [GHSA-33pg-xjg2-fv45](https://github.com/amplimit/lanting/security/advisories/GHSA-33pg-xjg2-fv45) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | Any user could create a team and grant themselves any policy |
| [GHSA-j7c8-5j4m-qghv](https://github.com/amplimit/lanting/security/advisories/GHSA-j7c8-5j4m-qghv) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | Agents could send through any channel account and into other users' chats |
| [GHSA-4m5r-xr42-pf55](https://github.com/amplimit/lanting/security/advisories/GHSA-4m5r-xr42-pf55) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | Asking other agents was enforced in the agent, not the gateway |
| [GHSA-jqfh-74wx-4f3r](https://github.com/amplimit/lanting/security/advisories/GHSA-jqfh-74wx-4f3r) | High | 2026-11-12 | up to 0.1.1 | 0.1.2 | seccomp and Landlock applied to one runtime thread only |
| [GHSA-35vh-jwvq-p5v6](https://github.com/amplimit/lanting/security/advisories/GHSA-35vh-jwvq-p5v6) | Medium | 2026-11-12 | up to 0.1.1 | 0.1.2 | An agent could answer another agent's pending request |
| [GHSA-667f-8w9q-mg88](https://github.com/amplimit/lanting/security/advisories/GHSA-667f-8w9q-mg88) | Low | 2026-11-12 | up to 0.1.1 | 0.1.2 | seccomp missed the new mount API; sandbox setup failures were ignored |
| [GHSA-6f48-994w-6rc5](https://github.com/amplimit/lanting/security/advisories/GHSA-6f48-994w-6rc5) | Low | 2026-11-12 | up to 0.1.1 | 0.1.2 | Agent-chosen model names reached a provider's URL unchanged |
| [GHSA-grvv-h8hp-gp2h](https://github.com/amplimit/lanting/security/advisories/GHSA-grvv-h8hp-gp2h) | Critical | 2026-11-11 | up to 0.1.0 | 0.1.1 | Wake-check scripts ran unsandboxed on the server |
| [GHSA-p866-jx2x-62qf](https://github.com/amplimit/lanting/security/advisories/GHSA-p866-jx2x-62qf) | High | 2026-11-11 | up to 0.1.0 | 0.1.1 | Agents inherited the gateway's environment, `LANTING_AGE_KEY` included |
| [GHSA-25qr-7j36-73h4](https://github.com/amplimit/lanting/security/advisories/GHSA-25qr-7j36-73h4) | High | 2026-11-11 | up to 0.1.0 | 0.1.1 | Agent owners could bypass their role's policy |
| [GHSA-3fm3-vqpw-68r5](https://github.com/amplimit/lanting/security/advisories/GHSA-3fm3-vqpw-68r5) | High | 2026-11-11 | up to 0.1.0 | 0.1.1 | Any user could change where the operator's embedding key was sent |
| [GHSA-7vpq-r87r-87h5](https://github.com/amplimit/lanting/security/advisories/GHSA-7vpq-r87r-87h5) | High | 2026-11-11 | up to 0.1.0 | 0.1.1 | The identity header was accepted from any address |
| [GHSA-59wp-jv6c-7xcj](https://github.com/amplimit/lanting/security/advisories/GHSA-59wp-jv6c-7xcj) | Medium | 2026-11-11 | up to 0.1.0 | 0.1.1 | The agent runtime escaped its cgroup limits |

Releases are built by GitHub Actions and published with a SHA-256 checksum for each archive, which the installer and `lanting update` check. The checksum shows that a download is whole; releases are not signed.
