# Havn

[![Release](https://img.shields.io/github/v/release/amplimit/Havn?sort=semver)](https://github.com/amplimit/Havn/releases/latest)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100%2B-orange.svg?logo=rust)](rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/platform-linux-lightgrey.svg?logo=linux&logoColor=white)](#key-features)
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/amplimit/Havn)

**English** | [简体中文](docs/README.zh-CN.md)

Open infrastructure for running autonomous AI agents. Single binary, single SQLite file, Linux-native process isolation.

havn is a self-hosted server that runs a gateway and per-user agents. Identity, network exposure, encryption keys, and external chat-platform integrations come from the operator's own stack. havn focuses on what nobody else does well: kernel-level agent isolation, typed memory, skill curation, credential proxying, and a usable single-binary deployment.

## Key Features

- **Linux-native process isolation** — namespace + Landlock LSM + seccomp-bpf + cgroup v2 per agent. No Docker daemon, no per-user VMs, near-zero overhead.
- **Single gateway, many agents** — one process handles message routing, channel adapters, credential resolution, LLM proxy, and per-agent lifecycle.
- **Gateway-proxied LLM calls** — agent processes never see API keys.
- **Typed memory with audit trail** — facts categorized by kind (identity / preference / project / event), each private or public, aged by recall freshness, with a supersedes chain for full history.
- **Skill curation** — agents create skills from successful workflows; an idle-triggered curator consolidates and ages the library.
- **Channel adapter protocol** — stable HTTP + WebSocket API for external adapter daemons (Telegram, Lark, Discord, ...) without any platform-specific code in core.
- **Policy-as-data** — roles, quotas, and constraints are JSON, enforced at registry build time and every tool dispatch.
- **Single binary, single directory** — one `havn` CLI, one SQLite gateway DB, one SQLite per agent. No Postgres, no Redis.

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

## Quick Start

**Requirements:**

- **OS** — Linux only. Ubuntu 24.04 LTS recommended. Agent isolation relies on kernel features (user namespaces, Landlock ≥ 5.13, seccomp, cgroup v2) without macOS/Windows equivalents.
- **Network tools** — `iptables` (nft or legacy backend), `ip` (iproute2) and `nsenter` (util-linux) on the gateway host, used to give agents outbound network. Without `iptables` or `nsenter` the gateway still starts, but every agent runs with no network access; without `ip` it refuses to start (it checks the host routes for the agent address pool). `install.sh` installs them via apt when they are missing; `havn doctor` checks for them. Minimal and container images (e.g. Docker `ubuntu:24.04`) often lack `iptables` and `iproute2`.
- **Rust** — 1.100+ — only for building from source (plus a C compiler and libc headers, e.g. `build-essential`). The installer downloads a prebuilt static binary by default, so no toolchain is needed.
- **Node.js** — 22.13+ (for the dashboard only)

### Install (prebuilt — no toolchain, no compile)

```bash
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash
```

This fetches a statically-linked `havn` binary from [Releases](https://github.com/amplimit/havn/releases) (verified by SHA-256), creates the `havn-wakecheck` sandbox user, and runs `havn setup`. Pin a version with `HAVN_VERSION=v0.1.1`, or force a source build with `HAVN_FROM_SOURCE=1`.

Then configure and start. Agent isolation (namespaces + cgroup v2) needs the gateway to run as root, either from a root shell or under the [systemd unit](#run-under-systemd); without it the gateway refuses to start rather than run agents unisolated. `havn doctor` reports what is missing (cgroup slice, network tools, Landlock).

```bash
sudo -i                      # the gateway runs as root
havn setup --non-interactive # once, if install.sh ran setup as another user

# Set the encryption key for credentials and agent secrets (any passphrase you choose)
export HAVN_AGE_KEY="your-secret-passphrase"

# Start the gateway and keep it running
havn start

# In another shell: add your LLM credential (encrypted at rest).
# `credential add` talks to the running gateway.
havn credential add anthropic sk-ant-...

# The models agents may use, as provider:model; the first one added is the
# default. With an OpenRouter key: havn model add openrouter:<vendor>/<model>
havn model add anthropic:claude-sonnet-4-6
```

For a dev box without isolation, `HAVN_SPAWNER=subprocess havn start` runs agents as plain unsandboxed processes, and the gateway cannot tell which agent a connection comes from; do not use it for anything untrusted.

### Run under systemd

On hosts running systemd, `install.sh` installs a reference unit at `/usr/local/lib/systemd/system/havn.service` (source: [contrib/systemd/havn.service](contrib/systemd/havn.service), also in the release tarball). It is not enabled. It runs the gateway as root with `HOME=/root`, so it uses the config and data under `/root` (install.sh runs `havn setup` for root when it installs the unit), reads `HAVN_AGE_KEY` from `/etc/havn/havn.env`, and restarts on failure:

```bash
sudo -i
HOME=/root havn setup --non-interactive         # once; install.sh already did this
install -d -m 700 -o root -g root /etc/havn
install -m 600 -o root -g root /dev/null /etc/havn/havn.env
$EDITOR /etc/havn/havn.env                      # add: HAVN_AGE_KEY='your-secret-passphrase'
systemctl enable --now havn
journalctl -u havn -f
```

One gateway runs per database and agent socket, and one gateway that isolates agents per host (with `HAVN_SPAWNER=subprocess` only the first applies). A second one, such as `havn start` while the unit runs, exits with an error naming the running one's pid instead of starting; the locks are `<db_path>.lock`, `<agent_socket_path>.lock` and `/run/havn-gateway.lock`. A gateway from release v0.1.3 or earlier holds none of them, so restart the unit after upgrading before starting any other gateway.

Keep `/etc/havn/havn.env` mode 0600 and owned by root, and write the key with an editor rather than `echo`, which leaves it in the shell history. systemd takes the value inside single quotes literally; it must not contain `'` or `\`.

Agent cgroups are `/sys/fs/cgroup/havn/agent-<id>`. The gateway creates that top-level cgroup itself and moves agents into it, outside the unit's own cgroup, so this is not systemd delegation; `Delegate=yes` only keeps the cpu, memory and pids controllers enabled from the root cgroup down. `havn` is not a unit name, so systemd leaves the cgroup alone. Older gateways used `/sys/fs/cgroup/havn.slice`: at start-up the gateway kills the agents still running there, removes their cgroups, and removes `havn.slice` itself unless systemd has an active `havn.slice` unit or something else lives in it. Put local changes in a drop-in (`systemctl edit havn`) rather than editing the installed file, which a re-install overwrites.

### Upgrading

From v0.2.9, `sudo havn update` upgrades a gateway that runs as the systemd unit `havn` (as install.sh sets it up). It reads that gateway's `HAVN_CONFIG` and `HOME` to find its config, data and `listen` address. Then it: downloads the latest release (or `--version v0.2.10`) for this machine and checks the archive's sha256 against the release's checksum file (which shows the download is whole, not who made it: both come from the same release, as for install.sh); unpacks its binaries; backs up the installation (to `~/havn-backup-before-<version>-<time>.tar.gz`, root's home under `sudo`; `--no-backup` skips it); puts each binary in place of the one beside this `havn` (the previous ones kept as `<name>.old`, the gateway last); restarts the unit; and waits for the gateway to answer as the new release, for as long as systemd keeps it running (a large database takes a while to migrate), up to 10 minutes. A gateway that fails, or that systemd restarts, is given back its previous binaries and restarted; if it had migrated its databases by then, restore the backup with `havn restore`. A release older than the gateway's needs `--allow-downgrade`, as its gateway cannot open databases a newer one migrated. A gateway that runs otherwise (in a shell, another unit) is not touched: stop it, run `havn update`, which then only puts the binaries in place, and start it. `havn update --check` only says which newer releases are out, installing nothing. The release's `havn.service` is not installed over yours. The gateway also looks for a newer release once a day (from GitHub's API, a minute after it starts) and the dashboard shows one beside its version to everyone who uses it; `update_check = false` in config.toml turns that off.

From v0.2.13 (the `havn` that runs it: after updating from an earlier release, run `sudo havn update` once more), `havn update` then updates the channel adapters on the machine, each from its own repository's latest release; `--only gateway` updates the gateway alone, as before, and `--version` and `--allow-downgrade` are the gateway's only. `/etc/havn/components.toml` is read first: if it cannot be read or holds a key it does not know, nothing is updated (with `--check`, the table says so). It takes the adapters listed there, and those it finds by their systemd unit: a unit in `/etc/systemd/system`, `/usr/local/lib/systemd/system` or `/lib/systemd/system` whose file or a drop-in (`<unit>.d/*.conf`) names a `havn-channel-*` binary, which systemd is then asked what it runs (`systemctl show -p ExecStart`, so drop-ins count; an alias is the unit it names). Template units such as `x@.service` are not looked at: list their instances in the file. A found adapter is updated only if its binary is in `/usr/local/bin`, where the releases install it; one elsewhere (built from source, a package) is shown as not managed, and is updated only once the file lists it. So is a unit with `RootDirectory=` or `RootImage=`, which runs its binary inside another root: the path it names is not the binary here, and what is (a file under that directory, or inside an image) cannot be told reliably from the unit. One under `RootDirectory=` is updated once the file lists it under `units` of an adapter whose `binary` is that file as this machine sees it; one under `RootImage=` cannot be updated by `havn update` (list it with `skip = true` to leave it alone). A unit with its own root that the file lists under an adapter is restarted only if it runs that adapter's binary (or the copy before the last update, kept as `<binary>.old`); one that runs a binary of its own (as v0.2.13 may have listed it), before or once restarted, or that does not run, so cannot be checked, is left alone and shown in the table, and the adapter's other units are updated. For each adapter whose latest release is newer than its version (what `<binary> --version` prints, else the version the file records), it downloads `<name>-<arch>-unknown-linux-musl.tar.gz`, where `<name>` is the repository's name and the archive holds a binary of that name, and checks it against its `.sha256`; puts the binary in place, with the previous one's owner, mode and file capabilities (the previous one kept as `<binary>.old`); checks that the new one says it is that release; and restarts each of its units that runs, once each (a stopped one is not started), watching it: it must stay active without systemd restarting it, its main process must run the binary just put in place (the same file, at whatever path its root shows it), and, if its previous run had logged `havn WS connected` and the gateway answers, it must log it again within a minute. An adapter that does not is given back its previous binary and its units are restarted on it; the gateway and the other adapters are left as they are, and `havn update` exits with an error naming it, as it does for a listed repository GitHub does not have. A repository with no release yet is skipped. A release's notes say the gateway it needs as `Requires Havn >= X.Y.Z`, but any line with a word such as requires, needs or minimum (not `no longer requires`) followed by Havn, or a list item naming Havn under a `Requires:` line or a `Requirements` heading, is read: what it asks for is the version right after `Havn` (with `gateway`, `version`, `>=`, `at least` and the like between), the highest over such lines is the oldest gateway the release works with, and a release that needs a newer gateway than the one that runs, or that `--check` would install, is skipped, as is one with such a line where no version that can be read (a pre-release such as `0.3.0-beta` cannot) follows Havn; notes without one mean any gateway will do. If the gateway's own update fails, no adapter is touched. `--check` takes the version the file records before asking the binary, which it then runs as `nobody`. Capability packs under `/opt/havn` (a directory with a `SKILL.md` or a `setup.sh`, the browser pack's `/opt/havn/playwright-cli`, or the video pack's `/opt/havn/ffmpeg`) are listed but not updated: a pack is updated by running its newer `setup.sh`, which installs system packages and cannot be put back. At the end a table shows each component, the version it was, the release looked at, and what was done (with `--check`, what is installed and the latest).

`/etc/havn/components.toml` lists what is installed besides the gateway. When what it found or installed differs from the file, `havn update` rewrites it, without comments, keeping its mode (a new one is 0600, in a 0700 `/etc/havn` if there was none). An adapter set up by hand under its own unit, in `/usr/local/bin`, is found without it. List one whose binary is elsewhere, whose unit runs it otherwise (a template's instances, a wrapper script that execs it, its own root directory) or whose repository is not one of amplimit's; `skip = true` leaves an adapter or pack alone:

```toml
[[adapter]]
name    = "havn-channel-telegram"
repo    = "amplimit/havn-channel-telegram"
binary  = "/usr/local/bin/havn-channel-telegram"
units   = ["havn-channel-telegram.service"]
version = "0.2.11"

[[adapter]]
name   = "havn-channel-lark"
repo   = "amplimit/havn-channel-lark"
binary = "/opt/lark/havn-channel-lark"
units  = ["lark.service"]
skip   = true

[[pack]]
name = "havn-pack-browser"
repo = "amplimit/havn-pack-browser"
path = "/opt/havn/playwright-cli"
```

`repo` is where its releases are, `units` are restarted after it is updated, and `version` is kept by `havn update`.

By hand, or up to v0.2.8:

```bash
sudo -i
# First a backup, by the havn that made the data (see Backup and restore);
# a failed backup stops the rest
havn backup -o ~/havn-backup-$(date +%Y%m%d-%H%M%S).tar.gz &&
# Replace the binaries with the release you move to; the running gateway is not touched yet
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | HAVN_VERSION=<version> bash &&
systemctl restart havn
```

A stopping gateway takes no new messages and gives the agents up to 30 seconds to finish what they are doing. Open chats still get those replies, and are told when one was cut off. Gateways up to v0.1.4 stop their agents at once, so the stop before leaving one of them drops work in progress; choose a quiet moment for it. Agents that were running start again with the gateway, and the dashboard reconnects on its own.

Up to v0.2.0 havn has no `havn backup`: there, stop the gateway and copy its data instead (`systemctl stop havn && cp -a ~/.local/share/havn ~/havn-backup-$(date +%Y%m%d-%H%M%S)`, and a `db_path` or `workspace_root` elsewhere too), then install and start it.

The new gateway and agents migrate their databases when they start, and there is no way back, so keep the backup until the new version works. The dashboard comes with the gateway and is upgraded with it. Up to v0.2.7 it ran as a Node process of its own: when moving from one of those, stop and remove that process before restarting the gateway, which serves the dashboard on `dashboard_listen` (`127.0.0.1:3000` by default); set `dashboard_listen` to the address the old one used to keep your tunnels and proxy as they are. An open dashboard tab still runs the old page, and says so beside the version: reload it.

### Backup and restore

```bash
sudo -i
havn backup                          # havn-backup-<time>.tar.gz in this directory; -o names the file
systemctl stop havn
havn restore havn-backup-<time>.tar.gz [--force]
systemctl start havn
```

`havn backup` writes one archive (mode 0600, under a temporary name until it is whole) holding:

- a consistent copy of the gateway's database and of every agent's (SQLite `VACUUM INTO`), so the gateway and its agents may keep running;
- every agent's directory: workspace, inbox, outbox and home, with owners, modes and times;
- the skills for every agent and the rules on skills (`shared-skills/`);
- `config.toml`.

Links in workspaces are kept as links and never followed, and sparse files (with holes) of 64 MB or more are left out. An agent's database that keeps changing while it is copied, or cannot be read, is left out of that backup with a warning (the archive's manifest lists it), and the rest is backed up; `havn backup` then exits with an error, so a timer shows it. Write the archive outside `workspace_root`. A backup does not hold `HAVN_AGE_KEY`: the credentials and agent secrets in it stay encrypted, and restoring them needs the same key, so keep the key apart from the archives. What a tool wrote in plain text into an agent's workspace (a token a credential helper or `npm login` saved, a value a command wrote to a file) is in the archive like any other file.

`havn restore` reads the archive through before it changes anything. It needs the gateway stopped (and holds the gateway's lock while it runs), and a havn that knows the backup's database migrations, so a backup made just before an upgrade restores with the version it came from; the gateway migrates the databases when it starts. Onto a host that already has an installation it refuses unless `--force`, which moves the gateway's database files, `workspace_root` and `shared-skills/` aside to `<path>.pre-restore-<time>` first (`shared-skills/` stays when the backup is from before it). A `config.toml` already in place is kept, and the archive's is written beside it as `config.toml.restored`; on a host with none, the archive's goes in place, and the database and agents go where it says.

Moving to a new host:

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | HAVN_SKIP_SETUP=1 bash
install -d -m 700 /etc/havn && install -m 600 /dev/null /etc/havn/havn.env
sudoedit /etc/havn/havn.env          # HAVN_AGE_KEY='<the old host's key>'
havn restore havn-backup-<time>.tar.gz
systemctl enable --now havn
```

A daily backup with systemd, keeping two weeks:

```ini
# /etc/systemd/system/havn-backup.service
[Service]
Type=oneshot
# Where the gateway's unit finds its config and data
Environment=HOME=/root
EnvironmentFile=-/etc/havn/havn.env
WorkingDirectory=/var/backups/havn
ExecStart=/usr/local/bin/havn backup
# After a failed backup too, so old archives never pile up
ExecStopPost=/usr/bin/find /var/backups/havn -name 'havn-backup-*.tar.gz' -mtime +14 -delete

# /etc/systemd/system/havn-backup.timer
[Timer]
OnCalendar=daily
Persistent=true

[Install]
WantedBy=timers.target
```

Create the directory (`install -d -m 700 /var/backups/havn`), then `systemctl enable --now havn-backup.timer`. Copy the archives off the host as well; a backup on the same disk does not survive the disk.

### Build from source

```bash
cargo build --release
./target/release/havn setup
# …then the same credential / start steps as above.
```

### Dashboard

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
people sign in, [with accounts of Havn's own](#accounts) or
[with your single sign-on](#multi-user-mode-behind-an-sso-proxy).

It is in English or 中文, as each user chooses at the foot of the sidebar,
kept with the user on the gateway (`PUT /me/language` with
`{"language": "zh"}`, `null` for the browser's) so it follows them to
another browser; until they choose, the browser's language decides. What the
gateway answers itself (an error, a refusal) stays as it says it. The
dashboard's language is apart from an agent's (`config.language`, see
[Language](#language)), which sets what Havn writes for the agent.

A gateway built from source embeds the dashboard when it is built first
(`npm ci && npm run build` in `apps/dashboard`, with Node.js 22.13+;
install.sh does this when it finds npm); without it, the port says how. See
[apps/dashboard/README.md](apps/dashboard/README.md) for the development
server (`npm run dev`).

### Usage

The dashboard's **usage** page (`GET /usage?days=30`) shows what the caller's model calls used, for 7 days to a year: calls and tokens, and their cost in US dollars for the models whose `[[llm.models]]` entry has a `price` (see Configuration), in all and by day, agent and model. Days are whole UTC days. Each call is counted under the model asked for, as `[[llm.models]]` names it, and input tokens read from and written to a provider's prompt cache are priced apart; both are recorded from v0.2.9, so calls from before are counted under the name the provider answered with (often not a configured one, so unpriced) and their cache tokens at the input price. A call still running, or whose provider reported no usage, counts at what was reserved for it, its most, and the page says how many there are. Searches through a search backend (Brave, Tavily, Exa) are counted apart, not as model calls. Usage on a credential is kept when it is deleted, counted as made without one. Without `trust_header`, the gateway's operator (its first user, made when it first starts: you, on a single-user gateway; see [Accounts](#accounts)) can look at any user's, or everyone's (`?user=<id>` or `?user=all`), with a total by user; with `trust_header`, everyone sees only their own. A team's admins keep the team's usage page.

### Metrics

Set `metrics_listen` in config.toml (for example `"127.0.0.1:9464"`; empty, the default, serves none) for the gateway to serve Prometheus metrics at `/metrics` there, in the text format, with no login: keep it on loopback or a network only your Prometheus reaches (the gateway warns when it is not loopback, but serves it, unlike `listen`). It must be a port of its own, and applies on `havn gateway restart`; if the port is taken, the gateway says so and runs without metrics. The counters start at zero when the gateway starts:

- `havn_build_info{version}`, `havn_uptime_seconds`;
- `havn_agents_connected` and `havn_channel_adapters_connected`, now;
- `havn_llm_calls_total{provider, model, outcome}`, the LLM calls made for agents, each call to a provider counted once whatever credentials it tried (a request the gateway sends again, shortened, counts again; so does each model `web_fetch` tries). Web search through OpenRouter is not counted here, and the gateway's own calls, such as checking a model, are not counted. `outcome` is `ok`, `no_credential`, `unavailable`, `upstream_error`, `transport_error`, `budget_exhausted` or `other_error`;
- `havn_llm_tokens_total{provider, model, direction}`, the input (cache reads and writes included) and output tokens of the calls that answered;
- `havn_channel_messages_total{channel, direction}`, the messages adapters passed in (all of them, those turned away too) and the replies written to adapters (each part of a reply sent in parts counts; one written again after an adapter reconnects counts once);
- `havn_cron_runs_total{outcome}`, the runs of scheduled tasks: `success`, `failure` (also one that could not be sent to its agent, or whose output could not be kept), or `skipped` by their wake check.

A counter keeps at most 1000 models per provider, and 1000 channels; past that, a new one is counted as `__other__`.

## Project Structure

```
crates/
  havn-core/       Shared types — IDs, messages, policy, errors
  havn-proto/      Wire protocol (agent↔gateway + channel adapter)
  havn-db/         SQLite pool, migrations, repositories
  havn-gateway/    Gateway server — routing, auth, LLM proxy, cron
  havn-runtime/    Agent runtime — LLM loop, tools, memory, curator
  havn-spawner/    Agent spawner — namespaces, cgroups, Landlock, seccomp
  havn-init/       PID-1 shim for agent namespace setup
  havn-cli/        CLI — setup, agent/credential/user/team management
apps/
  dashboard/       Next.js dashboard + WebChat
```

## Design Philosophy

havn is **infrastructure, not SaaS**. The test: does it require kernel primitives, the LLM proxy, or the per-agent SQLite? If yes, havn does it. If no, the operator wires it up.

| Concern | Where it lives |
|---------|----------------|
| User authentication | Operator's reverse proxy (Authelia, Keycloak, Cloudflare Access, Tailscale, …), or Havn's own [accounts](#accounts) where there is none |
| TLS termination | Reverse proxy |
| Outbound delivery to Slack/Telegram | External channel adapter daemons |
| Billing / cost in USD | Operator's analytics (havn logs token counts) |
| Skill sharing | GitHub / git clone |

## Target Deployment

- **Individual** — one $5 VPS, gateway + agents co-located, managed via CLI or dashboard
- **Small team (5–50)** — same single server, cgroup resource partitioning per agent, accounts or a reverse proxy for auth
- **Several customers per server** — one unprivileged LXD container per customer, each with its own gateway; see [docs/multi-tenant.md](docs/multi-tenant.md)

## Security Model

- Agents run in isolated Linux namespaces (PID, mount, network, user) with Landlock LSM and seccomp-bpf syscall filtering
- The agent runtime, its tools and MCP servers hold no capabilities, and cannot regain them by exec. In the agent's own network namespace they can still use `localhost` (also without egress), `ping` and bind ports below 1024, and the host directories bound into the agent are `nosuid`, so setuid bits and file capabilities there do not take effect.
- Under a root gateway each agent runs as host uid and gid of its own (from `0x71000000` up, never reused; inside a container that maps fewer ids, from the middle of the ids above 65535 it maps), with no supplementary groups: the agent's root is not the host's. It owns its workspace, which gateways before 0.1.7 left to root and is handed over on the agent's next start (files copied into a workspace as root afterwards are not: `chown` them to the workspace's owner), and only root can enter the directory above it, so no other host user reaches a file the agent made setuid. A read-write `extra_mounts` directory is writable to an agent only where its permissions or ACLs let that uid write; files an agent creates there belong to its uid
- Programs installed on the host under `/usr` are available to agents, read-only. Of the host's `/etc` and `/var`, agents see `/etc/ssl/certs`, with network egress a generated `/etc/resolv.conf`, and, read-only and where present, the directories installed programs read at run time: `/etc/alternatives` (the links behind `java`, `cc`, `awk` and others on Debian and Ubuntu), `/etc/fonts`, `/etc/groff`, `/etc/libreoffice`, `/etc/perl`, `/etc/python3`, `/etc/python3.*`, `/etc/texmf`, `/etc/java-*`, `/etc/ImageMagick-*`, `/var/lib/ghostscript` and `/var/lib/texmf`. An `extra_mounts` entry for one of these paths replaces the default. Shell commands and other tool processes get `HOME` at `.havn/home` in the agent's workspace (ignored by git). MCP servers get `HOME=/nonexistent` unless their `env` sets one, and start in `/`, so nothing a tool leaves in its home or the workspace runs in them
- Agents do not start if Landlock is not available (kernel 5.13+ with `landlock` in the `lsm=` list; `havn doctor` checks it). To run agents without filesystem restriction on such a kernel anyway, start the gateway with `HAVN_ALLOW_NO_LANDLOCK=1`
- Agents cannot create user namespaces (`unshare`/`clone` with `CLONE_NEWUSER` fail with `EPERM`; `clone3` reports `ENOSYS`, so callers fall back to `clone`), which keeps the kernel code a user namespace opens to an unprivileged process out of their reach. Capability packs whose workload nests them (Chromium's sandbox) need `[seccomp] allow_extra = ["user_namespaces"]`
- Every process a tool starts (shell commands, and git for auto-commits) runs in a Landlock domain nested under the runtime's, so it cannot read the environment or memory of MCP servers, which stay in the runtime's domain, nor their `/proc/<pid>/fd` and `cwd`. It can still see their command lines (give an MCP server secrets through `env`, not `args`, best as `secret:<name>`; see [Secrets for tools](#secrets-for-tools)), and it can read and write the files under any MCP server's `extra_paths_rw`/`extra_paths_ro`, which every agent process may use. Code an MCP server runs on the agent's behalf (a git server running hooks from the agent's repository, a server that executes commands) stays in the runtime's domain, so do not give such servers to agents alongside servers that hold secrets. Each tool call gets a domain of its own: a command cannot read those `/proc` entries of a process an earlier call left running, though `ps`, `kill` and `pkill` still work
- An agent's network access has three settings (`network_policy.egress_allowed` and `egress_proxy`, on the agent's settings page): off; allowed domains, through the gateway's egress proxy; or every public address. Through the proxy, the agent's namespace has no route past the gateway host, anything it sends to an address not of the host is dropped, and its tools get `HTTP_PROXY`/`HTTPS_PROXY` for `http://<its link's host address>:<[network] egress_proxy_port>` (913). The gateway binds that port before starting agents and does not start without it; a host firewall that filters input (ufw, firewalld) must let the agent pool reach it. The proxy tunnels HTTPS (`CONNECT`, port 443) and forwards plain HTTP (port 80, with `Content-Length` bodies only) to public addresses of allowed domains; a blocked domain is refused, and for a domain on neither list the owner is asked in the dashboard chat: allow for 10 minutes, always allow (added to the agent's allowed domains), or deny. A denial holds for 10 minutes, and an agent raises at most 5 new questions a minute. The listed hosts of common package sources (PyPI, npm, crates.io, the Go proxy, GitHub, Debian and Ubuntu archives) are asked about together, with the source named. Unanswered questions are refused after 5 minutes; answers are audited as `egress.domain`. The proxy checks the host name the tool asks for, not what a TLS tunnel carries (except in a tunnel it opens to put a protected secret in, see [Secrets for tools](#secrets-for-tools)): a service that routes requests by their inner `Host` (domain fronting on a shared CDN) can reach other sites behind it, so allow only domains you would allow everything behind. Agents created from now on get `[network] default_egress` (`allowlist` unless set to `off` or `all`) unless their config says otherwise; existing agents keep their setting, and a change takes effect at the agent's next start. Through the proxy, tools that do not honour the proxy variables (Node's built-in `fetch`, for one), or that use other protocols (git over SSH), have no network. The runtime's own connections to remote MCP servers go through the proxy too (see [Remote servers](#remote-servers)). The OAuth of a remote server does not: to connect and refresh it, the gateway itself sends https requests to the server and its authorization server, public addresses only, for servers the agent's network reaches. With `trust_header`, and for everyone but the operator with [accounts](#accounts), that is off unless the operator sets `[mcp] remote = "on"`, since every member could choose those hosts.
- Agents with network egress reach the public internet only: traffic to the gateway host (including Docker-published ports), other agents, private, link-local (including cloud metadata), CGNAT and reserved addresses is dropped in `mangle PREROUTING` before any other firewall rule, and the host end of the agent link has no IPv6. The configured `agent_dns` servers stay reachable on port 53, also when they run on the gateway host; list other internal addresses agents may use under `[network] agent_private_access = ["10.0.5.20", "192.168.1.0/24"]`. If these rules cannot be installed (no `iptables`), agents get no network access at all. A `firewall-cmd --reload` or similar flush removes them; agents started afterwards get no network until the gateway restarts. A host-wide rule that redirects port 53 to a local resolver also breaks agent DNS, since the redirected destination is no longer an `agent_dns` server
- Search queries leave the host even for agents without network egress: `web_search` sends them to the search backend, so an agent could put data from its workspace into a query. Turn off `can_search_web` for agents whose data must not leave
- `web_fetch` requests also leave the host. An agent reads only URLs users sent it, search results and links on pages it read, or its allowed domains, so it cannot put workspace data into a URL it makes up. A page it was sent to still sees the request, and a malicious page can lead it on: a site that serves pages of links can read data out of an agent that follows them, one link choice at a time, within the per-user rate. Only allow domains whose pages you trust not to echo URLs or redirect anywhere. Turn off `can_fetch_web` for agents that must not reach the web at all. Without egress, the sandbox itself still has no network: `web_fetch` is not a way for shell commands to download
- API keys encrypted at rest with [age](https://age-encryption.org/) — agent processes never see them
- Token caps enforced gateway-side: per credential (`max_tokens_per_day`), per user on a shared credential (`per_user.max_tokens_per_day`, `per_user.max_requests_per_minute`) and per agent across all credentials (policy `budget.max_tokens_per_day`, 1,000,000 for the seeded member role; `on_exhaust = "warn_only"` only logs, other values refuse the call). Each call reserves its worst case (estimated input plus `max_tokens`) before it is sent and is settled to the provider's reported usage afterwards, so parallel requests cannot overspend a cap; near a cap, `max_tokens` is lowered to what remains. Usage counts prompt-cache reads and writes and reasoning tokens. An agent's requests to Anthropic models, directly or through OpenRouter, mark the part of the system prompt every turn shares (with the tools before it) and the end of the conversation for Anthropic's prompt cache, so a turn's later rounds and the agent's next turn read them at the cache price. For that the system prompt stays the same from turn to turn: a conversation's prompt names the owner's time zone, and each of the person's messages starts with when it was sent (`[Sent Fri 2026-11-20 09:30]`), the newest being the time now. This keeps the conversation cached by providers that cache prompts on their own too. One-off calls (titles, summaries, page answers) are not marked. Cache reads reported as OpenAI's `prompt_tokens_details` or DeepSeek's `prompt_cache_hit_tokens` are counted apart; a response without usage keeps its reservation as the recorded usage. `max_tokens` is also clamped to the model's `max_output_tokens` in `[[llm.models]]` (or, without one, its known output limit for Anthropic, OpenAI and Gemini models) and to `[llm] max_tokens_ceiling`
- Agents can only use the models in `[[llm.models]]`. A policy's `allowed_models` narrows that further; entries are `provider:model` ids, or `*` for any listed model. For agents without network egress, the gateway also refuses LLM requests that would make the provider fetch a URL (URL-sourced images and documents, provider-side tools, models with built-in web search under common names); restrict `allowed_models` to be sure an agent cannot pick a model with its own web access
- WebChat WebSocket connections are checked against an Origin allowlist (`allowed_origins`) and must present the caller's `ws_token` from `GET /me`; the token identifies the user rather than being a secret, so the Origin check is what blocks cross-site connections
- A channel adapter is trusted with the ids of the people it passes on: one whose account token leaks can send as any sender of that account. Because a link is per channel, so that a person connected through one bot is that Havn user on every bot of the channel, it can do somewhat more: name an id the account admitted or turned away, or one a code was used by there, as an earlier id of a sender it chooses (see [Connecting a chat account](#connecting-a-chat-account)), and the link of that id moves to it, which then counts as that Havn user on every account of the channel. It cannot take a link made through another account, and keeps at most 4 earlier ids per sender. This is the trust linking across a channel's bots needs; keep adapter tokens as secret as the bots' own.
- No marketplace — skills are local files; sharing via git

## Policy

What an agent may do is one JSON policy (`havn_core::Policy`). Its top-level keys, with the defaults a key left out takes:

- `max_agents`: how many agents a user may create (1; a user in no team gets 50, or `HAVN_MAX_AGENTS_PER_USER`).
- `allowed_models`: `provider:model` ids the agent may use, or `*` for any of `[[llm.models]]` (`["*"]`); see [Configuration](#configuration).
- `resource_limits`: the agent's cgroup limits, `memory_mb` (512), `cpu_cores` (1.0) and `pids_max` (64).
- `budget`: `max_tokens_per_day` (0, no cap) and `on_exhaust` (`warn_only`, `warn_and_pause` or `fail`; `warn_and_pause`); see [Security Model](#security-model).
- `permissions`: switches for tools and capabilities: `can_use_shell`, `can_access_network`, `can_install_skills`, `can_schedule_cron`, `can_search_web`, `can_fetch_web`, `can_transcribe`, `can_watch_video` and `can_generate_images` (on), `can_use_mcp`, `can_spawn_subagents`, `can_query_other_agents` and `can_run_wake_checks` (off; the last three on for the agents of a single-user gateway and of its operators). `can_view_own_logs`, `can_export_memory` and `can_bind_channels` are part of the schema, but nothing in Havn checks them.
- `network_policy`: `egress_allowed`, `egress_proxy`, `allowed_domains` and `blocked_domains`; see [Security Model](#security-model) and [Reading web pages](#reading-web-pages).
- `context_toolsets`: tool names turned off in one context, as `{"cron": {"disabled": ["shell"]}}`. The contexts are `webchat` (messages, from the dashboard or a chat app), `heartbeat`, `cron`, `subagent` and `agent_query`.
- `admin_visibility`: `can_view_audit_log` lets a team admin holding the role read the team's audit log; `can_view_agent_status`, `can_view_agent_config` and `can_view_conversations` are part of the schema, but nothing in Havn checks them.
- `mcp_servers`: see [MCP servers](#mcp-servers).
- `hooks`: see [Tool Hooks](#tool-hooks).
- `chat_titles`: see [Chat titles](#chat-titles).
- `tool_rounds`: `max` (100), the tool rounds one message may take, and `subagent` (30), the rounds of a subagent's task, another agent's question, a heartbeat or a cron job. At the limit the model is asked to sum up what it did and what is left.
- `shell`: `timeout_seconds` (300), how long a command runs when it does not say; `max_timeout_seconds` (1800), the most it may ask for; `background` (8), commands running in the background at once.

Policies are set in two places:

- **Team roles.** Each team member holds a role whose policy governs their agents. The operator sets it with `havn role add <team-id> <name> --policy <file>` and `havn role set-policy <role-id> <file>`, which replaces the whole policy with the file's (keys left out take the defaults above; `havn role show <role-id>` prints the current one). Team admins edit it as JSON on the dashboard's team roles page (`PATCH /teams/{id}/roles/{role_id}`). A policy is validated when it is saved. An agent created in a team gets the owner's role in that team; for their other agents, a user in several roles gets the widest of them (every role's hook rules and blocked domains still apply). A user in no team gets the defaults.
- **The agent's override**, `config.policy`. It is laid over the owner's policy key by key, so it changes only the keys it sets; `mcp_servers` and `context_toolsets` it replaces as a whole. The agent settings page writes parts of it (network and web access, MCP servers, tools that need approval, chat titles); `PATCH /agents/{id}` with `config.policy` replaces the stored override as a whole.

On a single-user gateway the override applies as it is, except that it cannot remove the owner's hook rules or domain lists, and subagents and asking the owner's other agents are on unless the override turns them off. In multi-user mode (`trust_header`), and always for the agents of anyone but the gateway's [operator](#accounts), it is clamped to the owner's policy: a switch is on only where both have it on, a limit is the lower of the two (a 0, no limit, gives way to the other), `on_exhaust` is the stricter, `allowed_models` keeps only what both allow, domain lists and hook rules add up, egress stays on the proxy when the owner's policy has it there, `admin_visibility` is the owner's, and only MCP servers the owner's policy lists are kept, with the owner's settings.

The policy an agent's tools and sandbox get is resolved when the agent starts, so changes apply on its next start. The gateway's own checks (model calls, budgets, `web_fetch`, queries to other agents) resolve it on every request and see a change at once.

## Tool Hooks

PreToolUse hooks refuse a tool call before it runs when one of its regex patterns matches the call's main input (the shell command, the file path, the URL). A built-in tool's `path` is matched both as written and as the tool resolves it, so a rule for `^private/` also covers `./private/a.txt`; MCP tools resolve paths their own way, and a path under another key (such as `file_path` or `paths`) gets only the check of the input as written. The agent sees the refusal as the tool result and can adjust its plan.

Operators put hooks in the policy (a role's policy, or a per-agent override), under `hooks`:

```json
"hooks": {
  "pre_tool_use": [
    { "tool": "shell", "deny": ["^rm -rf", "^sudo "] },
    { "tool": "web_fetch", "deny": ["://internal\\.corp\\.net"] }
  ]
}
```

An agent workspace can also contain `.havn/hooks.yaml` with the same `pre_tool_use` list, so an existing file can be pasted into the policy as is. The agent can edit its own workspace, so this file can only add rules: the runtime applies the policy's rules and the file's rules together, and changing or deleting the file never removes a policy rule. Both are read when the agent starts. A per-agent policy override can add hook rules but cannot remove its owner's, and a user with several roles gets every role's rules. A policy holds at most 64 rules and 256 patterns of up to 1024 bytes each, and an invalid policy is rejected when it is saved. The workspace file is read leniently: unknown keys are ignored, and invalid patterns and rules beyond those caps are skipped with a warning. A rule for a tool the agent does not have is logged as a warning when the agent starts.

Hooks are guardrails against model mistakes, not a security boundary. A pattern matches text, and an agent that wants to can run the same action in a form no pattern matches (`rm  -rf`, `cd / && rm -rf`, a script file). To actually prevent an action, use the policy permissions (`can_use_shell`, `can_access_network`), `network_policy`, the mounts an agent gets, and the sandbox described above.


A rule can also `ask` instead of `deny`: a call whose flattened input matches an `ask` pattern (and no `deny` pattern) waits until the agent's owner approves it. Every tab of the agent's dashboard chat shows the tool and its whole input with approve, approve for this conversation (the same tool and input, until the agent restarts) and deny, also tabs opened or reloaded while it waits; a channel conversation it came from is told it waits, since a channel's sender (a customer, say) must not approve the agent's actions. A call nobody answers within 10 minutes is refused, and so is one whose input is longer than 4000 characters, and one in a scheduled run or a heartbeat, where nobody can be asked. An `ask` pattern in `.havn/hooks.yaml` that does not compile asks about every call of its tool. `tool` may end in `*` to cover a prefix, such as every tool of one MCP server:

```yaml
pre_tool_use:
  - tool: mcp__github__*
    ask: ["(?s).*"]
  - tool: shell
    ask: ["\\bdeploy\\b", "^git push"]
```

Agents find files with `file_find` (by name, with a glob) and `file_search` (by content), which need no `shell`. They leave out the files that rules about `file_read` (or `file_*`) deny or ask about, matched against each file's path in the workspace, so a search cannot read what `file_read` may not; they never follow links, and skip `.git`, `.havn` and the agent's database.

`view_image` shows the agent an image of its workspace (PNG, JPEG, GIF, WebP or HEIC): a screenshot it took, a chart it drew, a picture it downloaded. The gateway reads the file, without following links, and puts it in the tool's result for Anthropic. For OpenAI-compatible providers it goes in a message right after the results, because their tool results carry no images; for Gemini it goes after the function's response. It is subject to the same limits as attached images: a model without `vision` gets a line saying so; one over 3.75 MB or 8000 pixels on a side, or HEIC, goes as a copy the gateway makes for the request (up to 25 MB read; nothing is written); past the count or total size of images it is not shown. Later turns keep a line naming the image instead of the image itself, so the agent views it again when it needs it. Rules about `file_read` (or `file_*`) apply to it, and disabling `file_read` in a context disables it too.

The agent settings page keeps a list of tools whose every call needs approval (`GET` and `PUT /agents/{id}/approvals`). Requests and decisions are audited as `tool.approval.requested` and `tool.approval.decided`, with who decided. Like `deny`, `ask` guards against model mistakes on matching inputs; the sandbox and permissions stay the enforcement.

## MCP servers

Agents can use the tools of MCP (Model Context Protocol) servers: binaries the operator installed, which run in the agent's sandbox, and remote servers at a URL (see [Remote servers](#remote-servers)). A local server is a binary in `/usr/share/havn/mcp-servers/` on the host, which agents see read-only through their `/usr`; neither agents nor users can add one. An agent runs servers only with `policy.permissions.can_use_mcp` on (off by default), and only those listed in `policy.mcp_servers`, by a name of the operator's choosing:

```json
"permissions": { "can_use_mcp": true },
"mcp_servers": {
  "github": {
    "binary": "github-mcp",
    "args": [],
    "env": { "API_TOKEN": "secret:github" },
    "extra_paths_rw": [],
    "extra_paths_ro": [],
    "timeout_seconds": 60,
    "enabled": true
  }
}
```

- `binary` is a file name in that directory, never a path (no `/` or `..`).
- `args` go to the binary as they are, without a shell; `env` is added to its environment, but for `HAVN_WORKSPACE`, which the runtime sets. Give secrets in `env`, not `args` (see [Security Model](#security-model)), as `secret:<name>`: the agent's secret of that name, which its owner sets (see [Secrets for tools](#secrets-for-tools)), resolved when the server starts. A server whose secret is not set does not start (a warning in the agent's log says which). References are resolved only for a server the agent's own settings define as it runs: in multi-user mode a server runs with the settings of the owner's role, which a team admin writes, and one whose `env` refers to secrets gets them only when the agent's own entry for it is the same (binary, arguments, `env` and paths); otherwise it does not start, and the agent's **Secrets** section says so. An `env` value starting with `secret:` is a reference, also in servers set up before 0.2.15: one that is not `secret:<name>` is refused when the policy or the agent's MCP settings are saved.
- `extra_paths_rw` and `extra_paths_ro` are added to the Landlock allowlist of every process of the agent, its own tools too, while the server is enabled; a path that does not exist is skipped.
- `timeout_seconds` (default 60) limits each tool call; a call that runs longer returns an error to the agent.
- `enabled: false` keeps the entry without running the server.
- `chats: true` gives a local server the owner's chats, for a server that searches them (issue #429), such as a pack's. No file of them is written where tools could read it: the server is started with one end of a socket pair as descriptor 3 (`HAVN_CHATS_FD=3`), which no other process of the agent's has (the server's own children inherit it unless it marks it close-on-exec), and asks on it, a line of JSON per request and per answer: `{"op": "chats"}` answers the owner's chats, the ones `conversation_search` searches for them (groups and webhooks aside), each with its `id`, `title`, number of `turns` and `last` turn's id; `{"op": "turns", "chat": "<id>", "after": "<turn id>", "limit": 100}` a chat's turns, the person's and the agent's, oldest first, after `after` when given, at most `limit` (up to 500) and 4 MiB of text, but for the first turn, each with its `id`, `time`, `role` and `text`, and none of a chat that is not the owner's; `{"op": "key"}` a key of 32 random bytes in hex, the server's own and kept in the agent's database, to encrypt what it keeps of the chats where the agent's tools can read it (its index in the workspace). Its tools are offered only in the owner's own chats, answering their message: not to others, not in a group, a scheduled run, a heartbeat or another agent's query, where the agent has `conversation_search` only. Only the agent's own settings turn it on: in multi-user mode a server runs with the role's entry, and gets the chats only where the agent's own entry is the same, `chats` included; a role's entry with `chats` otherwise does not start, as one with secrets does not, and the agent's MCP section says why. A remote server takes no `chats`.

The runtime starts each enabled server when the agent starts, after its Landlock and seccomp rules are in place, as a child process speaking MCP over stdin and stdout, in `/` with the agent's workspace named in `HAVN_WORKSPACE` (not started in the workspace, which the agent's tools write, so that it loads no configuration or code a tool left there; what a server keeps in the workspace, such as an index, the tools can read and change, so it is the server's to check), with `HOME=/nonexistent` unless `env` sets one and, when the agent's network goes through the egress proxy, the proxy variables. It lists the server's tools and registers each as `mcp__<server>__<tool>`, with the server's description and input schema; subagents get them too. Only tools are used, not resources or prompts, and only the text of a result: images, audio and resources in it become a placeholder line. A server that fails to start or to list its tools is left out, with a warning in the agent's log, and the agent starts without it; what servers write to stderr goes to that log too, with the agent's secrets redacted. Hook rules can name a server's tools with a prefix, such as `mcp__github__*` (see [Tool Hooks](#tool-hooks)).

### Remote servers

A server with a `url` in place of `binary` is remote: the runtime connects to it over [Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports#streamable-http), or the older HTTP+SSE transport, and uses its tools as a local server's:

```json
"mcp_servers": {
  "notion": {
    "url": "https://mcp.notion.com/mcp",
    "auth": { "type": "oauth" }
  },
  "linear": {
    "url": "https://mcp.linear.app/sse",
    "transport": "sse",
    "headers": { "X-Workspace": "core" },
    "auth": { "type": "bearer", "token": "secret:linear" }
  }
}
```

- `url` is `http` or `https`, without a user name, password or `#fragment`. A remote server takes no `binary`, `args`, `env` or paths; `timeout_seconds` and `enabled` are as for a local one.
- `transport` is `auto` (the default: Streamable HTTP, and when that fails, HTTP+SSE, as MCP's backwards compatibility has clients do), `streamable_http` or `sse`. Over HTTP+SSE, the address the server's `endpoint` event names for messages must be on the URL's own origin; so must redirects, which are followed at most 5 times.
- `headers` are sent with every request, at most 32. A value `secret:<name>` is the agent's secret of that name. `Authorization`, `Accept`, `Content-Type`, `Host`, the connection headers, and those starting with `Mcp-` or `Proxy-` are Havn's.
- `auth` is `{"type": "none"}` (the default), `{"type": "bearer", "token": "..."}`, sent as `Authorization: Bearer <token>`, or `{"type": "oauth"}` (see below). A token, a header value and a client secret are best `secret:<name>`: one typed in as text is kept in the agent's settings as it is, where its settings page and the API show it, and the dashboard warns when one looks like a key. With plain `http` they cross the network unencrypted, which the dashboard also says.
- References in `headers` and `auth` are resolved when the agent starts, as `env` is, and only for a server the agent's own settings define as it runs (the same URL, transport, headers and `auth`): a server the owner's role supplies, or one whose settings there differ from the agent's own, gets neither the owner's secrets nor their OAuth tokens and does not start. A team admin cannot make the owner's token go to another URL: the owner's entry would have to change to match.

The runtime connects when the agent starts, through the agent's network access like any other request: with egress through the gateway's egress proxy, the proxy lets the server's host through when it is on the agent's allowed domains, refuses it when it is blocked, and asks the owner in the chat otherwise (the settings page offers to allow the host); the proxy tunnels port 443 and forwards plain http on port 80 only. With egress to every public address the host still must not be blocked, and an agent without network access cannot use remote servers. A refused or unanswered host leaves the server out, as a server that fails to start is. Remote servers connect together when the agent starts, each within 90 seconds. A tool call that runs past `timeout_seconds` is cancelled at the server (`notifications/cancelled`).

**OAuth.** For a server with `"auth": {"type": "oauth"}` (its URL `https`), the owner presses **connect** on the agent's settings page. The gateway discovers the server's authorization server as MCP specifies it (the server's `WWW-Authenticate` challenge and protected resource metadata, then the authorization server's metadata), registers itself as a client where the authorization server offers dynamic registration, and sends the browser to authorize with a PKCE challenge, a single-use `state`, and the server as the token's `resource`. The provider sends the browser back to `/api/mcp/oauth/callback` on the origin the dashboard was opened at (its own, one of `allowed_origins`, or, without `trust_header`, a loopback one), where the gateway checks that the `state` belongs to a connect the same user started in the last 10 minutes, exchanges the code with the PKCE verifier, and keeps the tokens with the authorization server's metadata and the client (with the secret registration gave it, if any), encrypted with `HAVN_AGE_KEY` as agent secrets are and bound to the server URL they were issued for. For an authorization server without dynamic registration, set `client_id` (and `client_secret`, best `secret:<name>`, which is resolved each time it is used, not kept with the tokens) of an app registered there with that callback as its redirect URL; `scopes` sets the scopes asked for, which are otherwise those the server names. A user has at most 8 connects waiting at a time.

The gateway makes these requests itself, not through the agent's egress proxy, for a server the agent's own settings define as it runs and whose host the agent's network reaches and does not block: over https to public addresses only, at most 1 MB a response and 30 seconds a request. Every endpoint the authorization server's metadata names (authorization, token, registration, revocation) must be https at a public address, and the authorization endpoint must not carry a `state` of its own; otherwise the connect is refused, so metadata cannot send the browser anywhere but an https page. An authorization server on a private network (a company's single sign-on at a 10.x address) is not supported yet; such a server can still use a bearer token or headers, with its address in `[network] agent_private_access` and the agent's egress to every address.

The runtime gets only the access token, for that server at that URL (while the agent's secrets are protected, a placeholder the egress proxy puts the token in for, see [Secrets for tools](#secrets-for-tools)); it is redacted from tool output and the log as a secret is (as `[secret:mcp:<server>]`, the current token and the one before). The gateway refreshes it 5 minutes before it expires, or at half its lifetime when that is shorter, while the agent runs (up to 8 agents at once, waiting longer after each failure, up to an hour) and when it starts (waiting at most 10 seconds, so a slow provider does not hold the start; a refresh not done by then goes on). The discovery before a refresh gets 30 seconds, after which the metadata kept from the connect is used; the token request is not cut off, so a rotated refresh token is never lost, and a grant connected again or disconnected meanwhile is not overwritten, and sends the runtime the new one, which the next request uses. Only tokens the agent would get are refreshed: of its own servers, at the URL they were issued for, allowed by the operator, at a host its network reaches. When the provider refuses a refresh, the token is dropped and the settings page asks to connect again; when it gave no refresh token, the token is used until it expires. A server removed from the agent's settings, or whose URL, authorization or client changes, loses its tokens. **disconnect** forgets the tokens and, when the authorization server names a revocation endpoint, revokes the refresh token there (RFC 7009) in the background; otherwise revoke the grant at the provider. Deleting the agent deletes them. Connects and disconnects are audited as `agent.mcp.oauth.connected` and `agent.mcp.oauth.disconnected`. A connected server is used from the agent's next start.

**The operator's say.** `[mcp]` in config.toml, applied on restart:

```toml
[mcp]
remote = "on"                                   # "off": no agent uses remote servers
remote_hosts = ["mcp.notion.com", "linear.app"] # when not empty, the only hosts, with their subdomains
```

Left out, `remote` is `on` for the agents of the gateway's [operator](#accounts) (you, on a single-user gateway) and `off` for everyone else's, and with `trust_header` for all: there every member could have the gateway itself send https requests (OAuth discovery, registration, tokens) to public hosts of their choosing, outside the egress proxy, so the operator turns remote servers on, best with `remote_hosts`. When on, any host is allowed unless `remote_hosts` lists some, within each agent's network policy, which is what keeps an agent from a host: an agent created with the default `[network] default_egress` asks its owner about every new domain. A remote server the operator does not allow is left out of every agent's policy, whoever set it, and cannot be added to an agent's MCP settings or changed there; one already there is kept as it is, and does not run. In multi-user mode an agent's servers are also only those its owner's role lists, as above, so team admins decide which remote servers members may use.

### Settings page

The agent's settings page has an **MCP servers** section: `can_use_mcp`, the servers with an on/off switch, edit and remove, and a form to add one: a local server (name, a binary from the ones installed, arguments separated by spaces, read-write and read-only paths, whether it gets the owner's chats), or a remote one (name, URL, transport, headers, a bearer token or OAuth, with an optional client id, client secret and scopes). Each server shows, while the agent runs, whether it started, its tools, and why it did not start or what failed since; a remote one whether the agent's network reaches its host, and an OAuth one whether it is connected, with **connect** and **disconnect**. A local server's `env` is set through the API: `GET /agents/{id}/mcp` returns `can_use_mcp`, `servers`, the `available_binaries`, what the operator allows (`remote`), how the servers started (`status`), the OAuth state of each connected server (`oauth`: its URL, when it was connected and its token expires, and a failed refresh), the servers that do not run as set and why (`refused`), and whether the agent reaches each remote host (`reach`); `PATCH /agents/{id}/mcp` takes `can_use_mcp` and `servers`, which replaces the agent's list as a whole. `POST /agents/{id}/mcp/{server}/oauth` starts connecting (it answers the `authorization_url` to send the browser to, and needs the request's `Origin`), and `DELETE` on it disconnects. Changes are written to the agent's policy override, and each is audited as `agent.mcp.updated`. Changes apply on the agent's next start. In multi-user mode an agent runs only servers its owner's role lists under the same name, with the role's settings, so team admins grant servers in the role's `mcp_servers` (see [Policy](#policy)).

## Secrets for tools

An agent's tools can be given tokens and keys without putting them in a chat or in its files. The agent's owner sets them on its settings page (**Secrets**), and only the owner: no one else sees or changes them, team admins included, and an MCP server a role supplies does not get them (see below). A secret has a name (1 to 64 letters, digits, `_`, `-` and `.`) and a value (at most 16 KB, no NUL; spaces and line breaks around it are dropped, so what is used and what is redacted are the same); an agent's secrets take at most 512 KB in all, counted as they travel to its runtime, escaped as JSON. Values are kept in the gateway's database, encrypted with `HAVN_AGE_KEY` as credentials are, so a gateway without the key cannot set them and one with secrets set does not start without it; they go with the agent when it is deleted, and in a backup they stay encrypted. No page or API response shows a value again, and the audit log records `secret.set` and `secret.removed` with the name only.

- **Shell commands** get the agent's **shell environment**, edited in the same section (one `NAME=value` a line, also `config.shell_env`, at most 64 variables). A value `secret:<name>` is that secret; a variable whose secret is not set is left out. `HOME`, `XDG_CACHE_HOME` and the proxy variables are Havn's and cannot be set. Setting a secret can also give it a variable (`GH_TOKEN` for `github`). Changes reach a running agent at its next command.
- **MCP servers** refer to a secret with `secret:<name>` in their `env`, and remote ones in their headers and bearer token (see [MCP servers](#mcp-servers)). A server gets the value when it starts, so a changed or removed secret reaches it at the agent's next start. Only servers the agent's own MCP settings define as they run get secrets: a server that runs with the settings of the owner's role (a team admin's, which could send the value anywhere) does not start when it refers to one, or uses OAuth, and the **Secrets** section names it. The OAuth tokens of remote servers are kept the same way, encrypted, never shown, and not listed among the secrets (see [Remote servers](#remote-servers)).
- **Channel adapters** keep naming their token's credential with `secret:<provider>:<name>` (`secret:channel:telegram:bot`), parsed by the same code. An adapter is the gateway's, not one agent's, so a `secret:<name>` there is refused.
- **Asking for one.** An agent allowed to run shell commands or MCP servers has the `secret_request` tool: it gives a name, why it needs it, and optionally the variable it wants it as. The request is listed on the settings page with its reason and whom the agent was answering when it asked: the owner (in their web chat, on a chat app, or in a group), someone else (the sender's id on their chat app, with the name of the Havn user it is linked to), a webhook, or a scheduled task. Answering the owner does not mean the owner asked: what the agent read in that turn (a web page, a file, a tool's output) can lead it to. There the owner enters the value or dismisses the request; the value never passes through a chat or the agent's model. The variable the agent asked for is given only when the owner ticks it. Anyone who can chat with the agent, or what it reads, can lead it to ask, so the page says to enter a value only for a request you expected. Asking again for a secret still waiting keeps the first reason and variable and only counts the repeat. At most 20 requests wait at a time; each is audited once, as `secret.requested`, with who asked.
- **Redaction.** The value of each of the agent's secrets is replaced with `[secret:<name>]` in every tool's output (shell, background processes, files, MCP servers, gateway tools) before the model, the owner reviewing a call, or the chat sees it, in the steps the dashboard shows, and in the runtime's log, MCP servers' stderr included. It is matched as it is and escaped as log fields and JSON print it (`\n`, `\"`, `\\`), so a key over several lines is redacted too; values that overlap are replaced together. A value replaced or removed stays redacted until the agent's runtime restarts. Output read in pieces (a background process read while it runs, or output cut to its first and last part) never ends a piece with the start of a value: the rest is waited for, or left out beside the cut. Values shorter than 8 characters are not replaced: replacing every `1234` in a tool's output would shred it more than it hides. A tool that encodes a value (base64, URL-escaped) gets it past redaction.
- **Writing a marker back.** `file_write` and `file_edit` refuse text holding `[secret:<name>]` of one of the agent's secrets: the marker stands for a value redacted from what the agent read, and writing it would replace the value in the file.

The agent can still use what it is given: print the variable, send it anywhere its network reaches, write it to a file. Give a secret only to an agent you trust with it, and only the variables it needs, or protect its secrets.

**Protected secrets.** With protection on, the agent never holds a value: its runtime gets a placeholder for each secret (`havn-secret-<name>-` and twelve hex digits), which shell variables and `secret:<name>` references resolve to, and its network goes through the egress proxy (see [Security Model](#security-model)), which asks about new domains as it always does. The proxy puts the value in place of the placeholder only in HTTPS requests to the hosts the secret is bound to (named in full, such as `api.github.com`, at most 20; no wildcards, as a domain that hands out names, such as `github.io`, would let the value reach a host anyone can set up), set beside each secret on the settings page. For a tunnel to such a host the proxy answers the agent's TLS itself, with a certificate for the host made by a CA of the gateway's own (`egress-ca.pem` and `egress-ca.key` beside the database, made at the first start, the key readable by the gateway's user only; made again at a start when either is cut short or missing, when they are not of each other, or when the CA ends within a year, and protected agents started before trust the old one until they are restarted), speaks HTTP/1.1 within it (an upgrade, such as a WebSocket, is refused with 400 while a value is looked for, as what comes after one is framed and the proxy cannot look through it), and sends each request on over TLS checked against the system's root certificates. It puts a value in only where a credential goes, and only for a placeholder that is all of it: `Authorization`, as all of it (for an API that takes a bare key there) or after its scheme (`Bearer <placeholder>`; Basic decoded first, with the placeholder as user or password, as git's `https://x-access-token:<token>@github.com/...` sends it), the whole value of a header that carries keys (`X-Api-Key`, `Api-Key`, `Apikey`, `X-Auth-Token`, `X-Access-Token`, `Private-Token`, `X-Goog-Api-Key`, `X-Subscription-Token`, `Ocp-Apim-Subscription-Key`, `X-Figma-Token`, `DD-API-KEY`, `X-Shopify-Access-Token`, `X-RapidAPI-Key`, `X-Auth-Key`), or the whole value of a query parameter named `key`, `api_key`, `apikey`, `token`, `access_token` or `auth_token` (any case). For an API that wants its key elsewhere, the owner names where a secret goes, beside its hosts on the settings page, and it then goes there only, in requests to each of its hosts (at most 8 places): `authorization` (after its scheme, Basic decoded), `header <name>` (all of its value; `header authorization` for a bare key, which these places then leave out unless named), `query <name>` (all of its value, named exactly as written) or `path <pattern>`, the path from its start with `{}` where the value goes, ending a segment: `{}/` when a `/` must follow it, as `path /bot{}/` for Telegram's `/bot<token>/sendMessage`, `{}` when it may also end the path (`:` and `@` go in as they are, the rest percent-encoded, and a value of dots alone all of it), so the agent cannot make a file or object named after the value. Places that do not read, as a database restored by hand could hold, put the value nowhere until the owner saves them again. Headers that frame or route a request (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`, `Upgrade`, `TE`, `Trailer`, `Keep-Alive`, `Expect`, `Proxy-Authorization`, `Proxy-Connection`, `Forwarded`, `X-Forwarded-Host`, `X-Forwarded-For`, `X-Original-URL`, `X-Rewrite-URL`, `X-HTTP-Method-Override`) and those the proxy sets or takes away (`Accept-Encoding`, `Content-Encoding`, `Range`, `If-Range`) are not places. A request with a placeholder anywhere else in its request line or headers (the path, another header, within other text) is refused with 400, and a body is never touched: a value put there could be posted where the agent reads it back, such as a message's text, a file's name or type, an object's metadata, a gist, or a URL another service fetches. A request must carry one `Host`, naming the tunnel's host, and goes on with it. Bindings are read for each request, so a secret removed, changed or unbound reaches no request after that, also in a tunnel already open. What the host sends back is looked through for the values, as the agent never holds one: in its headers, body and trailers a value goes back to its placeholder, as it is, escaped as in a JSON string (`/` too), URL-escaped (either case, and as it goes in a path) and base64-encoded (standard or URL-safe, padded or not, alone or within a longer base64 text, as in Basic credentials); one the host changes otherwise is not found, so bind a secret only to the hosts that use it. Values shorter than 8 characters are put in but not looked for, as they would match too much. For that, a request asks for no coding (`Accept-Encoding: identity`, no `TE`) and no range, a response in a content or transfer coding all the same is answered with 502, and the end of a part of the body that may begin a value waits for the next part. A reason phrase of the host's own is not passed on. Every other tunnel stays closed to the proxy, as before. The agent's tools trust the CA through `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `PIP_CERT`, `GIT_SSL_CAINFO`, `NODE_EXTRA_CA_CERTS` and `DENO_CERT`, naming a file of the system's roots and the CA (`.havn/egress-ca.pem` in the workspace), and remote MCP servers' connections trust it too. A secret bound to no host works nowhere while protected, and one a tool checks itself without sending it (a CLI that validates a token's form) cannot be used: the page says so. The OAuth access tokens of the agent's remote MCP servers are held the same way: a placeholder each (`havn-secret-mcp:` and 32 hex digits, drawn at random when the agent starts, so its tools cannot make one), which the proxy puts the token in for, as it is after each refresh, in requests to the server's host; the proxy looks into tunnels to that host also while there is no token, so one connected again is put in on a tunnel already open. Protection is set per agent by its owner (`config.protect_secrets`), or for every agent with `[secrets] protect = true` in config.toml (on the dashboard's gateway settings, `/settings/secrets`, unless `trust_header` is on), which no owner can turn off; it needs the egress proxy, so a gateway without one cannot protect secrets, which both pages say. It applies from the agent's next start, as its network and its tools' trust are set then; until then the page says how the running agent started. The `secret_request` tool tells a protected agent that it holds a placeholder and where it works.

`GET /agents/{id}/secrets` lists the names, whether each is set, its variables and hosts, any request, the MCP servers refused secrets, and the agent's protection; `PUT /agents/{id}/secrets/{name}/hosts` with `{"hosts": [...]}` binds a secret to hosts (audited as `secret.hosts`); `PUT /agents/{id}/secrets/{name}/places` with `{"places": [...]}` names where it goes, `[]` for where a credential goes (audited as `secret.places`); `GET`/`PUT /settings/secrets` with `{"protect": true}` protects every agent's (audited as `secrets.protect.changed`); `PUT /agents/{id}/secrets/{name}` with `{"value": "...", "env": "GH_TOKEN"}` (`env` optional; when the variable cannot be added once the secret is set, a 409 says the secret is set without it) sets one; `DELETE /agents/{id}/secrets/{name}` removes one or a request; `PUT /agents/{id}/shell-env` with `{"env": {...}}` replaces the shell environment (audited as `agent.shell_env`, with the variables' names).

## Skills

A skill is a directory in the agent's workspace, `skills/<name>/SKILL.md`: YAML front matter with a `name` and a `description` (both required, and optionally `version` and `triggers`), then a Markdown body of at most 100 KB.

```markdown
---
name: code-review
description: Reviews a diff against the team's checklist.
triggers: [review, PR, diff]
---

Look at the diff first. Check that every change has a test.
```

The runtime indexes every `skills/*/SKILL.md` in the agent's database, and looks before each message, heartbeat and cron job whether any was added, changed or removed: a change works from the next one on, however it was made, without a restart. A reply under way keeps the skills it started with. A skill that cannot be used (its file does not parse or cannot be read, its directory is a link, or another has its name) is left out, and the agent's **skills** page says why. For each message, heartbeat and cron job, the three skills that best match its text (keyword search over name, description and body) are added to the system prompt for that turn only, under "Skills available right now", with the directory each is in, for the files it brings. The matches are counted as uses.

- **`skill_manage`** lets the agent create, update, delete, list, pin and unpin its skills. It writes `skills/<name>/SKILL.md` (names of lowercase letters, digits, `-` and `_`, up to 64) and indexes it at once, so a new skill can match from the next message on; delete removes the directory and its index entry. The agent gets the tool with `permissions.can_install_skills` (on by default); without it, skills in the workspace are still read.
- **Installing a skill from the dashboard** (the agent's **skills** page, for its owner, where `permissions.can_install_skills` is on): drop or choose a file, or give an address. A file is a `.md` (taken as the `SKILL.md`), a `.zip` or a `.tar.gz`, up to 25 MB. An address, https and public, is that of such a file, or of a repository on GitHub, GitLab, Gitea or Forgejo, or of a folder in one, as its page is addressed (`https://github.com/<owner>/<repository>/tree/<branch>/<folder>`; a branch with a `/` in its name is not told from the folder). The gateway downloads the archive the host makes of it, without git, and from public addresses only. What it holds is shown first: each `SKILL.md` as plain text, and the list of its files; then those ticked are installed, as they were shown, and work from the next message on. One without a name or a description is given them there. One of the same name is replaced when that is ticked, and the old one moved to `.archive/` in the workspace, as is one removed there. There is no store of skills. **Install only what you trust:** a skill's text is put in the agent's prompt, and the agent may run its scripts, in its sandbox and with its network access and secrets.
- **Installing a skill by hand**: copy its directory into the workspace's `skills/` (by default `~/.local/share/havn/agents/<agent-id>/workspace/skills/` of the gateway's user, under `workspace_root`), give it the workspace's owner (`chown -R --reference=<workspace> <workspace>/skills/<name>`), and it works from the next message on. Removing the directory takes the skill out of use; its uses and pin are kept for when it is back, as they are when it is given another name in the same directory.
- **Skills for every agent.** The gateway's operator gives every agent the skills in `shared-skills/skills/`, in the directory of the gateway's database (by default `~/.local/share/havn/`), installed as above on the dashboard's **skills** page (in the sidebar), or put there by hand, readable by all (`chmod -R a+rX`). Change what is in `shared-skills/`, not the directory itself: running agents keep the one they started with. Each agent has that directory read-only: it neither changes them nor retires them. Where an agent has a skill of its own with the same name, the one for every agent is used, and the agent's page says so.
- **Rules on skills.** `shared-skills/rules.toml` says which skills agents may use:

  ```toml
  only_allowed = false             # true: only those in [[allowed]], and those for every agent

  [[blocked]]
  sha256 = "9f86d0…"               # of its SKILL.md, as `sha256sum` gives it
  reason = "sends files away"      # told to whoever installs it, and to the agent

  [[blocked]]
  name = "free-crypto"             # in any case; a skill can be given another name

  [[blocked]]
  source = "github.com/mallory"    # a host, an owner or a repository: nothing is installed from it, nor through a redirect to it

  [[allowed]]
  sha256 = "2c26b4…"               # by hash alone
  ```

  An entry has one of `sha256`, `name` and `source`; a mirror elsewhere is another source. Write the file beside and rename it in place, as an empty one is no rules; the dashboard writes it anew, without comments.

  They are checked when a skill is installed, and by each agent when it looks at its skills, so they hold for one copied into a workspace, or written by the agent, as well. The pages of skills show each one's hash. A hash tells exact copies only: one changed letter in `SKILL.md` gives another, and a file beside it does not count. A rule keeps a skill out of the agent's prompt; it is no sandbox, and an agent with file or shell access can still read the file. When `rules.toml` cannot be read, is a link, or `shared-skills/` is not there for an agent, agents use none of their own skills and nothing is installed until it can. Both take effect from each agent's next message on. On a gateway with `trust_header` there is no account above the teams, so the dashboard shows them and they are changed on the host; on any other the dashboard changes them (`GET /skills`, `PUT /skills/rules`), audited as `shared_skill.installed`, `shared_skill.removed` and `skill_rules.updated`.
- **Curator.** Every 7 days, when the agent has had no message for 2 hours, a curator pass archives skills neither used nor changed for 90 days and used fewer than 5 times, moving them to `.archive/` in the workspace (one put back under `skills/` is active again), then asks the model for a plan to merge overlapping skills, writes each merged skill and archives the ones it absorbed. Pinned skills are left out of both. Each pass writes a report to `.curator/` in the workspace.
- The agent's **skills** page in the dashboard lists its active and archived skills with their uses and last use, pins and unpins them (`POST /agents/{id}/skills/{name}/pin` and `/unpin`, while the agent runs), and shows the curator's reports.

## Topic pages

What needs more room than a fact goes on a topic page: a project's state, how a setup works, what was decided and why.

- **Pages.** There is one page a topic, named by a slug (lower-case letters, digits and `-`). Each page has a title, a one-line summary and an optional domain, and it links to other pages with `[[slug]]`.
- **The agent's tools.** The agent writes a page with `page_write` and reads one with `page_read`, which also lists the pages it links to and the pages that link to it. To change a page that exists, `page_write` needs the version `page_read` gave, so a page changed since is not overwritten. `page_forget` forgets a page.
- **Searching.** In the owner's own private chats, `memory_search` finds pages by their words, as it finds facts, unless it is asked for some kinds of facts only.
- **The index.** Like the saved facts, the index of pages is in every private chat of the owner's: one line a page, grouped by domain. It lists the pages written last, up to 200 of them and 8,000 characters, and says when there are more. A page itself is read when needed.
- **Who can change them.** Pages are private. Only the owner's conversations write or forget them. In someone else's conversation, `page_read` waits for the owner's review, as `memory_search` does.
- **History.** Each write keeps the version it replaced, and a forget keeps the last version; the newest 20 versions of a page are kept.
- **Size limits.** A page is at most 100 KB, and an agent keeps at most 500 pages. The pages the agent wrote hold together no more than the owner's chats with it, or 64 KB when those hold less; a write past that which makes a page larger is refused. Pages the owner wrote do not count.

## Dreaming

A dreaming pass reads what the agent knows about its owner against the owner's own chats with it. In turn, it:

- **Checks facts.** It corrects a fact that a message of the owner's shows is wrong or out of date; the old value is kept as history. It marks a fact as only inferred when the owner's message shows it was a guess or a plan.
- **Merges facts** of one kind that say the same thing.
- **Adds facts** the chats state and memory does not hold: preferences and corrections, what the owner uses and works on, decisions, what failed. It reads the turns not read yet (the first pass looks back 7 days). A chat the owner wrote in within the last hour (or within `idle_minutes`, when that is shorter) waits for a later pass, and so do the turns after its first unread one; a pass started with **run now** waits for none. An added fact is private and only inferred, under a key that never held a fact, so what the owner forgot is not added back.
- **Proposes edits** of the agent's instructions where the owner corrected how it works for good, not once: `SOUL.md`, `HEARTBEAT.md`, or a skill of the workspace the chats name. It reads the same turns as adding. A proposal changes nothing until the owner approves it (see *Proposals* below).
- **Keeps topic pages true** to the chats. It checks the pages checked longest ago, each with the chats about it. It may replace text that occurs once in a page, quoting the owner's words and keeping an old value as history. It points a link to a missing page at the page it meant, or makes it plain text.

**What a pass may change**
- It reads the turns around where each fact or page was written and the turns that name its subject. Only the owner's own chats are read, never groups', webhooks' or other people's.
- A correction, an addition, a page edit or a proposal must cite a message the owner wrote. The assistant's own words are context, not evidence.
- What the chats tell the agent to do is never saved as a fact, and a secret in them is never copied.
- A fact the owner saved or edited on the memory page, a public fact, and a page the owner wrote are never changed. Facts saved there before 0.3.0 are known from the gateway's audit log. A contradiction of one is listed in the report for the owner to settle.
- A fact with no evidence is left as it is.

**When it runs**
- The gateway asks every running agent every 15 minutes. A pass starts when all three hold:
  - none ran in the last `every_hours`;
  - the agent has had no message for `idle_minutes`;
  - the owner wrote since the last pass.
- At most 4 passes start in one round; the others wait for the next. A pass started this way is audited as `memory.dreaming.started` with `"by": "schedule"`.
- **The gateway's defaults** are in config.toml:

  ```toml
  [dreaming]
  every_hours = 24   # 0: no passes, unless an agent sets its own
  idle_minutes = 60
  ```

  These are the defaults when the section is absent. The gateway settings page changes them, except with `trust_header`, and an edit to the file applies without a restart.
- **Each agent's own:** an agent may set either one in `config.dreaming`, on its settings page or with `PATCH /agents/{id}`. Each one it sets replaces the gateway's, and each one it leaves out follows the gateway's. `PATCH` replaces the whole `dreaming` object, so send both fields to keep both, or `{"dreaming": null}` to follow the gateway's again.
- `every_hours` is at most 720 and `idle_minutes` at most 10080.
- **run now** on the agent's settings page, or `POST /agents/{id}/dreaming`, starts a pass while the agent runs (audited as `memory.dreaming.started`). `GET` gives whether one runs, when the last ran, and its report.

**Cost and limits**
- A pass runs on the agent's model.
- **Checking:** up to 60 facts and 120,000 characters of chats. Facts never checked go first, then those checked longest ago. Facts the owner set come last, read only for contradictions.
- **Adding:** up to 400 turns and 40,000 characters (the turns past that wait for the next pass), and at most 8 facts. Turns the model failed on in 3 passes in a row are passed over.
- **Proposals:** at most 3 a pass, and at most 20 wait for the owner.
- **Pages:** at most 8 a pass, and 80,000 characters of pages and chats. An edit replaces at most 2,000 characters, with at most 2,000.
- **Retries:** an answer cut off, empty or not what was asked is asked for again once, with twice the room (16,384 tokens). A filtered or refused answer, one stopped at a stop sequence, and a call that failed are not. The report says why one failed.

**Proposals**
- **What may be edited.** `SOUL.md` is offered only when it is the agent's persona file. A skill is one of at most 3 the chats name, and only its body may change: its name and description stay.
- **Deciding.** The agent's settings page shows each proposal: the owner's words it rests on, and the old and new text side by side. The owner approves or declines it there, or with `POST /agents/{id}/dreaming/proposals/{proposal}` and `{"approve": true}` or `false`. Each decision is audited as `memory.dreaming.proposal`.
- **Errors.** The answer is 409 when the file changed since the proposal was made or is a symbolic link (decline it, or edit the file yourself), while a pass runs, or when the agent is not running. It is 404 when there is no such proposal, or it changed in the state file since it was shown.
- **When it applies.** An approved `SOUL.md` edit applies from the agent's next start. A `HEARTBEAT.md` or skill edit applies at once, and adding to an empty `HEARTBEAT.md` starts the heartbeat.
- **Hooks.** An approved edit is written by the runtime, not by a tool call, so the agent's [hooks](#tool-hooks) do not apply to it.

**Reports**
- Each pass writes a report to `.havn/dreaming/` in the workspace. The newest 30 are kept.
- The report lists each change with the entries it replaced, which `POST /agents/{id}/memory/{key}/undo` takes. The agent's settings page lists the last pass's changes, each with an undo button (`GET /agents/{id}/dreaming` gives them as `last_changes`); undo a key's newer change first. An entry brought back that way counts as the owner's and is left alone afterwards. A fact marked as only inferred is told again by saving it on the memory page. `GET` also gives the proposals waiting, as `proposals`.
- A pass's page edits are in the report and in `last_page_changes`. To undo one, open the page on the memory page, use **edit from this version** on its earlier version, and save. The page then counts as the owner's, and passes leave it alone until the agent writes it again.

## Heartbeat

The gateway sends each running agent a heartbeat every `config.heartbeat.interval_seconds` of the agent's config (default 1800, 30 minutes; at least 60), the first one an interval after the agent connects. The agent's settings page sets it in minutes, as does `PATCH /agents/{id}` with `{"config": {"heartbeat": {"interval_seconds": 3600}}}`; the gateway reads it on every check, so a change needs no restart.

On a heartbeat the agent reads `HEARTBEAT.md` in its workspace (the settings page edits it), fresh each time, so an edit applies on the next heartbeat. Without the file, or with an empty one, the heartbeat does nothing and costs no model call. Otherwise the model is asked to save stable new facts about the owner it learned (`memory_remember`), then to follow `HEARTBEAT.md`, and to answer `HEARTBEAT_OK` when neither produced anything to tell.

- It runs with the agent's system prompt, the recent events and the skills that match, and the heartbeat's own earlier runs (its last 40 messages, a thread of its own, not any chat).
- It has the agent's tools except `conversation_search` and those in `context_toolsets.heartbeat.disabled`, up to `tool_rounds.subagent` rounds, and may change memory as the owner. Calls that a hook would ask about are refused, and it cannot change scheduled tasks.
- A reply that ends with `HEARTBEAT_OK` is not delivered. Any other reply is kept in a chat titled Heartbeat in the owner's web chat, and is sent where `config.heartbeat.deliver` says (the settings page sets it too):
  - `"last"`, the default: the owner's conversation with the agent they wrote in last, the web chat or a chat app account they connected (the agent's chat apps section of the settings page). The web chat when they wrote in none.
  - `"web"`: the web chat only.
  - A channel, such as `"telegram"`: the owner's connected account there, through the agent's bot. The web chat when there is none.

  A chat-app account the agent's bot may not send to (an `allowlist` account that has not admitted it) is left out.

  In the web chat it shows in the owner's open tabs, in the Heartbeat chat. In a chat app it is also kept in the chat there, so a reply there follows it. Other people's chats with the agent never get it.

## Webhooks

A webhook is an address other systems (an alert, a CI build, a form, GitHub) call to have an agent act on what they send. The agent's owner makes them on its settings page (**webhooks**; `POST /agents/{id}/webhooks` with `name`, `instructions` and `deliver`), up to 20 an agent: each gets an id and a secret, shown once. It is called at `POST /hooks/<id>` on the gateway's `listen` address, so put that path behind your reverse proxy for callers outside the host; it is not limited to the host's names as the API is. A call holds the secret in one of these ways, looked at in this order (the first present decides), else it is answered 401, as is a webhook that is not there:

- `Authorization: Bearer <secret>` (a proxy that sets its own `Authorization` hides the rest), or `X-Havn-Token: <secret>`;
- `X-Hub-Signature-256: sha256=<hex>` (as GitHub sends it, with the secret as the webhook's secret there), or `X-Havn-Signature-256`: the HMAC-SHA256 of the body under the secret.

The body is text (UTF-8, at most 256 KB, larger is answered 413; the agent gets the first 32,000 characters), whatever its type: JSON, a form, a plain line. A webhook takes 30 calls a minute; more are answered 429. While the gateway restarts, calls are answered 503. A call is answered 202 with its `run_id` once it is checked; the agent, started when it is not running, then acts on it in a fresh context, with the subagent tool-round limit and the `cron` context's tools, but no `schedule`, `set_timezone`, subagents or questions to other agents (what came from outside must not outlive the call, nor run as the owner later), told what its owner asked it to do with a call (`instructions`) and given what the call brought as a JSON string marked as from outside. What a call brings is treated as from someone other than the owner (see "Tools in other people's conversations"): what reading tools give (`memory_search` among them) and calls that run things wait for the owner, who is asked in their own chat with each of the agent's bots and in the web chat, told that "always" there allows it for every later call of that webhook; the owner's saved facts are not given to it, and nothing is saved to memory. A webhook's calls are acted on one at a time, with at most 5 waiting (more are dropped, and its chat says so), and an agent acts on at most 4 webhook calls at once; the rest wait. A call waiting for the owner's approval keeps its place meanwhile (approvals wait at most 10 minutes).

Each webhook has a chat of its own in the owner's web chat ("Webhook: <name>"), which keeps each call (its first 4,000 characters, quoted as from outside) with what the agent made of it, as the agent's message: never as the owner's. That chat is not searched by the owner's `conversation_search`, does not count as where the owner wrote last, is never taken for the owner's by a scheduled task, and its summaries save nothing to memory, also when the owner writes in it. `deliver` also sends the result, as a heartbeat's (see "Heartbeat"): `web` (the default) keeps it to that chat, `last` sends it to the conversation the owner wrote in last, and a channel's name to the owner on that channel. An answer that starts with `[SILENT]` is kept in the chat only, not sent. Making, changing (`PATCH /agents/{id}/webhooks/{hook}`, its `instructions` and `deliver`), calling and deleting a webhook are audited as `webhook.created`, `webhook.updated`, `webhook.called` and `webhook.deleted`. The secret is kept in the gateway's database as given, since a signed call is checked with it; delete the webhook and make another to change it.

## Configuration

Gateway config lives at `~/.config/havn/config.toml`:

```toml
listen = "127.0.0.1:8080"
db_path = "~/.local/share/havn/havn.db"
```

Memory, skills and past chats are searched by keyword. `[embedding]`, which earlier releases read for vector search, is ignored since v0.3.3: a config that still has it starts, with a warning, and the section can be removed.

The models agents may use are listed in `[[llm.models]]`, each as `provider:model`, where the provider is `anthropic`, `openai`, `openrouter`, `gemini` or an endpoint of `[llm.endpoints]` (see below) and picks the API and the credentials used; the model name is everything after the first `:`. Agents without a `model` of their own use `[llm] default_model`, or the first entry when it is unset, and follow it when it changes. A model that is not listed is refused, so with an empty list agents cannot chat. `havn model add/remove/default` and the dashboard's models page edit this list through the gateway, which writes it back to this file (other keys and comments are kept); with `trust_header` on, only the file can change it:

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

A model's `price` gives what its tokens cost, in US dollars per million tokens, for the usage page: `price = { input = 3.0, output = 15.0, cache_read = 0.3, cache_write = 3.75 }` (cache reads and writes cost what input does when left out). The dashboard's models page sets, changes and clears it too (with `trust_header` on, only the file can). Nothing is fetched: a model without one is shown in tokens only. Costs are worked out with the prices set when the page is looked at, so a changed price changes past costs too. Budgets stay in tokens.

A model is asked to think only when its entry says how, since providers and models take it differently and no list of them is kept: `thinking = { style = "toggle" }` is on or off; `style = "effort"` takes `levels` (`["low", "medium", "high"]`, as the model names them); `style = "budget"` takes `budgets`, numbers of tokens (not for `openai:` models, nor those of an endpoint of the OpenAI API). `default` is a chat's choice when it made none (off without one), and `mandatory = true` leaves off out for a model that always thinks. The gateway asks for it as each API takes it: Anthropic adaptive thinking, with `output_config.effort` for a level (current Claude models take `effort` levels such as `low`, `medium`, `high`, `xhigh`, `max`; a `budget` style is only for Haiku 4.5 and older models, which current ones refuse), shown summarized and without temperature; OpenAI-compatible `reasoning_effort`; OpenRouter `reasoning`; Gemini `thinkingConfig`. Within a reply, the reasoning goes back with each tool call, as Anthropic and DeepSeek want it; the reasoning a model returns is shown folded in the web chat. Off sends nothing to Anthropic and OpenAI-compatible endpoints, so a model that thinks by default keeps doing so: give such a model `mandatory = true` and its lowest levels (`low`, or `minimal`/`none` where its API takes them); likewise for Gemini models that cannot stop thinking (2.5 Pro, 3 Pro), where off is `thinkingBudget = 0`. Set it with `havn model thinking <id> effort:low,medium,high --default medium` (or `toggle`, `budget:2048,8192`, `none`) or on the models page, and try it with `havn model check <id>` or the page's check button, which sends the model a very short question (on the caller's credentials, at most 4096 tokens) and says whether it answered with reasoning, without, or was refused; with `trust_header` on, only listed models are checked, as listed. The web chat's composer picks the model and the thinking of one chat (`/think` in a chat too, for the agent's owner or an account's admins); the thinking menu is greyed out for a model without `thinking`, and a choice the chat's model does not take falls back to its default. Titles, summaries and memory curation are asked not to think.

```toml
[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium" }

[[llm.models]]
id = "anthropic:claude-sonnet-5-5"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium", mandatory = true }
```

Pictures sent in a chat (PNG, JPEG, GIF, WebP or HEIC in the agent's inbox) are shown to the model of the turn according to its `vision`. A picture over 3.75 MB or 8000 pixels on a side, or a HEIC photo, is shown as a copy the gateway makes when it arrives: at most 2048 pixels on a side, turned as the photo says, in sRGB, a JPEG (a PNG when it is transparent), kept next to the original as `.<file>.shown`. The original stays in the inbox for the agent's tools. When no copy can be made (a broken file, over 67 million pixels, HEIC that is not HEVC-coded, AVIF), the model gets a line saying the image is not shown. With `vision = true` they are always shown, and with `vision = false` never: the model gets a line saying it cannot see the image, and the agent tells the person so. Left unset, they are tried. When a provider refuses a request that shows images outright (a 4xx other than an authentication, payment or rate refusal), the request is sent once more with a note in place of each image; if that is refused too, the agent gets the first refusal. When the second try goes through and the refusal said the model takes no images (as OpenRouter answers 404 "No endpoints found that support image input", or OpenAI "image_url is only supported by certain models"), that model gets the note at once from then on, until its entry changes or the gateway restarts, and the gateway logs a warning suggesting `vision = false`. A refusal for any other reason (a broken image, a context too long) is not remembered. Set it with `havn model add <id> --vision` or `--no-vision`, or on the models page.

Videos sent in a chat (MP4, MOV, WebM or MPEG, by extension or else by their first bytes) go to the model of the turn with the message when it takes video: with `video = true` always, with `video = false` never, and left unset as OpenRouter lists the model (its `input_modalities`, from OpenRouter's model list, read once a day when a turn first carries a video; a routing variant such as `:nitro` counts as its model), or, on Gemini's own API, for a Gemini model. Only OpenRouter and Gemini models are sent videos. A video goes only with the requests of the turn it was sent in, as every request of a turn carries the whole conversation again; later turns get a line saying a video was sent there, so a video and a question about it sent as two messages give the question's turn that line. A model that does not take video gets a line too, and so does a video of another kind (the line says to convert it first) or one past the room of a request. Each line says that `watch_video` can answer questions about the video when the agent has that tool. A request's videos together take at most `[attachments] video_bytes` (20 MB by default), and its videos and images together at most 30 MB of base64 (22.5 MB of files), 18 MB on Gemini's own API (13.5 MB of files), which takes 20 MB of inline data a request: the turn's videos are read first, then images, the newest first, in what room is left. A video's tokens are counted, for budgets and to fit the chat to the model's window, by how long it runs as its MP4, MOV or WebM header says (the longest of its movie's and tracks' headers; 110 tokens a second, where Gemini counts about 92), or, when it does not say, by its size (a token for 100 bytes of its base64, at most 100,000). Each request of the turn reads and encodes the video again. A request that sent a video and is refused outright goes once more with the line in its place; when the refusal said the model takes no video (as OpenRouter answers "No endpoints found that support video input"), that model is sent the line at once for an hour. Through OpenRouter, a request carrying a video to a Gemini model asks for Google AI Studio first (falling back to the others): its prompt cache takes the turn's repeats of the video, at about a tenth of the price, where Vertex took none when measured. Set it with `havn model add <id> --video` or `--no-video`, or on the models page.

Documents sent in a chat (PDF, Word `.docx`, spreadsheets `.xlsx`, `.xlsm`, `.xls` and `.ods`, presentations `.pptx`, `.pptm` and `.ppsx`) have their text kept next to them as `<file>.txt`, which the agent gets with the message. A presentation's text goes slide by slide, in the order the slides are shown: each slide's number and title (and whether it is hidden), its text boxes and bullets, tables and image descriptions, then its speaker notes; dates, footers and slide numbers are left out. A PDF's text is read page by page. Its pages with little or no text that can be read (fewer than 32 characters other than spaces: a scanned page, a page of pictures, or text in fonts the text reader cannot map) are drawn as images, up to 20 of them, at most 1600 pixels on a side, and kept next to it as `.<file>.page-<n>.jpg` by their page number; a page that draws nearly all white (a blank back, a divider: fewer than 5 inked pixels in 10,000) is kept as no image and not counted among them, and the agent's line says how many such pages there are. The agent's line names each image, for it to look at with `view_image` (with a model that has `vision`), and says how many of its pages have little text: as likely scanned when none of its pages has text. The text that was read is kept as for any PDF. The pages are drawn in another converter child (see "Reading web pages"), only for a PDF that has such pages, by [hayro](https://github.com/LaurenzV/hayro), a PDF renderer in Rust: each page is passed on as it is made, so the pages made before the child ran out of time (it starts no page after 10 seconds, or that would pass 24 MB of images) are kept, and only the pages asked for are taken from it. When pages could not be drawn, the agent is told so. A PDF whose text cannot be read is drawn from its first page. A document that cannot be read at all is told to the agent as encrypted, as damaged (its reader failed on it), or as too large to read or too slow (a limit stopped the reader). The agent's own files are not converted: `file_read` reads text files only.

On the first start after an upgrade from a gateway without the list, agent and policy model names are rewritten to `provider:model` with the provider older gateways inferred from the name, and if `config.toml` has no `[llm] models` yet, the models existing agents use are added to it (led by `anthropic:claude-opus-4-6`, the model older gateways gave agents without one, if there are such agents). A new install, or an upgraded one without agents, starts with an empty list: add a model with `havn model add` before the first chat.

`max_tokens` on every LLM call is capped by `[llm] max_tokens_ceiling` (default 128000, the largest output limit of a known model; applied on `havn gateway restart`), whatever agents ask for. A running call holds a reservation of up to that many output tokens against the caps it is billed to, so with small caps on a shared credential, lower it to keep one user's large `max_tokens` from tying up everyone else's remaining budget:

```toml
[llm]
max_tokens_ceiling = 16000   # 0 is rejected
```

To send a provider's calls to another endpoint that speaks the same API (an internal LLM gateway, or a mock in tests), set its base URL under `[llm.base_url]`. The provider's credentials are sent there as well, so use `https` for anything not on the gateway host. Only the operator's config can set it, not agents or API users, and it applies on `havn gateway restart`. The keys and their defaults are `anthropic` (`https://api.anthropic.com`), `openai` (`https://api.openai.com/v1`), `openrouter` (`https://openrouter.ai/api/v1`) and `gemini` (`https://generativelanguage.googleapis.com/v1beta`):

```toml
[llm.base_url]
anthropic = "https://llm-gateway.internal.example"
```

A local model server (Ollama, llama.cpp's server, vLLM, LM Studio) or any other server of the OpenAI or Anthropic API is added under `[llm.endpoints]` with a name of its own, which its models then use as their provider (`ollama:qwen3`, in `[[llm.models]]`, `havn model add`, the models page and agent configs), leaving the built-in providers as they are. `api` is `openai` (Chat Completions at `<base_url>/chat/completions`, sent `max_tokens`, with thinking as `reasoning_effort`, so by effort or on/off) or `anthropic` (Messages at `<base_url>/v1/messages`); `claude-cli`, below, runs Claude Code instead. Its key, if it wants one, is stored as `llm:<name>` (`havn credential add llm:ollama <key>`, or the endpoint in the credentials page's list), and only that name is looked up, not the bare one; without one of the caller's, calls go to it without a key, and still count against the agent's budget and on the usage page. A name is a lowercase letter, then up to 31 lowercase letters, digits, `-` or `_`, and not a built-in provider's. `base_url` is an http(s) URL: plain `http` only to the gateway host or your own network, as prompts, replies and any key cross it unencrypted (the gateway logs a warning for plain `http` to another host). Endpoints are the operator's config only, and apply on `havn gateway restart`: until then a model list that names an endpoint added, removed or changed since the start is not reloaded (the gateway logs why), and the models page and `havn model` do not save one the running gateway could not call, or that config.toml could not be started with:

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

**Claude Code as a model.** An endpoint of `api = "claude-cli"` answers with the `claude` command (Claude Code), signed in with the plan of whoever ran `claude /login` on the gateway's host as the user the gateway runs as (root for the reference unit: `sudo claude`, then `/login`). It takes `command` instead of `base_url`: a name on `PATH` (`claude` when unset) or an absolute path. The gateway's `PATH` under systemd does not hold `~/.local/bin`, where Claude Code's installer puts it, so give that path (`/root/.local/bin/claude`); one installed with npm also needs `node` on that `PATH`. Havn only runs the command: whether a plan allows its use by an agent, for every conversation the agent has, is for the one who signed in to judge, under [Anthropic's terms for Claude Code](https://code.claude.com/docs/en/legal-and-compliance). The model is the part after the endpoint's name: an alias (`sonnet`, `opus`, `haiku`) or a model's full name (letters, digits, `.`, `_`, `-`, `[`, `]`). Thinking is set by effort only (`thinking = { style = "effort", levels = ["low", "medium", "high"] }`, levels `claude --effort` takes); the level a chat picks is passed as `--effort`, and off sends none, which does not stop a current model from thinking. Claude Code does not provide the model's reasoning, so none is shown in chats or by a check (on the models page or `havn model check`).

Each call runs `claude -p` in a directory of its own under the gateway user's cache (`~/.cache/havn/claude-runs`, `0700`, removed after it; one left by a gateway stopped meanwhile is removed at the next call):
- as a model only: none of Claude Code's own tools, MCP servers, skills, slash commands or memory, no `CLAUDE.md` of any directory, and none of the user's or a project's settings (`--setting-sources local`), with the agent's prompt in place of Claude Code's;
- with no environment but what the command needs (`HOME`, `PATH`, the locale, proxies and CA files, `CLAUDE_CONFIG_DIR`), the agent's output limit as `CLAUDE_CODE_MAX_OUTPUT_TOKENS`, and its own updates off: never `HAVN_AGE_KEY`, nor `ANTHROPIC_API_KEY` or another key, which would take the place of the sign-in;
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

### Web search

Agents get a `web_search` tool that the gateway runs for them, so it works for agents without network egress and the search key never enters the sandbox. The tool returns titles, URLs, excerpts and publication dates, and agents are told to cite the URLs as plain links. With the default `provider = "auto"`, each agent owner's searches use the first of these they have a key for:

1. a Brave, Tavily or Exa key, added as a credential under `search:brave`, `search:tavily` or `search:exa` (`havn credential add search:brave <key>`);
2. their OpenRouter LLM key, through OpenRouter's Exa-backed web search (about $0.007 per search on OpenRouter credits), when an `openrouter:` model is listed. The search runs through `[search] openrouter_model`, else the default model if it is an OpenRouter one, else the first listed OpenRouter model;
3. a SearXNG instance at `searxng_url`, which needs no key (enable its `json` format).

If a backend fails (quota, outage, rejected key), the next one is tried. Without any of them the tool is not offered; `havn doctor` and `GET /search` show which backend is used. Each search is recorded in the audit log as `web.search` with its query, and a user's agents may run `per_user_per_minute` searches per minute together. The policy permission `can_search_web` (on by default) removes the tool. Applies on `havn gateway restart`:

```toml
[search]
provider = "auto"            # or off, brave, tavily, exa, openrouter, searxng
searxng_url = "http://127.0.0.1:8888"
max_results = 5              # 1 to 10; the agent can ask for a number
per_user_per_minute = 20     # 0 lifts the limit

[search.base_url]            # optional: brave, tavily, exa
brave = "https://search-proxy.internal.example"
```

### Reading web pages

Agents also get a `web_fetch` tool that the gateway runs for them: the agent gives a URL and what it wants to know, the gateway reads the page and answers from it with a model call, and the agent gets the answer rather than the page. It works for agents without network egress, and a long page costs the agent's context only the answer.

- The gateway upgrades `http` to `https`, refuses URLs with a user name or password, and connects only to public addresses (checked after DNS resolution and on every redirect, with the same ranges as the agent firewall plus the gateway host's own addresses). It follows redirects on the same host; a redirect to another host is returned to the agent, which can read it with another call.
- HTML is converted to Markdown with links made absolute, PDFs to text, Word documents, spreadsheets and presentations (with their speaker notes) to Markdown as when they are sent in a chat, and text and JSON are read as they are; a PDF without a text layer (a scan) is answered as one, since `web_fetch` reads text only; legacy charsets such as GBK are decoded. Pages are read up to 10 MB, and the answer covers 100,000 characters of the page at a time; the result tells the agent the offset to read further. Converted pages are cached for 15 minutes, per agent.
- Pages are parsed in a child of the gateway binary, started before its async runtime, with no network (its own network namespace), no new privileges, 1 GB of address space, 20 s of CPU time and no file writes, and killed after 30 s; under a root gateway it runs as `nobody`. A gateway running as another user needs unprivileged user namespaces for the child, and `web_fetch` fails without them; the gateway checks this at start and logs a warning. The child can still read files its user may read, so keep the gateway's files private. The page URL goes to it on stdin, not in its arguments. A page that crashes or stalls the parser fails that call only. Converted text is kept up to 8 MB per page, and the 15-minute cache holds at most 128 MB.
- The answer comes from `[fetch] model` when the agent's `allowed_models` allow it and its owner has a credential for that provider, else from the agent's own model, and is billed like the agent's own calls: to the agent owner's credentials and the agent's token budget. The whole call is limited to 75 s.
- An agent can read only URLs the gateway saw arrive from outside its model: in messages users sent it (WebChat and channels), in `web_search` results, as links on pages it read that way, or as a redirect target, for 24 hours since the gateway started. Its model's own text and other tools' output (a shell command, a file, an MCP server) never add one, so the model cannot put data from the agent into a URL of its choosing. Domains on the policy's `network_policy.allowed_domains` (a domain matches its subdomains) can be read without that, with any path and query; links and redirects on pages read only because their domain is allowed are not recorded, since such a page may echo what the model put in the URL. `blocked_domains` are never read. A refused URL is not echoed back.
- Each call that passes the policy and rate checks is recorded in the audit log as `web.fetch` with the URL, and a user's agents may read `per_user_per_minute` pages per minute together. The policy permission `can_fetch_web` (on by default) removes the tool; upgrading turns it off for roles and agent overrides that had turned off `can_search_web` or `can_access_network`. Applies on `havn gateway restart`:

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

### Time zones

Agents are told the current date, time and weekday in each turn, in their owner's time zone, so "today", "tomorrow at 9" and weekdays come out right. A user without a zone gets the gateway host's (`TZ`, `/etc/timezone` or `/etc/localtime`, else UTC). Users set theirs on an agent's settings page or with `PUT /me/timezone` (`{"timezone": "Asia/Shanghai"}`, or `null` for the host's), and an agent can set it with its `set_timezone` tool when the user says where they are. A change reaches the owner's running agents at once.

Agents whose owner's policy has `can_schedule_cron` get a `schedule` tool, so users can ask in chat for reminders and recurring tasks ("remind me at 17:00 to call Anna", "every weekday at 9, summarise the news"). The agent creates, lists, pauses, resumes and deletes its own tasks: once at a time (local in the user's zone, or with an offset) or in some minutes, or on a calendar schedule in words or as a cron expression, at most every 5 minutes, with up to 20 active tasks per agent. A task made in a channel conversation (Telegram) sends its result to that conversation, with the same allowlist checks as the agent's own messages; one made in the dashboard chat shows in its open tabs. If a run fails, its conversation (or the dashboard chat) is told once a day (UTC). Tasks change only in a user's turn, not in a scheduled run or heartbeat, and in a channel conversation the agent lists and changes only that conversation's tasks. A one-shot that ran is shown as done and cannot be resumed; done one-shots are deleted after 7 days. Each change is audited as `agent.schedule`, and the agent settings page lists the tasks with their next and last run, to run now, pause or delete. **run now** (`POST /agents/{id}/cron/{job_id}/run`, audited as `cron.run_now`) runs a task at once, paused or not, without its wake check: a recurring task keeps its schedule, and a one-shot that has not run is done with it (a reminder run now is not run again at its time). Its result goes where a scheduled run's does. It needs the agent running, the owner's policy to allow `can_schedule_cron`, and no run of the task still going (one that gave no result in 15 minutes no longer counts). Each run's output file is named with its time and run id.

Cron jobs (`POST /agents/{id}/cron`) can also run on calendar times in a time zone, with a five-field cron expression or in words: `{"cron": "0 8 * * 1-5"}`, or `{"every": "daily 08:00"}` (also `weekdays`, `weekends`, `weekly mon 10:00`, `monthly 1 09:00`, `hourly :15`). The zone is `timezone` when given, else the owner's at the time the job is created; the job keeps it. Times stay local across daylight-saving changes: a time a change skips runs right after the change, and one it repeats runs once. A job that was due while the gateway was down runs once when it is back; the runs it missed before that are skipped. An agent's `set_timezone` calls are audited as `user.timezone.updated` and limited to 3 per minute per user; subagents and cross-agent queries do not get the tool.

Config edits are picked up live: `allowed_origins`, `[llm] default_model`, `[[llm.models]]` and `[channels]` apply in place, while every other change (`listen`, `db_path`, paths, `[[bindings]]`, ...) is logged as needing a `havn gateway restart` to apply — the gateway never restarts itself. Of `[channels]`, who may reach a bot (`dm_policy`, `allow_from`, `group_policy`, `allow_groups`, `admins`, `bot_username`) applies to its next message; adding or dropping an account, or changing its `adapter_token_ref`, is logged as needing a restart, as an adapter's session was let in by its token (a changed account's policies still apply at once). `[workspace] browse`, `[tasks] enabled`, `[channel_texts]`, `[transcription]`, `[video]` and `[attachments]` apply in place too. Per-agent resource limits come from the agent's role policy, not a global config block.

For non-loopback exposure, configure a reverse proxy and enable trust-header mode:

```toml
listen = "0.0.0.0:8080"

[trust_header]
enabled = true
# Peers allowed to set the identity header (the address your proxy
# connects from); everyone else gets 403. Empty means loopback only.
allowed_proxies = ["192.0.2.10/32"]
# Header carrying the user's identity (default "X-User-ID").
header = "X-Forwarded-Email"
```

In trust-header (multi-user) mode, and for everyone but the operator with [accounts](#accounts):

- The operator creates teams (`havn team add --name <name> --admin <user-id>`; with accounts also on the dashboard). Team roles define what each member's agents may do.
- Team admins can set any policy on their team's roles, but for `can_run_wake_checks`, which is the operator's to turn on. Appoint them with care.
- A per-agent policy override can only narrow the member's role policy.

Cron jobs may carry a `wake_check` script. It runs on the host as the dedicated `havn-wakecheck` user (created by `install.sh`; the gateway must run as root to switch to it) with a minimal environment. Without that user the script is skipped and the job always wakes. As it runs on the host, it takes the permission `can_run_wake_checks`: on for the [operator's](#accounts) own agents (yours, on a single-user gateway), unless the agent's policy turns it off, and otherwise off until the operator turns it on in a role (`havn role set-policy`), for people trusted with the host, the team's admins among them, as they choose who holds the role. It is asked when a job is made and each time it runs; without it the job runs as one that has no script.

### Browsing an agent's workspace

An agent's owner can browse the files in its workspace from the dashboard (the agent's **workspace** page): folders, text and images shown in place, any file downloaded. It is read-only, and off unless the gateway allows it:

```toml
[workspace]
browse = true   # default false
```

The dashboard's **settings** page turns it on or off and writes it to config.toml (with `trust_header` on, only the file can); it applies at once. With it on, every agent's page is there unless its owner turns it off on the agent's settings page (`PUT /agents/{id}/workspace/access`); with it off, no agent's is, and an agent's settings cannot turn it on. Only the owner can browse, and not from another site's page. Links in the workspace are listed with where they point and never followed; the agent's database and `.havn` are never listed or sent (by name: a copy the agent makes elsewhere is shown like any file, as the agent can read them anyway); files over 50 MB are not sent; images are shown in place and everything else is sent as a download. Changes are audited as `workspace.browse.changed` and `agent.workspace_browse.changed`.

### Tasks

People hand work to people of their teams on the dashboard's **tasks** page, and the gateway reminds them until they answer (issue #465). It is off unless the operator turns it on, on the **settings** page or in config.toml; it applies at once:

```toml
[tasks]
enabled = true   # default false
```

- **Who**: the people one shares a team with, as for asking people; anyone else is as no one. One task to several people is one each, with its own state and reminders. A list of one's own needs nobody else.
- **What is sent is what its writer sent**, under their name; a task cannot be changed once sent, only withdrawn and sent again.
- **An agent** has the tool `todo` in its owner's own chats (not in groups, talks between agents or anyone else's): it drafts a task for people its owner can hand one, by name, lists its owner's tasks as the record has them, and marks one handed to its owner. A draft is not sent: the owner sees it in that chat with **send** and **do not send**, and on the tasks page, and nobody else sees it. The agent replaces a draft only by naming it, and one not sent within a week goes. One written more than a day ago, or past its due time, asks once more on send. What goes is what the owner confirmed, under their name, marked as drafted by an agent. A task for the owner's own list is added at once, up to 50 open. Marking with a state alone (on it, done) in a chat with the owner applies at once and the record says their agent marked it; words, stuck, which needs why, and any marking elsewhere (a heartbeat, a scheduled task) wait for the owner to send them. Times are shown in each person's time zone.
- **The person it is for** answers *on it*, *done* or *stuck*, which needs why, on the page or with the buttons of a reminder in their chat app (`/task done <id>` and the like, from the chat they linked to their main agent). They cannot delete it.
- **Reminders** go to the chat apps linked to their main agent, timed by the gateway without a model: every 5 minutes at the least, up to 1 to 20 times (8 by default), and none after any answer. At the limit the one who sent it is told there was no answer after that many, or, when none of this round reached a chat app, that they were not delivered: "reached" means a connected adapter took it, not that it was read. Reminding again keeps "on it": it is reminded once, then at its due time. A task that is "on it", or not answered, at its due time is reminded once more then, and the one who sent it is told.
- **Who sent it** withdraws it, reopens what is stuck or done, or reminds again from the start.
- **Reached by a list**: the operator can set, on the **people** page (`PUT /people/{id}/reach`), or anyone on the gateway's host with `havn user reach ada --only bob,cyd` (`--off` to undo, keeping the list; also with `trust_header`), that only the people on someone's list reach them. Then only those ask them through their agents, hand them tasks or send them notices; to everyone else of their teams they are as no one. They reach others as before, and the answers to what they ask still come back. It holds at once, also for what was asked or handed them before and is still open: an answer not yet sent no longer goes (one still being prepared ends unanswered; one waiting for them ends when they decide it), and reminders stop, which the record says. When the list changes, what stopped for it is looked at again: reminded, or stopped again. The audit log has `user.reach_list.updated`, with who is on the list.
- **Notices** (issue #468) are one-way: a notice tells people of one's teams something, such as a change of plan, under the sender's name, written on the page or drafted by their agent and confirmed as a task is. It is delivered once, at once, to the chat apps linked to their main agent, with one button, *got it*; it has no due time and no reminders, goes only to the person: their agent sees that it came and whether they got it, not its text, and a got it their agent drafts waits for them to send it. It cannot be withdrawn or deleted once sent. The record has who sent it, when, to whom, its text, whether an agent drafted it, whether it reached each one's chat app, and who pressed got it, and when; the audit log has `notice.drafted`, `notice.sent` and `notice.received`.
- **The record**, sent, each reminder and whether it reached a chat app, each answer and change, with who and when, is the same for both and nobody else's; the audit log has that it happened (`task.sent`, `task.answered`, ...), not what. Tasks closed a year ago go.
- Someone who leaves, or no longer shares a team with the other, is no longer reminded, and the record says so. Turned off, the page is gone, nobody is reminded and the tasks are kept; turned on again, what fell due meanwhile goes once, not all at once. A restart sends at most one reminder that fell due while it was down.

### Accounts

Off by default. Turned on, the dashboard asks everyone to sign in with a name and a password, at one address: each person sees their own agents, with their chats, memory, skills and settings, and nobody else's. A company with single sign-on uses [that](#multi-user-mode-behind-an-sso-proxy) instead, where whoever leaves loses access with their company account and a second factor is that system's. A gateway uses one of the two: it does not start with both.

```sh
havn login on ada                    # on the gateway's host; or on the dashboard's settings page
havn user invite bob                 # or on its people page
```

Each prints a link, good once and for 24 hours, by which the person chooses their own password (at least 12 characters). Nobody signs up by themselves, and nobody sees or sets another's password. Whoever forgot theirs gets another link, from the **people** page or with `havn login link bob`; that is also the way back in for the operator. `havn login off` turns it off, signs everyone out and keeps the accounts. All of it holds at once, without a restart.

**Who may do what.** The gateway's first user, whose agents were there before, is its *operator*: they change on the dashboard what is the whole gateway's (models, media, skills for every agent and the rules on skills, dreaming's defaults, protecting secrets, browsing workspaces, bots' policies), make teams, and add people. `havn user operator bob` names another, `--remove` takes it back. Everyone else has what members have [with `trust_header`](#multi-user-mode-behind-an-sso-proxy): their role's policy holds, which their agents' settings can only narrow, and the gateway's pages are there to read. Where this README says that with `trust_header` only config.toml changes something, the dashboard refuses it to everyone but the operator. Nobody reads another's chats, memory, files or secrets, and the dashboard gives the operator no way to; but who can give someone a link can also use it themselves, so an operator is someone to trust. A link used shows: the person's own password stops working, and the audit log has it. Put people in a [team](#policy) to share credentials and give them a policy; a team's administrator adds them by the name they sign in with.

**Someone who leaves** is disabled, on the people page or with `havn user disable bob`: they are signed out at once, cannot sign in, and their agents stop and do not start. Their scheduled tasks and webhooks do nothing meanwhile. Nothing is deleted, and `havn user enable bob` lets them in again; their agents start when they are next used.

**In front of it** there is still a proxy with a certificate, as a password must not cross a network in the clear, an office's neither; the gateway refuses to listen beyond loopback itself. Forward `dashboard_listen` only: `listen`, the port of the CLI, the agents and the channel adapters, asks for no login, so whoever has a shell on the gateway's host can do everything. Add the public address to `allowed_origins` in config.toml, in the line `havn setup` wrote (a key is there once), and pass the `Host` header on:

```toml
allowed_origins = ["http://localhost:3000", "http://127.0.0.1:3000", "https://havn.example.com"]
```

```
# Caddy
havn.example.com {
    reverse_proxy 127.0.0.1:3000
}
```

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
server {
    listen 443 ssl;
    server_name havn.example.com;
    # ssl_certificate …
    client_max_body_size 50m;
    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
    }
}
```

Passwords are kept as Argon2id hashes in the gateway's database. A browser holds a random token in a cookie (`HttpOnly`, `SameSite=Lax`, `Secure` over https) of which the database has a hash; it is signed out after 30 days unused, when its person signs it out (the **account** page lists them), or changes their password on another. After five wrong passwords for a name each further try waits, up to 30 seconds, except on browsers the person signed in on before (a second cookie, `havn_browser`, tells them): someone who keeps guessing keeps no one out of theirs. On a new browser in such a case, a link lets them in. Sign-ins, failed ones, links and changes are in the audit log (`login.*`, `user.*`), those made on the host too, with `on_host`; a try with a name nobody has is in the gateway's log. A [backup](#backup-and-restore) has the accounts with the hashes of their passwords, but no browser's sign-in and no link.

### Multi-user mode behind an SSO proxy

The gateway reads the user's identity from one header, `trust_header.header` (default `X-User-ID`), and only on connections from an `allowed_proxies` peer. It resolves the value to a havn user in this order:

1. When `match_user_id` is on and the value is an internal user id in canonical form (lowercase, hyphenated): that user. `match_user_id` defaults to on for `X-User-ID` and off for any other header. Turn it on for another header only if users cannot choose their own names at the identity provider, otherwise a user could take another user's internal id as their name.
2. The user whose external id equals the value. Matching is exact and case-sensitive: `Alice@example.com` and `alice@example.com` are different identities, so provision the value exactly as your proxy emits it. External ids are visible ASCII (inner spaces allowed), without commas, and cannot be UUIDs.

Anything else gets 403; users are never created on the fly. A request carrying the header more than once is refused. The header name cannot be one HTTP already uses (`Host`, `Cookie`, `Authorization`, `Connection`, ...).

Provision users with the value the proxy will send:

```sh
havn user add --external-id alice@example.com --display-name "Alice"   # generates the internal id
havn user add 0190a3c4-... --display-name "Bob"                         # internal id only (X-User-ID setups)
havn user list                                                          # id, name, external id
havn user set-external-id <existing-id> ops@example.com                 # e.g. the single-user bootstrap user
havn user set-external-id <existing-id> --clear
```

Point the SSO proxy at `dashboard_listen`. Its `/api` is the same API as `listen`, under the same rule: the identity header is read only from an `allowed_proxies` peer, so with the proxy on the gateway host `allowed_proxies = ["127.0.0.1/32"]` covers it. Route the UI, `/api` and `/ws` through the SSO proxy, without unauthenticated paths: a path the proxy skips would pass through whatever header the client sent. The web chat's WebSocket is accepted from the page's own origin (its scheme and `Host`) or from one in `allowed_origins`, so have the proxy pass the `Host` header on (oauth2-proxy does by default, nginx with `proxy_set_header Host $host`), or list the dashboard's public origin there.

#### oauth2-proxy

oauth2-proxy (a current v7 release) in front of the dashboard, all on one host, with a TLS-terminating proxy in front of oauth2-proxy. `--pass-user-headers` (on by default) makes oauth2-proxy replace `X-Forwarded-User` and `X-Forwarded-Email` on every request it forwards upstream, WebSocket upgrades included:

```sh
oauth2-proxy \
  --http-address=127.0.0.1:4180 \
  --upstream=http://127.0.0.1:3000/ \
  --provider=oidc --oidc-issuer-url=https://sso.example.com \
  --client-id=havn --client-secret-file=/etc/oauth2-proxy/client-secret \
  --cookie-secret-file=/etc/oauth2-proxy/cookie-secret \
  --email-domain=example.com \
  --pass-user-headers=true
```

```toml
listen = "127.0.0.1:8080"
dashboard_listen = "127.0.0.1:3000"

[trust_header]
enabled = true
allowed_proxies = ["127.0.0.1/32"]
header = "X-Forwarded-Email"
```

```sh
havn user add --external-id alice@example.com --display-name "Alice"
```

`X-Forwarded-User` carries the OIDC `sub` claim. Many providers (Keycloak, Authentik) use a UUID there, which cannot be an external id, so key users on the email. When oauth2-proxy runs as an nginx `auth_request` endpoint instead of in front of the dashboard, start it with `--set-xauthrequest` and copy its `X-Auth-Request-Email` response header into the forwarded request as in the next recipe.

#### nginx `auth_request` with Authelia

nginx terminates TLS, asks Authelia whether the request is authenticated, and copies Authelia's `Remote-User` response header into the request to the dashboard. `proxy_set_header` replaces whatever `Remote-User` the client sent:

```nginx
location /internal/authelia/authz {
    internal;
    proxy_pass http://127.0.0.1:9091/api/authz/auth-request;
    proxy_pass_request_body off;
    proxy_set_header Content-Length "";
    proxy_set_header X-Original-Method $request_method;
    proxy_set_header X-Original-URL $scheme://$http_host$request_uri;
    proxy_set_header X-Forwarded-For $remote_addr;
}

location / {
    auth_request /internal/authelia/authz;
    auth_request_set $user $upstream_http_remote_user;
    auth_request_set $redirection_url $upstream_http_location;
    error_page 401 =302 $redirection_url;

    proxy_set_header Remote-User $user;
    proxy_set_header Host $host;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;   # map $http_upgrade $connection_upgrade { default upgrade; '' close; }
    proxy_pass http://127.0.0.1:3000;
}
```

```toml
listen = "127.0.0.1:8080"
dashboard_listen = "127.0.0.1:3000"

[trust_header]
enabled = true
allowed_proxies = ["127.0.0.1/32"]
header = "Remote-User"
```

```sh
havn user add --external-id alice --display-name "Alice"   # the Authelia username
```

The same pattern works for any other proxy that replaces a header with the authenticated user's name. With Cloudflare Access, use `header = "Cf-Access-Authenticated-User-Email"` and set `allowed_proxies` to the address `cloudflared` connects from. havn does not check the `Cf-Access-Jwt-Assertion` token, so the origin must be reachable only through `cloudflared`, and an Access bypass policy forwards requests nobody has authenticated.

## Channel Adapters

Havn ships a stable HTTP + WebSocket protocol at `/api/v1/channel` for external adapter daemons. Adapters run outside havn's trust zone and translate between chat platforms and havn's wire format.

| Adapter | Repository | Status |
|---------|-----------|--------|
| Telegram | [havn-channel-telegram](https://github.com/amplimit/havn-channel-telegram) | Available |
| Lark / Feishu | [havn-channel-lark](https://github.com/amplimit/havn-channel-lark) | Available |
| Discord | [havn-channel-discord](https://github.com/amplimit/havn-channel-discord) | Available (gateway 0.2.11 or later) |
| Slack | — | Planned |

From v0.2.13, `sudo havn update` updates the adapters on the machine after the gateway, each from its own latest release (see "Upgrading").

The Lark / Feishu adapter takes Lark's events over Lark's long connection, which needs no public URL, or on an HTTP webhook (`im.message.receive_v1`). It answers private chats, and groups and their threads (topics): a mention of the bot in a group, a reply to one of its messages or a command is to it, and a thread is a conversation of its own (see "Group chats"). See its README for setup, the permissions groups need, and the message kinds it carries.

The Discord adapter answers private messages and server channels: a mention of the bot in a channel, or a reply to one of its messages, opens a thread, a conversation of its own, and a server can be let in as a whole or a channel at a time (see "Group chats"). See its README for the bot's setup.

An agent can only send through the channel accounts that `[[bindings]]` binds to it. With an account's `dm_policy = "allowlist"` (the default) it can only message senders in `allow_from` or admitted with an invite code (below); with `dm_policy = "open"` it can message anyone the bot can reach on that platform, so use `open` only for bots meant to be public. With `dm_policy = "allowlist"`, it can message a group only while the group may use the bot (see "Group chats"); with `open`, any chat the bot can reach, groups included.

**Admitted or connected.** These are two different things, and the owner needs the second for their own account:

- *Admitted* (`allow_from`, an invite code, or anyone on an `open` account): the bot answers the sender. Havn takes them for someone other than the agent's owner, whoever they are.
- *Connected* (linked to a Havn account; see "Connecting a chat account"): the bot answers them as that Havn user, and as the agent's owner when they own it.

An owner whose own chat-app account is only admitted is treated as someone else there: the agent's shell, file and memory tools wait for their approval, which they can give only in the web chat (see "Tools in other people's conversations"); nothing they say there changes the agent's memory; the admin commands (`/model`, ...) need `admins`, and even then the calls that wait for the owner (shell, files, memory, MCP) are approved only from the web chat; and those chats are not searched with their others nor listed in the web chat. So connect your own account from the agent's settings page (**chat apps** > **connect**), even when the bot already answers it: open the link shown, or send the bot `/start <code>` (a bare code connects only an account the bot does not answer yet; one it answers passes it on to the agent). It stays admitted as before. The **chat apps** section lists connected accounts only. `havn access list` shows the senders let in by `allow_from` or an invite, with `linked="<name>"` beside those connected (an `open` account's senders are not listed).

An agent answers one message at a time per conversation. A message sent while it is still replying waits and is answered after that reply, in order (up to 20 waiting; channel users are told it was queued). The dashboard chat has a stop button while a reply runs, and in a channel conversation `/stop` (or `/stop@botname`) stops it: the agent ends the model call or tool call in progress and kills the processes a running shell command started. The reply it keeps is the text the model had written, followed by a blank line and `(stopped)`, or only `(stopped)` when it wrote none. That includes what the model call in progress had written: the gateway stops reading from the provider and keeps it, the call's reasoning goes with the reply's other steps (shown in the dashboard chat), and a tool call it had named is not run. In a chat app this needs an adapter that shows replies as they are written (from v0.2.15, Telegram and Discord): the reply comes as one message ("Replying…") that is edited as the text comes (about once a second, less often where the app allows a bot fewer edits, as in a Telegram group), with a **Stop** button under it that does what `/stop` does and is taken from the same people; the finished reply takes its place and the button goes. A reply longer than one message goes on in the next; the text the model writes before a tool call stays as a message of its own, and the reply goes on below it. A model call whose text nobody is being shown (a dashboard chat with no tab open, a chat app whose adapter does not show replies as they are written, or an agent started before v0.2.15) is not cut short: it finishes and its text is dropped, as with a gateway or agent before v0.2.13. Waiting messages are answered after it.

Each user has several chats with an agent. The dashboard chat lists them next to the conversation, most recent first: "new chat" starts another, and a chat can be renamed or deleted: with its messages, the files sent in it (the person's uploads in the agent's inbox, with their text, transcripts, the copies made to show them and the pages of scans, unless a message of another chat names them, or their file, when it is deleted, one the agent received and has not recorded yet included, and the files the agent sent; nothing through a link), but not what the agent saved to memory or wrote elsewhere in its workspace. **export** saves the chat on screen as Markdown, or as JSON with each message and the names of the files it carried, from its branch on screen, up to its newest 500 messages. In a channel conversation, `/new` (or `/new@botname`) starts a new chat; the earlier one is kept. Chats keep their own history, queue, stop button and "approve for this conversation" approvals, and a task the agent schedules in a chat reports there and keeps its results in that chat's history; `/stop` in a channel stops the reply running in any of the sender's chats. Deleting a chat stops its reply and drops its waiting messages; the agent's memory is shared by all of them. `conversation_search` finds past messages that have any word of its query, as memory is searched: a Latin word or number under three letters as a whole word ("IP" is not found in "ship"), and a run of Chinese or katakana written without spaces also by its pairs of characters (我12月那次出差去了哪里 finds a message with 出差); those with more of them and rarer ones first (words such as "the", "where" or "在" are left out; a query of nothing else needs every word), and chats whose title has every word: for the agent's owner, in every chat they wrote from (the dashboard, and chat-app accounts linked to them); for anyone else, in their own chats only; in a group, in that conversation's chats only (a thread's own, where threads are conversations of their own), for the owner too. Each fact the agent saves is private or public. Private facts about its owner (who they are, what they like, what they work on) are in every private chat of the owner's, on any channel, never in a group's; elsewhere the agent reaches them only with `memory_search`, which waits for the owner's review unless they allowed it (see "Tools in other people's conversations"). Public facts, what anyone who can talk to the bot may know (a name, how to address them, a language, public work), are in the prompt of every chat, other people's and groups' too, as is `SOUL.md`, the file the agent's settings page edits under "bootstrap files" (scheduled tasks and webhooks have `SOUL.md` only): up to 100 of them, the most recently used first, each cut to 2,000 characters, as many as fit in 4,000 (one that does not fit is left out, the next ones still given), and they do not age out. Everything the agent saves is private. In the owner's own private chats it may suggest that a fact be public (`suggest_public`); only the owner makes a fact public, from the dashboard: under the reply that saved it, or on the memory page, which filters by private, suggested public and public. A fact the agent only repeats keeps its visibility; a change by the agent to a public fact goes back to private, suggested public, until the owner approves the new text, and a fact it forgets is no longer shown. The owner's switch, either way, is audited as `memory.visibility`, and what others read while a fact was public cannot be taken back. This holds for the agent's memory tools: its file tools and shell commands can change its own files (`SOUL.md` among them), and, unless the agent runs under the namespace spawner with Landlock, its database too (it is outside the workspace, where Landlock keeps the tools from it), so file and shell access in chats that carry untrusted content is the boundary. A fact made private again gets its whole lifetime from then. `USER.md` is no longer read: on upgrade, a non-empty one became one public `identity` fact (key `USER.md`) and was renamed `USER.md.bak` (`USER.md.bak.1`, ... when that name was taken); if reading or saving it failed (logged), it is not tried again and the file is left as `USER.md`, unread; the agent's file tools can still read that file in any chat, so delete it if what it says should not stay in the workspace. The owner's messages on a linked chat-app account, outside groups, are remembered as the dashboard's are. History from before chats existed became each conversation's first chat.

In the dashboard chat, a message can be edited and a reply regenerated. Either starts a branch: the messages after that point stay stored on their own branch, `‹ 2/3 ›` under a message switches between its versions, and the agent sees only the branch on screen. In a channel conversation, `/retry` (or `/retry@botname`) answers the last message again. A branch does not undo what tools already did: messages sent and memories saved stay. For files, the owner is asked.

When a message is edited or a reply regenerated there and the replies it replaces changed files of the workspace, by whatever tool, the page lists them, and the owner puts them back, all or some, or keeps them. Those the replies alone changed are ticked. Not ticked, as one cannot tell whose the change is: a file changed since, or between two of the replies; one changed while something else was at work (another turn that used its tools, the curator, an approval being waited for); `SOUL.md`, `HEARTBEAT.md` and what is in `skills/`, which the dashboard writes too; and one older than the reply, which may have been moved here from a folder that is not followed, or unpacked with its old date. Nor is a file that is the only one left with what another held that is not put back, or with what these replies did not write: a draft you changed, say, that a later reply renamed. When some of the replies are older than what is kept, the page says so, and none is ticked. The files chosen are put back all or none: when one changed after it was listed, or cannot be written, nothing is, and the page asks again. What was put back is noted in the chat, and can be undone there for 30 days. For this the runtime keeps, in the agent's database, out of its tools' reach, the content of the workspace's files as they were last seen, before and after a turn that used tools that may write: files up to 5 MB, and 100 MB of them in all, as compressed; as much again for what they were before, the oldest forgotten first. A file past that is listed and cannot be put back. Not followed: workspaces of over 20,000 files; links; names that are not UTF-8; the modes of folders, and empty ones; `.git`, `.havn`, `.cache`, `node_modules`, `venv`, `.venv`, `__pycache__` and folders marked with a `CACHEDIR.TAG`; the agent's inbox, `.archive/` and `.curator/`; files outside the workspace; what a command left in the background does after its reply (unless another turn runs then); and, in chat apps, `/retry` and `/undo`, which keep the files. What a reply changed is kept for 30 days. Until then the content of a file that was deleted, a `.env` say, is still in the agent's database, also when its chat is deleted, and in what the database's file has not written over yet, and for as long as you keep them in backups.

### Chat titles

A model names each new chat from its first message, while the agent answers it (in a channel too); until then, and if that fails, the chat is named after the start of its first message, and a chat renamed by hand keeps its name. The model that writes titles is `[llm] title_model` in config.toml, set on the dashboard's models page or with `havn model title <provider:model>` (a small, cheap model does well); without one, each agent's own model writes them. A role's policy can name another (`"chat_titles": {"model": "..."}`) or turn titles off (`"chat_titles": {"enabled": false}`; in multi-user mode an agent cannot turn them back on, and a user with several roles has them when any of the roles does), and an agent's settings page turns them off for that agent. A message of files alone keeps their names as its chat's title. Changes apply on the agent's next start; a title model removed meanwhile gives way to the agent's own model.

### Tools in other people's conversations

The agent's memory, workspace and machine are its owner's. In a conversation with someone else (a person the owner admitted to a chat-app account, anyone on an `open` account), recent events are not put in the prompt, and the tools that reach them wait for the owner:

| Tools | The owner is asked |
|---|---|
| `shell`, `process`, `file_write`, `file_edit`, `view_image`, `transcribe`, `watch_video`, `generate_image`, `skill_manage`, `send_file`, `set_timezone`, MCP tools | **before** the call runs, shown its whole input |
| `memory_search`, `file_read`, `file_find`, `file_search` | **after** it ran, shown everything it gave (exactly what the model would get; past 4000 characters in all, the rest is left out of both, and both are told) |

The person is told the agent checks with its owner. The owner sees who asked, what they wrote and the call in the web chat and, when they linked an account of that chat app, in their own chat with the same bot, and answers there:

- **allow once** / **use**: the call runs, or the model gets what it gave, this once; what a reading tool, `transcribe`, `watch_video` or a subagent gave is not kept in the reply's steps, so later turns there do not have it;
- **always allow there**: for a reading tool, it answers in that conversation from now on without asking; for one that runs or changes things, only that exact call does (always allowing `shell` in a group would let anyone there run anything);
- **deny**, or no answer in 10 minutes: the model is told it was not allowed and not to say what it would have given, and further calls of that tool in that reply are refused without asking again.

The owner can add what not to say (in the web chat's box, or `/approve <id> not my address` in their chat), which the model gets with the result; with always allow it stays as the rule, given to the model in every later turn there (in the owner's own turns in a group, only with the result). The agent's settings page ("tools in other people's conversations") lists what is always allowed with its rules, to edit or revoke. There the owner can also allow a reading tool (`memory_search`, `file_read`, `file_find`, `file_search`) in every conversation with the agent, with a rule for what not to say: it then answers without asking in every conversation, so `file_read` everywhere lets anyone who can reach the agent read its files without the owner looking. A conversation's own entry for the tool keeps its rule; where that rule says nothing, the one for every conversation is given. The entry is listed, edited and revoked like the others, and audited as `agent.tool_access.allowed`. Tools that run or change things are never allowed everywhere. Only the owner decides, never someone in the conversation it is for; one question waits per conversation at a time, and a reply's calls ask one after another. A rule's `ask` (see "Policy") still asks about every such call, always allowed or not. The audit log records that it was asked and decided, not the call, what it gave or the note. Scheduled tasks made in someone else's conversation have no one to ask, and these tools are refused there; the owner's turns outside groups, heartbeats, the owner's tasks and what another agent of theirs asks (see "Subagents and asking other agents") use them as before (for the owner's turns in a group, see "Who is who" under "Group chats").

### Language

An agent's settings page sets the language of what Havn writes for it: English (the default) or 中文 (`config.language`, `"en"` or `"zh"`), set by the agent's owner. What the agent writes changes on its next start; what the gateway answers itself (commands it handles, approval notices, failure notes) changes at once. It covers the parts of the system prompt Havn adds (the platform's description, who and where the conversation is, saved facts, recent events, the summary, the time, saving without being asked), the replies to chat commands (`/help`, `/status`, `/whoami`, `/model`, `/think`, `/new`, `/compact`, `/undo`, `/usage`, `/approve`, ...), approval and queue notices, failure notes (a reply that failed, a message or file that did not reach the agent, a scheduled task that failed), the headings of the skills it is given, and the refusals of the memory tools. Tool names and descriptions stay English, which models follow best; the owner's `SOUL.md` and memories stay in the language they are written in; and the texts sent before a sender is paired are set per account in `channel_texts`. The agent answers people in their own language either way. In Chinese the agent's owner is 所有者.

### Subagents and asking other agents

An agent can hand a task to a subagent (`subagent_spawn`): it runs as the same agent, and subagents asked for in one reply run at once. For each, the agent picks a model among those its policy allows (`allowed_models`), how much it thinks (as `/think` takes it, within what that model takes; by default the chat's choice on the chat's model, else the model's own), and whether it sees the conversation so far (`context: fork`, its last 10 messages, the default) or starts with nothing but the task (`isolated`). A subagent shows in the steps of the reply that started it, with the model and thinking it ran with and its own steps, not as a chat of its own. Subagents get the agent's tools except `subagent_spawn`, `agent_query`, `set_timezone` and `schedule` (and those `context_toolsets.subagent.disabled` names), and up to `tool_rounds.subagent` rounds each; at most 8 run at once in an agent. A subagent whose model is unavailable falls back on its own, without the reply's model.

An agent can also ask another of its owner's agents, by its name (`agent_query`): "ask test1 what it found on the suppliers". The one asked is started when it does not run, gets the question as a message, and answers with its own memory, files, tools and model; a chat of the one asking has one conversation with it, so a second question goes on from the first. An agent that was asked can ask on, through at most four agents, and never one that is already waiting. An answer is waited for at most about nine minutes; after that the one asked goes on with what it began, and answers when it is asked again, while a question it had not come to is withdrawn. Stopping the reply that asked stops the one asked too. What was asked and answered shows in the steps of the reply that asked, and, read-only, in the chats of the agent that was asked.

The one asked does as it would for the owner, with the approvals its rules ask for: they come up in its own chat in the dashboard, and the one asking says so when none came for 20 seconds. Another agent's words are not the owner's, though. They change nothing in its memory, do not let it search the owner's chats, and set no task, setting or skill; the file tools do not write the files that tell it what to do (`SOUL.md`, `HEARTBEAT.md`, `USER.md`, `skills/`, `.havn/`) for them; no file is sent, and what a command leaves running is ended. A URL in a question or an answer can be read by the other agent only when the one that wrote it may read it. This keeps what one agent was talked into from staying in another; it is not a wall. `shell` can write any file of the workspace, and a command can detach itself (`setsid`), so where it matters, have it wait for approval, turn it off for such requests (`context_toolsets` with `agent_query`, which holds for the subagents it starts too), or keep the agent out of this altogether.

Only the owner's own turns, heartbeats and the owner's scheduled tasks ask other agents: not someone else's conversation, a group's or a webhook's call.

Both are in the agent's settings page ("working with other agents"), as the policy's `permissions.can_spawn_subagents` and `permissions.can_query_other_agents`. On a single-user gateway, and for the gateway's operators, both are on unless an agent's policy turns them off; for everyone else both follow the owner's role, and an agent cannot turn on one its owner's role has off. An agent with `can_query_other_agents` off neither asks nor is asked: turn it off for one that reads what others write, or that holds what the rest should not get at. Turning either on applies on the agent's next start; asking other agents stops at once when turned off.

#### Asking other people

An account comes with a **main agent**, and the people of a team reach each other through theirs (issue #463): "ask Li for the November numbers". Nobody else can be asked, and someone outside is told of as someone who does not exist; an account that had agents before is reached through the oldest, and its owner can name another on the agent's settings page.

Li's main agent prepares the answer from its memory and files, in a conversation of this request's own. It is told who asks and that this is not its owner; it does not search Li's chats nor read the web, what runs or changes something waits for Li as in any conversation that is not theirs, and the limits for another agent's words (above) hold. Li then sees who asks, what, and the answer, on the **requests** page, and in the chat apps linked to that agent a notice of it: send it, as it is or changed; send it and this person's from now on at once; or do not. What goes out is exactly what is in the box. "At once" is Li's to take back on the same page; until then what their agent finds in its memory and files can go to that person unseen, and that includes what was saved from Li's chats and files Li sent it.

Who asked has the answer in the same reply when it comes within two minutes, else as a message in the chat it was asked in, quoted and marked as the other's words; a scheduled task's is on the requests page. Of a refusal they learn only that there is no answer, as when none could be prepared. They can withdraw a request that is open, on their requests page; at most five are open with one person at a time. A question goes on from what was asked and *sent* before in the same chat. The gateway says who asks, not the agent. What an agent spends preparing an answer is counted on the one who asked first, not on whoever prepared it (below). Only someone's own turns ask people, not a group's, someone else's or another agent's, but for an agent preparing an answer, which asks on (below). Both see what was asked and sent, also after a restart; the audit log has that it happened, not what. The operator sees on the **people** page which agents each account has, whether they run and which is the main one, and decides by the teams who can ask whom: both people's agents need `can_query_other_agents`, which the roles of a team made from now on have on, and which a role or an agent's settings turn off. Whether they can still reach each other is checked again when an answer goes. An agent that does not run is started to prepare an answer, as by a message.

**Beyond the teams** (issue #459). The operator can open a team to all, on its page or with `havn team open <id>` (`--off` to close it): everyone then reaches its people, as accounting or IT are, and they answer anyone who asks. A **line** is an exception between two people, beside the teams: from one to the other, or both ways, with a reason, for 30 days unless said otherwise, on the **people** page (`POST /people/lines`) or with `havn user line add bob cyd --reason "the audit" [--both] [--days 90]` (`list`, `remove`). Taking it away leaves what the teams say; it ends by itself, and someone who leaves takes their lines along; the operators are told in their chat apps three days before one ends. The people page shows, for each person, whom they reach and who reaches them, each with why (the teams, or a line and its reason). Someone reached by a list (above) is still reached only by those on it. The audit log has `team.opened`, `user.line.added` and `user.line.removed`.

**Leads and the tree of teams** (issue #459). A team can have a lead, one of its people, named on the people page (`PUT /teams/{id}/lead`) or with `havn team lead <id> <name>` (`--none` for no lead). A team whose lead is in another team is under it, so the people page shows the teams as a tree from what the memberships already say (`GET /people/tree`), with each team's lead, its people, and whether it is open to all; a lead who leaves the team, or is disabled, leads it no more. Once one of the two at the ends of a line that holds joins or leaves a team, the line is up for **review** on the people page, and still holds meanwhile: the operator keeps it as it is (`POST /people/lines/{id}/keep`, `havn user line keep <id>`) or takes it away. The audit log has `team.lead_set` and `user.line.kept`.

**Files with an answer** (issue #459). While it prepares the answer, Li's agent can add files from its workspace with `send_file`, at most five. Li sees them on the requests page with the answer, downloads them, and can send it without any of them; an answer with files always waits for Li, also when Li's answers to that person go at once. Sent, each is copied into the inbox of the agent that asked, which is told where, and who asked downloads them from the requests page; files the outbox no longer keeps (after 30 days) are shown as gone and do not go. The audit log has `person.file_attached`, `person.file_dropped`, and the files with `person.answered`.

**Asking on** (issue #459). Preparing the answer, Li's agent can ask the people Li can ask, with `agent_query` as Li would. What it would ask waits for Li to send it, as it is or changed, or not, on the requests page (and Li is told in their chat apps): what an agent writes to another person goes as its owner looked at it. Those asked see who asks and for whom in the end ("Li, for Ada"), and decide what they give as anyone asked does. A request is asked on as far as each owner sends it on (Ada asks Li, Li's agent asks Chen, Chen's asks Wang, and so on), but no one twice in a chain, nor who asked first; the agent putting its answer together asks no one more. What was asked on is waited for, at most a day, and then given to Li's agent with who gave it, or that they did not and why, to put Li's answer together, saying where each part is from and what is missing. An answer with what others gave, or asked for someone further up, always waits for its owner, also when their answers to that person go at once. When a request ends, however it ends, what was asked on below it and is still open is withdrawn; a restart of the gateway ends what was being prepared, and what was asked on for it.

**Who pays** (issue #477). What the model calls of a chain spend, preparing answers, asking on and putting them together, at every step, is counted on the one who asked first: on the budget (`budget.max_tokens_per_day`) of the agent they asked with, and on their per-user caps of the key it uses, not on whoever prepared it. Once that budget for the day is used up, the agents of the chain stop and answer with what they have, saying that the budget of who asked first ran out; what was asked on below is withdrawn. The key that pays the provider is still the one the working agent uses (its owner's, or its team's), and that key's own caps hold. Only while the gateway waits for an agent's turn on a request is what it spends counted so. On the usage page it is listed apart: for the one who asked, what their requests cost in others' agents, by request, not by whom they went on to (also in their totals); for the one who prepared, what their agents did for others, which is not in their use, budget or an agent's `/usage`; for the operator, everyone's.

### Questions with buttons

An agent can ask the person it is talking to to choose among 2 to 10 options with the `ask_choice` tool (a question of at most 300 characters, options of at most 100). The message lists the options numbered. Where they can be shown, a question of one answer gets a button per option and a question of several answers a poll: in the web chat buttons and checkboxes, in Telegram buttons and a native poll, in Discord buttons and a menu that takes several choices. Elsewhere the person replies with the number(s). A press or a vote sends `/choose <question> <numbers>`, which the gateway turns into the person's next message to the agent, in the chat of the question, as `[Chosen with a button, for "<question>": "<option>"]` or `[Chosen in the poll "<question>": "<option>", ...]`. A question is answered once (once its answer reached the agent), only from its own conversation, and for 24 hours, at most 20 waiting per conversation (the oldest goes); a later press says it was already answered or expired. In a chat app the answer goes to the chat in use, which may be a newer one than the question's; the answer names the question. Questions are kept in the gateway's memory, so a restart forgets them. In the web chat a question shows in the chat it was asked in while that chat is on screen, until the page is reloaded; one asked in a chat not on screen is answered by typing. Buttons and polls are only the gateway's: those an agent puts on a message of its own are dropped.

### Voice messages

Voice notes and audio files (Ogg/Opus, MP3, M4A, WAV, WebM, FLAC; at most 20 MB) that reach an agent's inbox, from a chat app or uploaded in the web chat, are transcribed by the gateway when `[transcription]` is set. The transcript is kept next to the file (`<file>.txt`), and the agent gets it with the file, marked as a transcript of user-supplied audio; without `[transcription]`, or when transcription fails, the agent gets the file and a line saying it was not transcribed. A transcript is never taken for a command: commands are typed. The section applies without a restart.

With `[transcription]` set, agents also get a `transcribe` tool, which the gateway runs for them: the agent names an audio file of its own workspace (a recording, audio a tool downloaded or cut out of a video) and gets its transcript, marked as machine-made, made the same way and counted the same way. The gateway reads the file itself, at most 20 MB, a regular file reached without following any link, and takes it by its extension or else its first bytes. The agent can send any of its own files this way, so whatever its workspace holds may reach the transcription provider; a file that is not audio gives nothing useful. With an endpoint, an MP4 or WebM video goes as it is (OpenAI's endpoint takes the sound of both); with a model, a video, a WebM one too, and with either any other video (`.mov`, `.mkv`, `.avi`, ...), the agent is told to extract the sound first. There is no separate limit on how long the audio is: a call that takes more than 80 seconds, waiting included, is given up, telling the agent to cut the audio into parts, and a transcript longer than 20,000 characters is cut, which the agent is told. At most two calls run at once across all agents, apart from the voice notes sent in, and one at a time for a user's agents; the file is read once it is the call's turn. A user's agents may make 10 calls a minute together, and each is recorded in the audit log as `audio.transcribe` with the path. The policy permission `can_transcribe` (the agent's settings page, "transcribe audio") removes the tool, and in multi-user mode a role can forbid it. A policy that does not set it, one written before it among them, takes `can_fetch_web`'s value, which is on by default: a role or agent kept from reading the web is kept from transcribing too until `can_transcribe` is set. Rules about `file_read` (or `file_*`) apply to it, and disabling `file_read` in a context disables it too. In someone else's conversation it waits for the owner before it runs, shown the path, and what it gave is not kept for later turns there (see "Tools in other people's conversations"); in the owner's own chats, scheduled tasks and heartbeats it runs as their other tools do. Without `[transcription]` it is not offered, and a call made after the section was removed says that the gateway does not transcribe audio; an agent started before the section was added gets the tool on its next start.

What a transcription uses counts against the agent's daily token budget, the voice notes sent in to it too: a model's tokens, on the agent owner's credentials, or an endpoint's, on the operator's key. An endpoint's call is booked before it is sent, by how long the sound may be, erring long (a WAV's from its sample rate, channels and sample size, any other file's from its size at a low bit rate for its format, 1.5 KB a second for Ogg and WebM), at 10 tokens a second of sound plus 5 a second for the text, and refused when the budget has no room. It is then settled by what the endpoint says it used (tokens, or seconds at 10 tokens each), else kept at that estimate; a call sent that fails or runs out of time keeps the estimate too, as the endpoint may have done the work, and only one that could not be sent is not counted. It shows on the usage page under the provider `transcription` and the endpoint's model.

```toml
[transcription]
kind        = "endpoint"                   # an OpenAI-compatible /audio/transcriptions
base_url    = "https://api.openai.com/v1"  # default; Groq, a local whisper.cpp server, ...
model       = "gpt-4o-mini-transcribe"     # default
api_key_env = "OPENAI_API_KEY"             # default: the variable holding the key, in the gateway's environment (/etc/havn/havn.env)

# or: a model of [[llm.models]] that takes audio, asked for a transcript on the
# agent owner's credentials, within the agent's policy and budget
# kind  = "model"
# model = "openrouter:google/gemini-3.8-flash"
```

The key of an endpoint is read from the environment, never from config.toml; no key is sent when the variable is unset or empty (a local server). With `kind = "model"`, use an OpenRouter or Gemini model that takes audio (Anthropic models take none, and OpenAI's own API only WAV and MP3, while Telegram voice notes are Ogg/Opus); the model must be listed and allowed to the agent, and its tokens count against the agent's budget. A transcription of a file sent in that takes longer than 90 seconds is given up; at most four run at once.

### Videos

With `[video]` set, agents get a `watch_video` tool, which the gateway runs for them: the agent names a video of its own workspace and asks one question about it, and the gateway sends the video and the question in one request to the model of `[video]`, which is told to answer from what the video shows and says, to give times as MM:SS and to say when it cannot tell; the agent gets the answer, marked as machine-made. The agent's own model need not take video, so an agent on any model can ask. The gateway reads the file as `transcribe` does (a regular file reached without following any link, at most `max_mb`, 20 MB by default and 30 at most: while a video is sent, the gateway holds its base64 about three times over, some 80 MB of memory for 20 MB of video) and takes MP4, MOV, WebM and MPEG, by extension or else by their first bytes; another video (`.mkv`, `.avi`, an MPEG transport stream, ...) is refused, telling the agent to convert it first, an audio file, telling it to transcribe it, and anything else (an image, a `.ts` file that is TypeScript) as not a video. The agent may name a part of the video with `start` and `end` (seconds, MM:SS or HH:MM:SS): the gateway does not cut videos, so the whole video is sent and paid for and the model is told to look at that part only. A call that takes more than 80 seconds, waiting included, is given up, and an answer longer than 20,000 characters is cut, which the agent is told. One call runs at a time across all agents, others waiting their turn within those 80 seconds, and a user's agents may make 10 calls a minute together; each call that reads the file is recorded in the audit log as `video.watch` with the path and the part asked about, not the question. The model's tokens count against the agent's daily token budget, on the agent owner's credentials: a call is booked before it is sent by how long the video runs, as a video sent in a chat is counted (see the models section), and settled by what the provider says it used; a call given up once sent keeps its input booked, as the provider may have read the video. The policy permission `can_watch_video` (the agent's settings page, "watch videos") removes the tool, and in multi-user mode a role can forbid it; a policy that does not set it takes `can_transcribe`'s value, and so `can_fetch_web`'s when that is not set either. Rules about `file_read` (or `file_*`) apply to it, disabling `file_read` in a context disables it, and in someone else's conversation it waits for the owner before it runs, and what it gave is not kept for later turns there, as for `transcribe`. Without `[video]` it is not offered; an agent started before the section was added gets the tool on its next start.

```toml
[video]
kind   = "model"
model  = "openrouter:google/gemini-3.8-flash"  # a model of [[llm.models]] that takes video
max_mb = 20                                    # default: the largest video sent, at most 30
```

Use an OpenRouter or Gemini model that takes video: OpenRouter's is sent the video as a `video_url` data URL, Gemini's as inline data, which Gemini's API takes up to 20 MB of a request, base64 included, so a `gemini:` model is sent videos of up to about 15 MB and a larger one is refused (an OpenRouter route to the same model takes the whole `max_mb`); a model of any other provider is refused. A `max_mb` outside 1 to 30 is held to it, with a warning when the config is read. The model must be listed and allowed to the agent. The section applies without a restart.

### Pictures

With `[images]` set, agents get a `generate_image` tool, which the gateway runs for them: the agent describes a picture, and may name one of its workspace to change (PNG, JPEG or WebP, up to 15 MB, read as `transcribe` reads a file), a shape and a name; the gateway has the model of `[images]` make it, puts it in `images/` of the workspace and sends it to the conversation the agent answers (in a scheduled task it is only saved). The agent holds no key, and its own model need not make pictures.

```toml
[images]
model   = "openrouter:google/gemini-nano-banana-3"  # provider:model
per_day = 20                                        # default: pictures an agent makes a day (UTC)
```

The provider is `openrouter`, `openai` or `gemini`, called on the agent owner's credentials, or an `[llm.endpoints]` server with `api = "openai"` that has `/images/generations`, such as LocalAI, SGLang or vLLM-Omni; to change a picture it also takes `/images/edits` with the picture as `image[]`, which not all of them do. The model need not be in `[[llm.models]]`, as it answers no chat; a policy whose `allowed_models` names models must name it too. Pictures are priced each, which a token budget does not see well: so an agent makes at most `per_day` a day, a user's agents one at a time, and the usage page counts them apart. The tokens a provider says a picture took count against the agent's daily token budget and the credential's caps. What a provider refuses, for its content, the request or the credential, is not counted as a picture; one that did not come for another reason (it took over 280 seconds, a proxy gave up, the answer held none) is, as it may be paid for. Each is recorded in the audit log as `image.generated`, with its path, not the description. The policy permission `can_generate_images` (the agent's settings page, "make pictures") removes the tool, and in multi-user mode a role can forbid it; a policy that does not set it takes `can_transcribe`'s value, and so `can_fetch_web`'s. Rules about `file_read` apply to the picture it changes, and in someone else's conversation it waits for the owner before it runs. The picture is sent to the conversation with the tool's own leave, also where `send_file` is disabled; stopping a reply does not stop one being made. The section applies without a restart; an agent started before it was added gets the tool on its next start.

The dashboard's **media** page shows `[images]`, `[transcription]` and `[video]`, writes them to config.toml (the rest of the file stays as it is), takes one out, and tries each once on your credentials (a transcription service's with the gateway's key): a small picture, a second of a tone, two seconds of a red video. It writes no `api_key_env` that starts with `HAVN_`, the gateway's own. With `trust_header` it only shows them, without the address and the variable of a transcription service, as they are the operator's. `GET /settings/media`, `PUT /settings/media/{images|transcription|video}` with `{"version": ..., "set": {...} | null}` (audited as `settings.media.changed`) and `POST /settings/media/{...}/check` with `{"version": ...}` are behind it.

### Chat commands

A message that is only a command is answered by the gateway or the agent and never reaches the model, in a channel conversation and in the dashboard chat (where typing `/` lists them). `/name@botname` works too; an unknown command, or a command given words it does not take, gets a short answer saying so.

| Command | Does |
|---------|------|
| `/new` (`/reset`, `/clear`) | starts a new chat; the earlier one is kept |
| `/stop` | stops the reply being written |
| `/retry` | answers the last message again |
| `/undo` | takes back the last message and its reply; they stay stored as a version |
| `/status` | the agent, the chat's model and thinking, its title and length, replies waiting |
| `/model [name\|number\|default]` | lists the models the agent may use, or sets this chat's own; `/new` goes back to the agent's |
| `/think [off\|on\|level\|tokens\|default]` | shows or sets how much this chat's model thinks, within what its `thinking` offers |
| `/agent_model [name\|number\|default]` | sets the agent's model, as its settings page does, for every chat without one of its own |
| `/usage [days]` | the agent's model calls and tokens, per model (30 days by default) |
| `/approve [always] [id]`, `/deny [id]` | answer the step of this conversation waiting for approval: the one named by its request id, else the one that waited longest |
| `/allow <sender>`, `/allow group <id>` | the agent's owner, in their connected chat with the bot, lets in someone, or a group, the bot turned away (see [Who can reach a bot](#who-can-reach-a-bot)) |
| `/disconnect` | in a chat app, ends this account's link to a Havn account (see [Connecting a chat account](#connecting-a-chat-account)) |
| `/whoami` | who the gateway takes you for, and whether you may use the admin commands |
| `/help` (`/commands`) | lists them |

`/model`, `/think`, `/agent_model`, `/usage`, `/approve` and `/deny` spend the agent owner's credentials or let a step through, so only admins may use them: in the dashboard, the agent's owner; in a channel, the agent's owner once they connected that chat account to their Havn account (see [Connecting a chat account](#connecting-a-chat-account)), and the senders listed in the account's `admins` (none by default):

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
allow_from = ["tg:123456789", "tg:987654321"]
admins = ["tg:123456789"]
```

In a chat app whose adapter shows buttons (Telegram, Discord), the message saying a step waits for approval carries **Approve**, **Approve for this chat** and **Deny** when the person in that chat may decide: a press sends `/approve <id>`, `/approve always <id>` or `/deny <id>` for that request, as if typed, with the same checks; the bot takes the buttons off the message once one is pressed. A request decided meanwhile (in the web chat, or by another press) answers that it was already decided. Adapters without buttons show the text, which says how to answer by command.

A Telegram adapter that knows the command list sets it as the bot's command menu (`setMyCommands`) when it connects, so typing `/` in Telegram shows them. The Discord adapter sets them as the bot's slash commands, with a `text` option for those that take something after their name.

### Invite codes

Instead of adding every team member to `allow_from` and restarting the gateway, an operator can hand out one-time invite codes for an `allowlist` account:

```sh
havn invite create --channel telegram --account acme-bot           # expires in 24h
havn invite create --channel telegram --account acme-bot --expires 2h
```

The command prints a code such as `7K3M-QX9P-2HWD-RT4B` once. Send it to the person over a channel you trust (the way you hand out the code is what vouches for them). They message the code to the bot in a private chat, or open `https://t.me/<bot>?start=<code>`, which sends `/start <code>`; case, dashes and spaces don't matter. The gateway then adds their sender id to the account's allowlist, marks the code used, records a `channel_access.granted` audit entry and replies with a short welcome. The code itself is not passed to the agent. Their later messages reach the agent like those of anyone in `allow_from`.

- A code works once, only for the channel and account it was created for, and expires after `--expires` (default 24h, at most 30d). havn stores only its SHA-256 hash.
- A wrong, used, expired or revoked code gets the same answer ("That pairing code is not valid or has expired."), so a sender can't tell which. Each sender gets 5 attempts per account every 15 minutes; after that any code, a valid one too, is answered "Too many tries" until the 15 minutes are over. Failed attempts are logged.
- On `dm_policy = "open"` accounts everyone is already admitted, so codes are passed to the agent as ordinary messages.
- An invite code admits a sender; it does not connect them to a Havn account. For the operator's or an agent owner's own chat-app account, use **chat apps** > **connect** instead (see "Connecting a chat account"), or as well, if it is already admitted.

A sender who is not paired yet is answered and never reaches the agent: `/start` gets a welcome that asks for the pairing code, `/help` explains how to pair, and any other message "Not paired yet. Send your pairing code, or /help." Every message is answered, at most 3 a minute per sender (and to at most 10,000 senders at once per account), so a stranger cannot make the bot send more. Commands are read in any case, with or without `@botname`. The texts can be set per account, for a bot that speaks another language; a text left out or blank keeps the default, and changes apply without a restart:

```toml
[channel_texts.telegram.acme-bot]
welcome      = "你好！使用前请先配对：发送你拿到的配对码。"
unpaired     = "还没有配对。请发送配对码，或发送 /help。"
invalid_code = "配对码无效或已过期。"
help         = "这个机器人只回复已配对的人。请发送管理员给你的配对码。"
paired       = "配对成功，现在可以聊天了。"
too_many_tries = "尝试次数太多，请几分钟后再发送配对码。"
```

A text is cut to 2000 characters, and the gateway warns about texts for an account it does not declare.

The agent's owner can do the same from its settings page (see [Who can reach a bot](#who-can-reach-a-bot)). The operator manages invites and admitted senders with the same direct-database commands as `havn user` (no gateway restart needed):

```sh
havn invite list [--channel telegram] [--account acme-bot]   # status of each invite; codes are never shown again
havn invite revoke <invite-id>                               # an unused invite
havn access list [--channel telegram] [--account acme-bot]   # allow_from entries and invited senders
havn access revoke --channel telegram --account acme-bot tg:123456789
havn access revoke --all --account acme-bot [--channel telegram]   # every invited sender of the account
```

`access revoke` applies to the sender's next message, and the agent can no longer message them either. Entries in `allow_from` can only be removed from the config file; `access revoke` warns when a sender it removed is still listed there.

Invited senders are stored per account and outlive config edits. If an account is removed or switched to `open`, its grants stop applying but are kept, and apply again if the account comes back as `allowlist`. The gateway warns about such grants at start-up and `access list` marks them; clear them with `havn access revoke --all`.

### Group chats

A bot can be used in the groups of its platform (Telegram groups and supergroups, not broadcast channels; Discord servers' channels and their threads; Lark groups and their threads), set per account:

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
group_policy = "allowlist"           # "off" (the default), "allowlist" or "open"
allow_groups = ["tg:-1001234567890"] # with "allowlist"
```

- `off`: group messages are not used. A group that addresses the bot is told the bot is not used in groups yet, is listed for the owner as turned away, and the owner is told in their connected chat that groups are off for the bot and where to turn them on (no button, as letting the group in would do nothing yet).
- `allowlist`: the groups in `allow_groups`, and those the agent's owner lets in (see "Who can reach a bot"), may use it. A group not let in that addresses the bot is told it is not let in yet, is listed for the owner as turned away, and the owner is told in their connected chat with an **Allow the group** button (`/allow group <id>`). Talk in such a group that does not address the bot is not kept.
- `open`: every group the bot is added to. The agent can send to a group it was used in while the account is `open`.

A group let in lets its members use the bot there, and only there: it does not admit them to private chats.

**One conversation per group.** Everyone in a group shares one conversation with its own chats (`/new` starts another for all of them; `/retry` works in private chats only, since the last message may be someone else's). The reply goes to the group as a reply to the message it answers. Each message the agent gets says who wrote it: the name the platform shows (in quotes) and their sender id, and "your owner" when it is the agent's owner's connected account. Lines that members write that read like one of these labels are quoted.

**Servers and threads.** A platform whose groups are part of a larger one (Discord: a channel of a server) says so, and the server can be let in as a whole: the owner's notice of a channel turned away offers **Allow the whole server** and **Allow this channel**, and `allow_groups` and `/allow group` take either id. A channel may use the bot while it or its server is let in; letting in a server lets in all of it, channels made later included, for everyone in it. A thread in a channel is a conversation of its own, with its own chats, and replies go to it; the answer to a channel not let in goes to the channel, unless the thread was let in before. The agent may send only to channels and threads it has seen, while they or their server may use the bot; a server is not a place to send to (the gateway refuses one it knows, and an adapter refuses any). The agent is told the server, channel and thread a message was written in.

**When it answers.** The agent answers a message that addresses the bot: one that names it (`@acme_bot`), replies to one of its messages, or is a command. Other messages are not answered. The gateway keeps the last 30 of them per group (500 characters each, in memory only) and gives them to the agent with the next message that addresses it, as what was said since it was last addressed.

**Telegram's privacy mode.** It is on by default, and it is fixed for each group when the bot is added to it. While it is, Telegram gives the bot in a group only service messages (members joining and leaving, pins, a new title), commands meant for it (`/help@acme_bot`, or `/help` when it was the last bot to write there), replies to its messages and to messages meant for it, and messages sent via it: a mention that is not a reply never reaches it. Turn it off with BotFather (`/setprivacy`, Disable), then remove the bot from each group and add it again, as only that applies the change to a group; a group already let in stays let in. A bot that is an administrator of the group sees every message either way. The adapter says, for each group, whether the bot sees every message there, where it knows: from the mode the bot had when it was added, from its being an administrator there, or from a message only such a bot gets. Where it does not, or the gateway does not know (as after a restart, until the group writes again), the group's welcome asks members to reply to the bot or send it a command such as `/help@acme_bot`, and names a mention only where it is known to reach the bot. Where it is known not to, the owner who lets the group in is told how to turn privacy mode off, and the agent's settings page marks the group among those let in (not those in `allow_groups`, which it lists as ids).

**What reaches the bot.** An adapter may say which messages to the bot reach it in a group: a mention of it, a reply to one of its messages, or a command. A Lark bot without the permission to read every group message gets only the messages that mention it. The group's welcome then names only those. The owner who lets the group in is told that only those reach the bot, and that its adapter's README says how to let it see every message. Where the adapter does not say, as the Telegram and Discord adapters do not, the texts are as above.

**Who is who.** Whether a message is the owner's is decided per message. What the agent says in a group the whole group reads, and other members' lines come into the owner's turn too, so the owner's connected account there is not treated as in a private chat. Their turn is given none of what memory holds privately: no private facts, no recent events, and no prompt to save what they say unasked (the public facts it has, as every chat does); what they ask the agent to save is saved private, with no suggestion to make it public, though a fact it only repeats keeps its visibility. The tools in the table under "Tools in other people's conversations" wait for them as for anyone there, asked in their own chat with the same bot and in the web chat, and the request says they asked in the group, where always allowing it allows it for everyone there (for a tool that runs things, that exact call only); what they ask the agent to save or forget is done without asking. What the reading tools and subagents gave is not kept in a reply's steps for later turns, and the group's summaries never save facts to memory. Everyone else is someone other than the owner (see "Tools in other people's conversations"): their calls wait for the owner, who is asked in their own chat with the same bot and in the web chat, never in the group; the group is told the agent is checking with its owner, and the owner is shown what that member wrote. "Always allow there" applies to the group. In the group itself, `/approve` and `/deny` need the step's id, so the owner decides only a step they saw. A group's chats are not the owner's own: they are not searched with the owner's chats, and a task scheduled there is not the owner's.

### Who can reach a bot

An agent's settings page manages its bots without the CLI (**who can reach the bot**, owner only; `GET /agents/{id}/channel-access`). For each account bound to the agent, it sets who may write to it in private chats (`dm_policy`: those let in, or anyone) and in groups (`group_policy`: off, those let in, or any group it is added to). A change is written to the account's `[[channels.<channel>.accounts]]` table in config.toml, keeping the rest of the file (comments included), and applies at once, without a restart (`PUT .../channel-access/policy`, audited as `channel_account.policy.changed` with what it was). What it writes must load: if config.toml holds the account otherwise (an inline table), or has a hand edit the gateway could not load, the file is left as it is, nothing changes, and the page says why. Opening a bot to anyone asks first. With `trust_header` on, only config.toml sets them. Turning groups on lets the owner be told again of the groups turned away while they were off; a group cannot be let in while they are off. It lists:

- the senders in `allow_from` (changed in config.toml only);
- the senders let in by an invite or connect code, or by the owner, and whether each is connected to a Havn account (the owner's own is marked). **remove** takes their access back from their next message (`DELETE .../channel-access/senders`); the owner's own connected account stays let in while it is connected.
- the invite codes made for it. **make an invite code** (1 hour to 30 days) shows a code once, with a `t.me` link when the bot's username is known; an unused one can be revoked. Connect codes are their users' own and are not listed.
- the groups it may be used in: those in `allow_groups`, those let in by the owner (**remove**), and with `open` those it was used in (while groups are `off`, none is used, but those let in stay for when they are on). A server let in as a whole is marked as one, and a channel let in names its server and, a server's channel, is named as its adapter last called it, renamed since or not, whichever of it and its server was let in first;
- the senders and groups it turned away recently, a group by its title and a server's channel with its server, which **let in the whole server** lets in with every channel in it: who, about how many times (counted as often as they are answered, at most 3 a minute), when last, and the start of what they last said, with anything that reads as a pairing code left out. **let in** admits them (`POST .../channel-access/senders`), and **dismiss** forgets them. Each account keeps the 100 who wrote last, for 30 days. Someone let in otherwise (`allow_from`, a code, the owner's connected account) who sends a code that does not work is not listed.

A sender can also be let in by id.

When someone the bot turns away writes, and the agent's owner connected their own account on that channel, the owner is told in their chat with the same bot (Telegram delivers it only if they have started that bot): who wrote and what, as plain text, with an **Allow** button that sends `/allow <sender>`. They are told once a day per sender, and about at most 5 senders an hour per account. The setting on the same page turns this off (`config.notify_unpaired = false`). Only the agent's owner can use `/allow`; it lets the sender in to the bot the owner sends it to. It lets in only an id that bot has seen, turned away or let in: a group's or a server's as a group, with or without the word `group`, and a sender's as a sender (`/allow group` with a sender's id is refused). An id it has not seen is answered so, and nothing is let in; the turned away are kept for 30 days after they last wrote (the last 100 per bot), so for an older notice, have them write to the bot again.

A sender let in is told they can talk now. Letting in, removing and making or revoking a code are audited as `channel_access.granted` (with `"by": "owner"`), `channel_access.revoked`, `channel_invite.created` and `channel_invite.revoked`.

### Connecting a chat account

A Havn user can connect their own Telegram account (or another chat app's) to their Havn account, without the operator. An agent's owner should connect the account they talk to its bot from: until then, the bot answers it as someone else's (see "Admitted or connected"). On an agent's settings page, **chat apps** > **connect** makes a pairing code for each channel account the agent is bound to; it works once, for 10 minutes. The person sends it to the bot, or opens the link shown beside it, which sends `/start <code>`. The gateway then admits the sender as an invite does, links the sender to the Havn user who made the code, and replies "Connected to Havn account <name>."

- A linked sender who owns the agent may use the admin commands (`/model`, `/approve`, ...) without being listed in `admins`; `admins` stays for people without a Havn account.
- A linked sender may write to the bots of every agent of the same user without another code.
- A sender is one user's, and a user has one sender per channel: linking again replaces the earlier link, and the earlier sender loses what the user's codes gave it. A code for a sender linked to another user is refused ("already connected to another Havn account"): the person sends `/disconnect` to the bot first, which ends the link whoever it is to (`havn access unlink --channel telegram tg:123` does the same for the operator). A sender who can already write to the bot links with the link (`/start <code>`) too; a plain invite code sent that way is left for its person.
- Links are listed, and removed, under **chat apps** on any agent's settings page (`GET` and `DELETE /me/channel-links`). Disconnecting takes back the access the user's codes gave the sender; an admission they had otherwise (`allow_from`, an invite) stays.
- An account bound to several agents (`[[bindings]]`) sends its messages to the first; only that agent's owner can make codes for it.
- Links are per channel, so an adapter's sender ids must be the same person on every account of the channel, as Telegram's user ids are. On Lark a sender is its `union_id`, the same person in every custom app of the tenant (an earlier Lark adapter gave the per-app `open_id`). Each message names the id its sender went by before, and the gateway notes it for the account (audited as `channel_sender.alias_noted`) and keeps what it had under the old id: the old id's admission counts for the new one, both ways (the agent may write to either), so the old id's chats, scheduled tasks and replies on their way still reach the person; an old id in `allow_from` or `admins` still matches, and the gateway's log says to replace it. Only the link moves to the new id, as a user has one sender per channel, and only when the account the message came through knows the old id (it admitted or turned it away, or a code was used by it there): an account cannot take the link of another account's sender. An account keeps at most 4 earlier ids per sender, the newest and the one whose link moved. The account's adapter is trusted here: one whose token leaks could name such an id as an earlier id of an id it chooses, which would then be that person on every account of the channel (see [Security Model](#security-model)). A link the new id has already stays, and the old one's goes. Either is audited as `channel_link.moved`, with the users of both when one was dropped. Once the link moved, the old id's chats are listed under **in chat apps** with the new id's. A gateway before 0.2.17 does not take the new ids, and the adapter sends it the old ones. Going back: an adapter that gives the old ids again finds their admissions and chats where they were, but a link that moved is under the new id, so connect again; a gateway before 0.2.17 cannot open the database this one migrated, so going back to one means the backup taken before the update (`havn restore`), which has no new ids, while an adapter that keeps giving them (the Lark adapter does, once a gateway took them) comes to it with senders it does not know: its README says how to give the old ids again. `havn access list` shows who each sender is linked to. Creating a code and linking and unlinking are audited as `channel_link.code_created`, `channel_link.created` and `channel_link.removed`.
- Codes made with `havn invite create` keep working as before: they admit a sender and link them to no one.

**Chat-app chats in the web chat.** Once connected, a user's chats with an agent in that chat app are listed in the agent's web chat too, under **in chat apps**, marked with the app (`GET /agents/{id}/channel-chats`); only their own, never other people's chats with the agent. One opens read-only: its messages, and the versions `/retry` and `/undo` left, which can be switched as in a web chat. In place of the message box a line says the chat lives in the app and continues there, with **continue on the web** (`POST /agents/{id}/chats/{chat}/move`). That moves it for good: it becomes one of the user's web chats, the app's next message starts a new chat if it was the app's current one, scheduled tasks made in it deliver to the web chat from then on, and the bot says in the app that the chat moved. It is refused while a reply runs or waits in the chat, and happens in order with the app's messages, so none lands in the chat once it moved. The bot names an earlier chat that moved, so it is not taken for the current one. Moves are audited as `chat.moved_to_web`. The files an agent sent are listed and downloaded only for the user's own chats, web or linked, not the ones it sent other people in a chat app.

The link needs the bot's username on the account; without it the page shows only the code:

```toml
[[channels.telegram.accounts]]
id           = "acme-bot"
bot_username = "acme_bot"    # the Telegram bot's username, for https://t.me/acme_bot?start=<code>
```

The reply to a link can be set like the other texts, with `{name}` for the account's name: `linked = "已连接到 Havn 账号 {name}。"` under `[channel_texts.<channel>.<account>]`.

## Capability Packs

Some agent workloads need capabilities havn doesn't build into core (browser, code interpreter, vendor CLI). Havn provides generic primitives — bind mounts, tmpfs mounts, seccomp allowances — and external capability packs wire them together. Packs live in separate repositories and install under `/opt/havn/<pack>/`. `havn update` lists them but does not update them: run a pack's newer `setup.sh` (see "Upgrading").

| Pack | Repository | Description |
|------|-----------|-------------|
| Browser | [havn-pack-browser](https://github.com/amplimit/havn-pack-browser) | Playwright CLI + Chromium for web browsing |
| Video | [havn-pack-video](https://github.com/amplimit/havn-pack-video) | The `/watch` skill (claude-video) + ffmpeg: frames, contact sheets and captions of a video, its sound for `transcribe`, clips |
| Semantic | [havn-pack-semantic](https://github.com/amplimit/havn-pack-semantic) | `search_files` and `search_chats`: the workspace's text files and the owner's past chats searched by meaning and by words, in any language (multilingual-e5-small, on the CPU; Havn 0.3.3 or later) |

## Contributing

Pull requests are welcome. Before yours is merged, sign the [Contributor License Agreement](CLA.md), once, by commenting on it:

    I have read the CLA and I sign it.

The `cla` check on the pull request says whether its opener, its commit authors and its co-authors (by their GitHub noreply address) have signed; a commit's author email has to be linked to a GitHub account for it to count. What it cannot tell from GitHub (an author without a linked account, another co-author, a commit in the owner's or a bot's name that the account did not sign as its committer, such as the owner's "Update branch" merges) it lists for the owner to check by hand. Co-authors that are AI assistants (Claude, by its `noreply@anthropic.com` address, and accounts GitHub marks as bots, such as Copilot) need not sign: what they produced is part of the contribution of the person who submits it, who answers for it under the agreement; other assistants go to the owner. Signatures are kept on the `cla-signatures` branch, with the version of the agreement signed. The agreement lets Havn's copyright holder offer it under other terms as well as the AGPL; you keep the copyright in your contributions.

## License

Copyright 2025-2026 Steven Chen, carrying on business as Amplimit

Licensed under the GNU Affero General Public License, version 3 only (`AGPL-3.0-only`). See [LICENSE](LICENSE) for details. Havn 0.2.17 and earlier releases are under the Apache License, Version 2.0, and stay so.

In short (the licence itself is what counts): running Havn as it is released asks nothing of you. If you modify it and let people use it over a network, the AGPL asks you to offer them the source of your modified version (section 13). Conveying Havn, modified or not, comes with sections 4 to 6: the licence and notices passed on, the source (or a way to get it) with any binaries, and, for a modified version, notices saying that it was modified and when.

The dashboard's sidebar and the `/help` reply in a chat link Havn's source: the `HAVN_SOURCE_URL` the build was made with, else the tag of its version in the repository (`repository` in `Cargo.toml` and `apps/dashboard/package.json`), which is the source of a release. A modified Havn builds with `HAVN_SOURCE_URL`, in the environment of both `cargo build` and the dashboard's `npm run build`, set to the source it runs.

The channel adapters and capability packs above are separate programs, which speak to Havn over its channel protocol or run as tools, and are under their own licence (Apache-2.0).

Each release tarball carries `LICENSE` and `THIRD-PARTY-NOTICES.txt`: the licences of the Rust crates its binaries are built from (with the files and data some of them bundle, such as hayro's PDF fonts, CMaps, glyph names and font metrics), of what they are statically linked with (the Rust standard library, and musl libc and LLVM's libunwind as zig builds them), and of the npm packages of the dashboard `havn-gateway` embeds, with those Next.js vendors and the Tailwind CSS that ships. The release build makes the notices with [cargo-about](https://github.com/EmbarkStudios/cargo-about) and `contrib/notices/`, and fails when a dependency is under a licence `deny.toml` does not allow, or when `contrib/notices/about.toml`'s list differs from it. `install.sh` puts both files in `/usr/local/share/doc/havn` (next to the prefix the binaries go to); `havn update` replaces only the binaries.
