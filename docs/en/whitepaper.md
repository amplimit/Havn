# Security whitepaper

**English** | [简体中文](../zh/whitepaper.md)

For whoever decides whether Havn may hold a company's data. It says what Havn does today, not what is planned, and where it stops. The details are on [Security model](security.md) and the pages it links to.

## What Havn is

Havn runs AI agents for the people of a company on a server of the company's own. Each person has agents of their own, which they talk to on a web dashboard or in a chat app, and which can use tools: run commands in a sandbox, read and write files in their workspace, search the web, use MCP servers. One process, the gateway, holds the database, the model keys and the people's accounts, and starts each agent as an isolated process on the same machine.

## Where the data is, and what leaves the server

Everything Havn keeps is on the server: the gateway's database (accounts, teams, policies, encrypted keys, the audit log), one database per agent (its chats and memory), and each agent's workspace of files. Nothing is sent to us; Havn has no telemetry.

What leaves the server, and only as far as you allow it:

- **Model calls** go to the provider you configure, with the conversation they need. With a model server of your own in your network, they do not leave at all. See [Models](models.md).
- **Web search queries** go to the search backend, and **pages an agent reads** are fetched from their sites. Both can be turned off per role (`can_search_web`, `can_fetch_web`).
- **An agent's own network access** is off, limited to domains you allow, or open to the public internet, per agent and within its role.
- **Chat apps** (Telegram, Lark, Discord) carry the messages of the people who use them, through an adapter you run.
- Once a day the gateway asks GitHub whether a newer release is out; `update_check = false` turns it off.

## Who can get in

- **Sign-in.** The dashboard asks everyone to sign in, either with accounts of Havn's own or through your single sign-on behind a proxy; never both. Accounts have passwords of at least 12 characters, kept as Argon2id hashes; nobody signs up by themselves, nobody sees or sets another's password, and repeated wrong passwords slow down. With single sign-on, Havn takes the user from a header only from the proxy addresses you list. See [Accounts and multi-user mode](accounts.md).
- **The network.** The gateway listens on loopback only. The dashboard is reached through a reverse proxy with a certificate; the gateway's API, which asks for no login, stays on the host. Browser connections are checked against an allowlist of origins.
- **The host.** Whoever has root on the server can do everything, read the databases included. Treat shell access to the server as access to all of Havn's data.

## Who sees what

- **Each person's agents are their own.** Their chats, memory, files and secrets are seen by them only. The operator, who manages the gateway, has no way on the dashboard to read them; neither have team admins.
- **Roles decide what agents may do**: which tools, network, models, and how many tokens a day. An agent's own settings can only narrow its owner's role. See [Policy](policy.md).
- **Someone else talking to an agent** (in a group, through a bot) gets only what its owner allows: tools that read the owner's files or memory ask the owner first, every time or as the owner set it. Facts about the owner are private unless the owner makes them public. See [Chats](chats.md#tools-in-other-peoples-conversations) and [Memory](memory.md).
- **People asking each other through their agents**: the person asked sees the answer their agent prepared and decides whether it goes. An agent asking on for its owner waits for the owner to send each question. Only people who share a team, or whom the operator connects, can reach each other. See [Asking other people](people.md).

## How agents are kept apart

Each agent is a separate process, confined by the Linux kernel:

- **Namespaces**: its own processes, mounts, network and user ids. It runs as a host user id of its own, never root, with no capabilities.
- **Landlock**: it can read and write only its workspace and what is mounted for it; of the host it sees installed programs, read-only, and a few configuration directories they need. Agents do not start on a kernel without Landlock.
- **seccomp**: system calls an agent does not need, and creating user namespaces, are refused.
- **cgroups**: memory, CPU and processes per agent, from its role.
- **Network**: traffic to the server itself, other agents, private and link-local addresses (cloud metadata included) is dropped before any other firewall rule. Through the egress proxy, an agent reaches only the domains it is allowed, and its owner is asked about new ones.

Every command a tool runs gets a nested sandbox of its own, so it cannot read the memory or environment of the agent's MCP servers. See [Security model](security.md).

## Keys and secrets

