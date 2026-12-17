# Deploying Havn at a company

**English** | [简体中文](../zh/deploy.md)

This is the short path for whoever installs Havn for a company: one server, everyone signing in to the dashboard at one address, each with agents of their own. Each step links to the page with the details.

## What you need

- **A Linux server** you have root on, used for Havn only. Ubuntu 24.04 LTS is what it is tested on. The kernel needs user namespaces, cgroup v2, seccomp and Landlock (5.13 or newer, with `landlock` in its `lsm=` list); `havn doctor` checks all of them. macOS, Windows and ordinary Docker containers cannot run it.
- **Memory and CPU for the agents that run at once.** Each running agent is held to its role's limits, by default 512 MB of memory, one CPU and 64 processes; the gateway itself is small. Agents that nobody uses do not run.
- **A domain name and a reverse proxy with a certificate** (Caddy, nginx or the like), as passwords must not cross a network in the clear.
- **A key for a model provider**: Anthropic, OpenRouter, an endpoint that speaks the OpenAI or Anthropic API, or a model server of your own (see [Models](models.md)).
- Ports: the dashboard listens on `127.0.0.1:3000` and the gateway's API on `127.0.0.1:8080`. Only the dashboard goes through the proxy; the API asks for no login and stays on the host.

## 1. Install and start

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash
install -d -m 700 /etc/havn && install -m 600 /dev/null /etc/havn/havn.env
$EDITOR /etc/havn/havn.env          # HAVN_AGE_KEY='a long passphrase of your own'
systemctl enable --now havn
havn doctor                         # no failures
```

The installer downloads a static binary (checked against the release's SHA-256), installs the missing network tools, and sets up a systemd unit that runs the gateway as root, which isolating agents needs. `HAVN_AGE_KEY` encrypts the model keys and the agents' secrets on disk: keep it somewhere apart from the server and its backups, as nothing can be decrypted without it. Details: [Installing and upgrading](install.md).

## 2. Add a model

```bash
havn credential add anthropic sk-ant-...        # or openrouter, or an endpoint of your own
havn model add anthropic:claude-sonnet-4-6      # the first model added is the default
```

Keys can also be added per team on the dashboard, so that a department's agents use its own key and budget. Details: [Models](models.md).

## 3. Turn on sign-in

Choose one of the two; a gateway does not start with both.

- **Accounts of Havn's own**, for a company without single sign-on: `havn login on <your-name>` prints a link by which you choose your password. You are the *operator*, who manages the whole gateway.
- **Your single sign-on** (oauth2-proxy, Authelia, or any proxy that passes the signed-in user in a header): whoever leaves the company loses access with their company account. See [Multi-user mode behind an SSO proxy](accounts.md#multi-user-mode-behind-an-sso-proxy).

Until sign-in is on, whoever can open the dashboard can do everything, so turn it on before the next step makes it reachable. Meanwhile, reach it over an SSH tunnel: `ssh -L 3000:127.0.0.1:3000 <server>`, then `http://localhost:3000`.

## 4. Put it on your domain

Point the proxy at `127.0.0.1:3000`, pass the `Host` header and WebSocket upgrades on, and add the address to `allowed_origins` in `/root/.config/havn/config.toml`:

```toml
allowed_origins = ["http://localhost:3000", "http://127.0.0.1:3000", "https://havn.example.com"]
```

```
# Caddy
havn.example.com {
    reverse_proxy 127.0.0.1:3000
}
```

An nginx example is on [Accounts and multi-user mode](accounts.md#accounts).

## 5. Add people and teams

On the dashboard's **people** page, invite each person: they get a link, good once for 24 hours, to choose their own password. Each account comes with a main agent. On the **teams** page, make the departments and put people in them with a role; a role's policy says what their agents may do (tools, network, models, a daily token budget). People of a team can ask each other through their agents, and hand each other tasks if the operator turns tasks on. Someone who leaves is disabled on the people page: they are signed out at once and their agents stop; nothing is deleted. Details: [Accounts](accounts.md), [Policy](policy.md), [Asking other people](people.md), [Tasks](tasks.md).

## 6. Back up

`havn backup` writes one archive with the gateway's and every agent's database, the agents' files and the config, while everything keeps running. Run it daily with the systemd timer on [Installing and upgrading](install.md#backup-and-restore), and copy the archives off the server. Restoring needs the same `HAVN_AGE_KEY`.

## 7. Upgrade

```bash
sudo havn update            # the latest release; --check only tells what is newer
```

It backs up first, replaces the binaries, restarts the gateway and checks that it answers; if it does not, the previous binaries come back. The dashboard shows when a newer release is out. A release's notes say what to look out for when you upgrade.

## Before you let people in

- `havn doctor` shows no failures, and `curl -s 127.0.0.1:8080/healthz` answers.
- Sign-in is on, and the dashboard is reachable only through the proxy, over https.
- `HAVN_AGE_KEY` is kept somewhere apart from the server, and a backup has been restored once on another machine.
- The roles of your teams allow what you mean their agents to do, and no more. See [Security model](security.md) for what agents can and cannot reach.
