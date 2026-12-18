<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/lockup-en-on-dark.svg">
    <img src="docs/assets/lockup-en-color.svg" alt="Lanting" height="56">
  </picture>
</h1>

[![Release](https://img.shields.io/github/v/release/amplimit/lanting?sort=semver)](https://github.com/amplimit/lanting/releases/latest)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100%2B-orange.svg?logo=rust)](rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/platform-linux-lightgrey.svg?logo=linux&logoColor=white)](#key-features)
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/amplimit/lanting)

**English** | [简体中文](docs/README.zh-CN.md)

Lanting was called Havn until release 0.3.8.

Open infrastructure for running autonomous AI agents. Single binary, single SQLite file, Linux-native process isolation.

Lanting is a self-hosted server that runs a gateway and per-user agents. Identity, network exposure, encryption keys, and external chat-platform integrations come from the operator's own stack. Lanting focuses on what nobody else does well: kernel-level agent isolation, typed memory, skill curation, credential proxying, and a usable single-binary deployment.

## Key Features

- **Linux-native process isolation** — namespace + Landlock LSM + seccomp-bpf + cgroup v2 per agent. No Docker daemon, no per-user VMs, near-zero overhead.
- **Single gateway, many agents** — one process handles message routing, channel adapters, credential resolution, LLM proxy, and per-agent lifecycle.
- **Gateway-proxied LLM calls** — agent processes never see API keys.
- **Typed memory with audit trail** — facts categorized by kind (identity / preference / project / event), each private or public, aged by recall freshness, with a supersedes chain for full history.
- **Skill curation** — agents create skills from successful workflows; an idle-triggered curator consolidates and ages the library.
- **Channel adapter protocol** — stable HTTP + WebSocket API for external adapter daemons (Telegram, Lark, Discord, ...) without any platform-specific code in core.
- **Policy-as-data** — roles, quotas, and constraints are JSON, enforced at registry build time and every tool dispatch.
- **Single binary, single directory** — one `lanting` CLI, one SQLite gateway DB, one SQLite per agent. No Postgres, no Redis.

## Quick Start

**Requirements:**

- **OS** — Linux only. Ubuntu 24.04 LTS recommended. Agent isolation relies on kernel features (user namespaces, Landlock ≥ 5.13, seccomp, cgroup v2) without macOS/Windows equivalents.
- **Network tools** — `iptables` (nft or legacy backend), `ip` (iproute2) and `nsenter` (util-linux) on the gateway host, used to give agents outbound network. Without `iptables` or `nsenter` the gateway still starts, but every agent runs with no network access; without `ip` it refuses to start (it checks the host routes for the agent address pool). `install.sh` installs them via apt when they are missing; `lanting doctor` checks for them. Minimal and container images (e.g. Docker `ubuntu:24.04`) often lack `iptables` and `iproute2`.
- **Rust** — 1.100+ — only for building from source (plus a C compiler and libc headers, e.g. `build-essential`). The installer downloads a prebuilt static binary by default, so no toolchain is needed.
- **Node.js** — 22.13+ (for the dashboard only)

### Install (prebuilt — no toolchain, no compile)

```bash
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | bash
```

This fetches a statically-linked `lanting` binary from [Releases](https://github.com/amplimit/lanting/releases) (verified by SHA-256), creates the `lanting-wakecheck` sandbox user, and runs `lanting setup`. Pin a version with `LANTING_VERSION=v0.1.1`, or force a source build with `LANTING_FROM_SOURCE=1`.

Then configure and start. Agent isolation (namespaces + cgroup v2) needs the gateway to run as root, either from a root shell or under the [systemd unit](docs/en/install.md#run-under-systemd); without it the gateway refuses to start rather than run agents unisolated. `lanting doctor` reports what is missing (cgroup slice, network tools, Landlock).

```bash
sudo -i                      # the gateway runs as root
lanting setup --non-interactive # once, if install.sh ran setup as another user

# Set the encryption key for credentials and agent secrets (any passphrase you choose)
export LANTING_AGE_KEY="your-secret-passphrase"

# Start the gateway and keep it running
lanting start

# In another shell: add your LLM credential (encrypted at rest).
# `credential add` talks to the running gateway.
lanting credential add anthropic sk-ant-...

# The models agents may use, as provider:model; the first one added is the
# default. With an OpenRouter key: lanting model add openrouter:<vendor>/<model>
lanting model add anthropic:claude-sonnet-4-6
```

For a dev box without isolation, `LANTING_SPAWNER=subprocess lanting start` runs agents as plain unsandboxed processes, and the gateway cannot tell which agent a connection comes from; do not use it for anything untrusted.

## Documentation

Also at [amplimit.github.io/lanting](https://amplimit.github.io/lanting/), with search.

- [Overview](docs/en/index.md): What Lanting is, how it is built, and whom it is for.
- [Deploying Lanting at a company](docs/en/deploy.md): The short path for IT: one server, sign-in, people and teams, backups, upgrades.
- [Installing and upgrading](docs/en/install.md): Requirements, installing, systemd, upgrading, backup and restore, building from source.
- [Configuration](docs/en/configuration.md): The config file, what applies live, web search and reading web pages.
- [Models](docs/en/models.md): The models agents may use, prices, thinking, endpoints, local models, Claude Code.
- [Accounts and multi-user mode](docs/en/accounts.md): Signing in with accounts, teams and roles, or behind a single sign-on proxy.
- [Security model](docs/en/security.md): How agents are isolated, and what leaves the host.
- [Security whitepaper](docs/en/whitepaper.md): For whoever decides whether Lanting may hold company data: what it protects, who sees what, and where it stops.
- [Policy and tool hooks](docs/en/policy.md): What an agent may do, set per role and per agent, and hooks on tool calls.
- [Secrets for tools](docs/en/secrets.md): Keys an agent's tools use without seeing them.
- [MCP servers](docs/en/mcp.md): Local and remote MCP servers, and their settings page.
- [Skills](docs/en/skills.md): Skills agents write and use, and how they are curated.
- [Memory](docs/en/memory.md): Topic pages, and how memory is consolidated.
- [Heartbeats, schedules and webhooks](docs/en/automation.md): Agents that act on their own: heartbeats, scheduled tasks, time zones, webhooks.
- [Dashboard](docs/en/dashboard.md): The web dashboard, usage, metrics, and browsing a workspace.
- [Chats](docs/en/chats.md): How conversations work: several chats, edits and branches, titles, language, questions with buttons, tools in other people's conversations.
- [Voice, videos and pictures](docs/en/media.md): Voice messages, videos and pictures in chats.
- [Chat channels](docs/en/channels.md): Telegram, Lark and Discord adapters, chat commands, invite codes, groups, who can reach a bot.
- [Subagents and asking other agents](docs/en/subagents.md): Subagents, and an agent asking its owner's other agents.
- [Asking other people](docs/en/people.md): People reaching each other through their agents, and who pays.
- [Tasks and notices](docs/en/tasks.md): Handing work to people of one's team, reminders and notices.
- [Capability packs](docs/en/packs.md): Supplements outside the core: browser, semantic search, video.
- [Several customers on one server](docs/en/multi-tenant.md): One LXD container per tenant, each with its own gateway.

## Contributing

Pull requests are welcome. Before yours is merged, sign the [Contributor License Agreement](CLA.md), once, by commenting on it:

    I have read the CLA and I sign it.

The `cla` check on the pull request says whether its opener, its commit authors and its co-authors (by their GitHub noreply address) have signed; a commit's author email has to be linked to a GitHub account for it to count. What it cannot tell from GitHub (an author without a linked account, another co-author, a commit in the owner's or a bot's name that the account did not sign as its committer, such as the owner's "Update branch" merges) it lists for the owner to check by hand. Co-authors that are AI assistants (Claude, by its `noreply@anthropic.com` address, and accounts GitHub marks as bots, such as Copilot) need not sign: what they produced is part of the contribution of the person who submits it, who answers for it under the agreement; other assistants go to the owner. Signatures are kept on the `cla-signatures` branch, with the version of the agreement signed. The agreement lets Lanting's copyright holder offer it under other terms as well as the AGPL; you keep the copyright in your contributions.

## License

Copyright 2025-2026 Steven Chen, carrying on business as Amplimit

Licensed under the GNU Affero General Public License, version 3 only (`AGPL-3.0-only`). See [LICENSE](LICENSE) for details. Lanting 0.2.17 and earlier releases are under the Apache License, Version 2.0, and stay so.

In short (the licence itself is what counts): running Lanting as it is released asks nothing of you. If you modify it and let people use it over a network, the AGPL asks you to offer them the source of your modified version (section 13). Conveying Lanting, modified or not, comes with sections 4 to 6: the licence and notices passed on, the source (or a way to get it) with any binaries, and, for a modified version, notices saying that it was modified and when.

The dashboard's sidebar and the `/help` reply in a chat link Lanting's source: the `LANTING_SOURCE_URL` the build was made with, else the tag of its version in the repository (`repository` in `Cargo.toml` and `apps/dashboard/package.json`), which is the source of a release. A modified Lanting builds with `LANTING_SOURCE_URL`, in the environment of both `cargo build` and the dashboard's `npm run build`, set to the source it runs.

The channel adapters and capability packs above are separate programs, which speak to Lanting over its channel protocol or run as tools, and are under their own licence (Apache-2.0).

Each release tarball carries `LICENSE` and `THIRD-PARTY-NOTICES.txt`: the licences of the Rust crates its binaries are built from (with the files and data some of them bundle, such as hayro's PDF fonts, CMaps, glyph names and font metrics), of what they are statically linked with (the Rust standard library, and musl libc and LLVM's libunwind as zig builds them), and of the npm packages of the dashboard `lanting-gateway` embeds, with those Next.js vendors and the Tailwind CSS that ships. The release build makes the notices with [cargo-about](https://github.com/EmbarkStudios/cargo-about) and `contrib/notices/`, and fails when a dependency is under a licence `deny.toml` does not allow, or when `contrib/notices/about.toml`'s list differs from it. `install.sh` puts both files in `/usr/local/share/doc/lanting` (next to the prefix the binaries go to); `lanting update` replaces only the binaries.