- **Model keys** are encrypted at rest with [age](https://age-encryption.org/) under `HAVN_AGE_KEY`, decrypted only in the gateway's memory. Agents never see them: the gateway makes every model call for them.
- **Secrets for tools** (a GitHub token, an API key an MCP server needs) are set by the agent's owner, encrypted the same way, and replaced in everything a tool prints before the model or anyone sees it. A secret can be protected so that it never enters the agent at all: the egress proxy puts it into requests to the hosts it is for. See [Secrets for tools](secrets.md).
- **Backups** do not contain `HAVN_AGE_KEY`; keep it apart from them.

## Cost and abuse

Token caps are enforced by the gateway before a call is sent: per key, per person on a shared key, and per agent per day from its role. Parallel calls cannot overspend a cap. When people ask each other through their agents, what the agents spend is counted on whoever asked first. See [Usage](dashboard.md#usage).

## The audit log

The gateway records who did what, and when: sign-ins and failed ones, changes to accounts, teams, roles, policies, keys and secrets, approvals, requests between people, and more. It records that something happened, not the content of chats. Each person reads their own entries; a team's admins read the team's when their role allows it.

## What it does not protect against

- **The model being talked into things.** A page an agent reads or a message it gets can lead it astray within what its tools and network allow. Havn limits what that can reach (roles, network, approvals, secrets kept out of the agent); hooks on tool calls are guardrails, not a security boundary.
- **The shared kernel.** Agents share the server's kernel; a kernel vulnerability could let one out of its sandbox. Keep the kernel updated. For separate customers, give each its own container or server: see [Several customers on one server](multi-tenant.md).
- **Root on the server, and leaked adapter tokens.** Root can do everything; a chat adapter's token can speak as any of its senders. Keep both as secret as the server itself.
- **What leaves through search and pages read**, where these are allowed (see above).

## Vulnerabilities

Report a vulnerability privately, through GitHub's private vulnerability reporting on the repository's **Security** tab, not in a public issue. Fixed vulnerabilities are published as GitHub security advisories, with the versions affected and the fix:

| Advisory | Severity | Published | What |
|---|---|---|---|
| [GHSA-wg63-9rg2-2m9p](https://github.com/amplimit/Havn/security/advisories/GHSA-wg63-9rg2-2m9p) | Critical | 2026-12-14 | With Claude Code as a model, `@path` in a message had it read a file on the server |
| [GHSA-9r9q-v7xw-qgg5](https://github.com/amplimit/Havn/security/advisories/GHSA-9r9q-v7xw-qgg5) | High | 2026-12-14 | In multi-user mode, a member's wake-check script could act as another user |
| [GHSA-7ccv-xq4g-jw77](https://github.com/amplimit/Havn/security/advisories/GHSA-7ccv-xq4g-jw77) | Medium | 2026-12-08 | An agent's tools could read and write its own database |
| [GHSA-592p-qqw4-x8x5](https://github.com/amplimit/Havn/security/advisories/GHSA-592p-qqw4-x8x5) | Medium | 2026-11-14 | Agent root mapped to host root; tools could read MCP servers' environment; agents could create user namespaces |
| [GHSA-4h75-6j5h-9cph](https://github.com/amplimit/Havn/security/advisories/GHSA-4h75-6j5h-9cph) | High | 2026-11-13 | Agents could read private keys under the host's `/etc/ssl/private` |
| [GHSA-jqfh-74wx-4f3r](https://github.com/amplimit/Havn/security/advisories/GHSA-jqfh-74wx-4f3r) | High | 2026-11-12 | The seccomp filter and Landlock applied to one runtime thread only |
| [GHSA-667f-8w9q-mg88](https://github.com/amplimit/Havn/security/advisories/GHSA-667f-8w9q-mg88) | Low | 2026-11-12 | seccomp missed the new mount API; sandbox setup failures were ignored |
| [GHSA-35vh-jwvq-p5v6](https://github.com/amplimit/Havn/security/advisories/GHSA-35vh-jwvq-p5v6) | Medium | 2026-11-12 | A connected agent could answer another agent's pending request |

Releases are built by GitHub Actions from the tagged source, with a SHA-256 checksum for each archive; the installer and `havn update` check it.
