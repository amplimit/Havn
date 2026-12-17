# Deploying Havn at a company

**English** | [简体中文](../zh/deploy.md)

This is the short path for whoever installs Havn for a company: one server, everyone signing in to the dashboard at one address, each with agents of their own. Each step links to the page with the details.

## What you need

- **A Linux server** you have root on, used for Havn only. Ubuntu 24.04 LTS is what it is tested on. The kernel needs user namespaces, cgroup v2, seccomp and Landlock (5.13 or newer, with `landlock` in its `lsm=` list); `havn doctor` checks Landlock and cgroup v2. macOS, Windows and ordinary Docker containers cannot run it.
- **Memory and CPU for the agents in use.** An agent starts when it is first used and keeps running, also across a restart of the gateway, until it is stopped or its owner is disabled. Each is held to its role's limits, by default 512 MB of memory, one CPU and 64 processes; the gateway itself is small.
- **A domain name and a reverse proxy with a certificate** (Caddy, nginx or the like), as passwords must not cross a network in the clear.
- **A key for a model provider**: Anthropic, OpenRouter, an endpoint that speaks the OpenAI or Anthropic API, or a model server of your own (see [Models](models.md)).
- Ports: the dashboard listens on `127.0.0.1:3000` and the gateway's API on `127.0.0.1:8080`. Only the dashboard goes through the proxy (and, if you use [webhooks](automation.md#webhooks), `/hooks/` to `127.0.0.1:8080`); the API asks for no login and stays on the host.

## 1. Install and start

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash
install -d -m 700 /etc/havn && install -m 600 /dev/null /etc/havn/havn.env
nano /etc/havn/havn.env             # HAVN_AGE_KEY='a long passphrase of your own'
systemctl enable --now havn
havn doctor                         # no failures; warnings about the key or models can wait
```

The installer downloads a static binary (checked against the release's SHA-256), installs the missing network tools, and sets up a systemd unit that runs the gateway as root, which isolating agents needs. `HAVN_AGE_KEY` encrypts the model keys and the agents' secrets on disk; it must not contain `'` or `\`. Keep it somewhere apart from the server and its backups, as nothing can be decrypted without it. Details: [Installing and upgrading](install.md).

## 2. Add the models

```bash
havn credential add anthropic sk-ant-...        # a key for your own agents
havn model add anthropic:claude-sonnet-4-6      # the first model added is the default
```

The models are the whole gateway's. A key is not: one added like this is yours, the operator's, and other people's agents do not use it. They use a key of their team's (step 5), or one each person adds on their own **credentials** page. Details: [Models](models.md).

## 3. Turn on sign-in

Choose one of the two; a gateway does not start with both.

**Accounts of Havn's own**, for a company without single sign-on:

```bash
havn login on <your-name>           # prints a link to choose your password
```

The link points at `http://127.0.0.1:3000`, so open it through a tunnel from your own machine: `ssh -L 3000:127.0.0.1:3000 <server>`, then the link in your browser. It works once, for 24 hours; `havn login link <your-name>` makes another. You are the *operator*, who manages the whole gateway on the dashboard. Steps 4 and 5 are for this way.

**Your single sign-on** (oauth2-proxy, Authelia, or any proxy that passes the signed-in user in a header): whoever leaves the company loses access with their company account. Set it up as [Multi-user mode behind an SSO proxy](accounts.md#multi-user-mode-behind-an-sso-proxy) says, after step 2: once it is on, `havn model add` and `havn credential add` are refused, and models change in config.toml only. There the proxy, not Havn, stands in front of the dashboard; people are added with `havn user add --external-id <what the proxy sends for them, such as their email> --display-name <name>`, teams with `havn team add <name> --admin <user-id>` and `havn team add-member <team-id> <user-id> --as-member`, and someone who leaves with `havn user disable`. Each person creates their first agent on the dashboard, and a team's admins add its key there.

Until sign-in is on, whoever can open the dashboard can do everything, so turn it on before the next step makes it reachable.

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

## 5. Add people, teams and keys

- On the **people** page, invite each person. The page shows a link once: send it to them yourself, as Havn sends no mail. It works once, for 24 hours, to choose their own password. Each account comes with a main agent.
- On the **teams** page, make the departments and put people in them with a role. A role's policy says what their agents may do: tools, network, models, a daily token budget.
- **Give each team a key**, on its **credentials** tab, with a daily cap if you like. People's agents use their team's key; without one, and without a key of their own, they cannot answer.

People of a team can ask each other through their agents, and hand each other tasks if you turn tasks on. Someone who leaves is disabled on the people page: they are signed out at once and their agents stop; nothing is deleted. Details: [Accounts](accounts.md), [Policy](policy.md), [Asking other people](people.md), [Tasks](tasks.md).

## 6. Back up

`havn backup` writes one archive with the gateway's and every agent's database, the agents' files and the config, while everything keeps running. Run it daily with the systemd timer on [Installing and upgrading](install.md#backup-and-restore), and copy the archives off the server. Restoring needs the same `HAVN_AGE_KEY`.

## 7. Upgrade

```bash
sudo havn update            # the latest release; --check only tells what is newer
```

It backs up first, replaces the binaries, restarts the gateway and checks that it answers; if it does not, the previous binaries come back, and if the databases were migrated already, put back the backup it made (`havn-backup-before-<version>-…` in root's home): `systemctl stop havn`, `havn restore --force <archive>`, `systemctl start havn`. The dashboard shows when a newer release is out, and a release's notes say what to look out for when you upgrade.

## Before you let people in

- `havn doctor` shows no failures, and `curl -s 127.0.0.1:8080/healthz` answers.
- Sign-in is on, and the dashboard is reachable only through the proxy, over https.
- Every team has a key, and someone who is not the operator has had an answer from their agent.
- `HAVN_AGE_KEY` is kept somewhere apart from the server, and a backup has been restored once on another machine.
- The roles of your teams allow what you mean their agents to do, and no more. See [Security model](security.md) for what agents can and cannot reach.
