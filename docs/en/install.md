# Installing and upgrading

**English** | [简体中文](../zh/install.md)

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

<a id="run-under-systemd"></a>
### Run under systemd

On hosts running systemd, `install.sh` installs a reference unit at `/usr/local/lib/systemd/system/havn.service` (source: [contrib/systemd/havn.service](../../contrib/systemd/havn.service), also in the release tarball). It is not enabled. It runs the gateway as root with `HOME=/root`, so it uses the config and data under `/root` (install.sh runs `havn setup` for root when it installs the unit), reads `HAVN_AGE_KEY` from `/etc/havn/havn.env`, and restarts on failure:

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

<a id="backup-and-restore"></a>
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
