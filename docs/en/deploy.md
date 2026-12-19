# Deploying Lanting at a company

**English** | [简体中文](../zh/deploy.md)

This is the short path for whoever installs Lanting for a company: one server, everyone signing in to the dashboard at one address, each with agents of their own. Each step links to the page with the details.

## What you need

- **A Linux server** you have root on, used for Lanting only. Ubuntu 24.04 LTS is what it is tested on. The kernel needs user namespaces, cgroup v2, seccomp and Landlock (5.13 or newer, with `landlock` in its `lsm=` list); `lanting doctor` checks Landlock and cgroup v2. macOS, Windows and ordinary Docker containers cannot run it.
- **Memory and CPU for the agents in use.** An agent starts when it is first used and keeps running, also across a restart of the gateway, until it is stopped or its owner is disabled. Each is held to its role's limits, by default 512 MB of memory, one CPU and 64 processes; the gateway itself is small.
- **A domain name and a reverse proxy with a certificate** (Caddy, nginx or the like), as passwords must not cross a network in the clear.
- **A key for a model provider**: Anthropic, OpenRouter, an endpoint that speaks the OpenAI or Anthropic API, or a model server of your own (see [Models](models.md)).
- Ports: the dashboard listens on `127.0.0.1:3000` and the gateway's API on `127.0.0.1:8080`. Only the dashboard goes through the proxy (and, if you use [webhooks](automation.md#webhooks), `/hooks/` to `127.0.0.1:8080`); the API asks for no login and stays on the host.

## 1. Install and start

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | bash
install -d -m 700 /etc/lanting && install -m 600 /dev/null /etc/lanting/lanting.env
nano /etc/lanting/lanting.env             # LANTING_AGE_KEY='a long passphrase of your own'
systemctl enable --now lanting
lanting doctor                         # no failures; warnings about the key or models can wait
```

The installer downloads a static binary (checked against the release's SHA-256), installs the missing network tools, and sets up a systemd unit that runs the gateway as root, which isolating agents needs. `LANTING_AGE_KEY` encrypts the model keys and the agents' secrets on disk; it must not contain `'` or `\`. Keep it somewhere apart from the server and its backups, as nothing can be decrypted without it. Details: [Installing and upgrading](install.md).

## 2. Add the models

```bash
lanting credential add anthropic sk-ant-...        # a key for your own agents
lanting model add anthropic:claude-sonnet-4-6      # the first model added is the default
```

The models are the whole gateway's. A key is not: one added like this is yours, the operator's, and other people's agents do not use it. They use a key of their team's (step 5), or one each person adds on their own **credentials** page. Details: [Models](models.md).

## 3. Turn on sign-in

Choose one of the two; a gateway does not start with both.

**Accounts of Lanting's own**, for a company without single sign-on:

```bash
lanting login on <your-name>           # prints a link to choose your password
```

The link points at `http://127.0.0.1:3000`, so open it through a tunnel from your own machine: `ssh -L 3000:127.0.0.1:3000 <server>`, then the link in your browser. It works once, for 24 hours; `lanting login link <your-name>` makes another. You are the *operator*, who manages the whole gateway on the dashboard. Steps 4 and 5 are for this way.

**Your single sign-on** (oauth2-proxy, Authelia, or any proxy that passes the signed-in user in a header): whoever leaves the company loses access with their company account. Set it up as [Multi-user mode behind an SSO proxy](accounts.md#multi-user-mode-behind-an-sso-proxy) says, after step 2: once it is on, `lanting model add` and `lanting credential add` are refused, and models change in config.toml only. There the proxy, not Lanting, stands in front of the dashboard; people are added with `lanting user add --external-id <what the proxy sends for them, such as their email> --display-name <name>`, teams with `lanting team add <name> --admin <user-id>` and `lanting team add-member <team-id> <user-id> --as-member`, and someone who leaves with `lanting user disable`. Each person creates their first agent on the dashboard, and a team's admins add its key there.

Until sign-in is on, whoever can open the dashboard can do everything, so turn it on before the next step makes it reachable.

## 4. Put it on your domain

Point the proxy at `127.0.0.1:3000`, pass the `Host` header and WebSocket upgrades on, and add the address to `allowed_origins` in `/root/.config/lanting/config.toml`:

```toml
allowed_origins = ["http://localhost:3000", "http://127.0.0.1:3000", "https://lanting.example.com"]
```

```
# Caddy
lanting.example.com {
    reverse_proxy 127.0.0.1:3000 {
        header_up -X-Forwarded-Prefix
    }
}
```

An nginx example is on [Accounts and multi-user mode](accounts.md#accounts).

### Under a path of a shared host

One host name can hold several Lantings, each under a path of its own, such as `https://app.lanting.dev/schen/`. Lanting has no setting for it: the proxy strips the path before it forwards and names it in the `X-Forwarded-Prefix` header, and the gateway puts it in front of every address it answers with (pages, scripts, the API, the web chat, redirects, cookies). A request without the header is answered as at the root, so a tunnel to `127.0.0.1:3000` works as before. The header is taken from a loopback peer, or with `trust_header` from `allowed_proxies` only, and dropped from anyone else; a trusted proxy that sends anything but one segment of a path (letters, digits and `. _ ~ -`; a trailing `/` is dropped, and `/` alone is the root) is answered 400. One segment, as a browser sends the cookies of `/a` to `/a/b` too: no Lanting is under another's path.

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
# The address as the browser sent it, query included, without /schen.
map $request_uri $schen_uri { "~^/schen(?<rest>/.*)$" $rest; default /; }
server {
    listen 443 ssl;
    server_name app.lanting.dev;
    # ssl_certificate …
    client_max_body_size 50m;
    location = /schen { return 301 /schen/; }
    location /schen/ {
        proxy_pass http://127.0.0.1:3000$schen_uri;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Prefix /schen;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
    }
    # Webhooks, if you use them, on the gateway's listen address.
    location /schen/hooks/ {
        proxy_pass http://127.0.0.1:8080/hooks/;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Prefix "";
    }
}
```

Not `proxy_pass http://127.0.0.1:3000/;`: with a path after the address, nginx forwards the request's path as it has decoded it, `%2F` become `/` and `..` are resolved, so `/schen/api/agents/<id>/memory/a%2F..%2F..%2Fsecrets` reaches the gateway as `/api/agents/<id>/secrets`. A memory key, chat, skill folder, MCP server or secret whose name has a `/` in it could then not be read or deleted, and forgetting a memory an agent saved as `../../<another agent's id>` would delete that agent. `$request_uri` is the path as the browser sent it, which the map only takes `/schen` off. The webhooks are the other way round: they go to `listen`, which asks for no login, so there nginx forwards the path it resolved, the one it matched `/schen/hooks/` against. As the browser sent it, that path could be `/schen/api/…/..%2F..%2F..%2Fhooks/x`, which nginx takes for a webhook and the gateway would take for its API.

`allowed_origins` takes the origin, without the path: `"https://app.lanting.dev"`. A webhook is then called at `https://app.lanting.dev/schen/hooks/<id>`. A proxy passes on headers the browser sent unless it sets them itself, so one that serves Lanting at the root of its host clears this one, as the examples here and on [Accounts and multi-user mode](accounts.md#accounts) do (`proxy_set_header X-Forwarded-Prefix "";` in nginx, `header_up -X-Forwarded-Prefix` in Caddy). Run no Lanting at the root of a host name that has Lantings under its paths: the root one's `__Host-` cookies are for `Path=/`, so the browser sends them to every path, to gateways that are not theirs. An answer the header changed is `Cache-Control: private` and every answer to a trusted peer has `Vary: X-Forwarded-Prefix`, so a CDN in front of the proxy, such as Cloudflare, does not keep pages or scripts under a path for others; it does not keep them for the instances under a path either. A CDN rule that caches whatever the origin says (Cloudflare's "Ignore cache-control header") undoes this.

Under a path the sign-in cookies are `__Secure-lanting_session` and `__Secure-lanting_browser` with `Path=/schen` (still `HttpOnly`, `SameSite=Lax` and `Secure`), so the browser sends each Lanting on the host its own and no other; at the root they are the `__Host-` cookies of the whole host, as before. The dashboard keeps what the browser stores (theme, language, drafts) per path as well. To the browser, the Lantings on one host name, and every other page on it, are still one origin: a script on any of them can call any Lanting there, and the browser sends that Lanting's cookies along. So they are one trust domain, and one flaw in any of them reaches all. A `__Secure-` cookie, unlike a `__Host-` one, can also be set by any page of the domain and its subdomains: when two of the same name come, Lanting takes neither, and that browser is signed out until the other is cleared. Serve on such a host name, and on the domain around it, only what you trust as much as the dashboard.

`lanting login on` and `lanting login link` print the link with the origin from `allowed_origins`, which has no path: open it with the path before `/join` (`https://app.lanting.dev/schen/join#…`). Links made on the **people** page have the path when the page itself was opened under it (`https://app.lanting.dev/schen/people`); opened through a tunnel, the page makes them with the origin from `allowed_origins` and no path, so add it the same way.

## 5. Add people, teams and keys

- On the **people** page, invite each person. The page shows a link once: send it to them yourself, as Lanting sends no mail. It works once, for 24 hours, to choose their own password. Each account comes with a main agent.
- On the **teams** page, make the departments and put people in them with a role. A role's policy says what their agents may do: tools, network, models, a daily token budget.
- **Give each team a key**, on its **credentials** tab, with a daily cap if you like. People's agents use their team's key; without one, and without a key of their own, they cannot answer.

People of a team can ask each other through their agents, and hand each other tasks if you turn tasks on. Someone who leaves is disabled on the people page: they are signed out at once and their agents stop; nothing is deleted. Details: [Accounts](accounts.md), [Policy](policy.md), [Asking other people](people.md), [Tasks](tasks.md).

## 6. Back up

`lanting backup` writes one archive with the gateway's and every agent's database, the agents' files and the config, while everything keeps running. Run it daily with the systemd timer on [Installing and upgrading](install.md#backup-and-restore), and copy the archives off the server. Restoring needs the same `LANTING_AGE_KEY`.

## 7. Upgrade

```bash
sudo lanting update            # the latest release; --check only tells what is newer
```

It backs up first, replaces the binaries, restarts the gateway and checks that it answers; if it does not, the previous binaries come back, and if the databases were migrated already, put back the backup it made (`lanting-backup-before-<version>-…` in root's home): `systemctl stop lanting`, `lanting restore --force <archive>`, `systemctl start lanting`. The dashboard shows when a newer release is out, and a release's notes say what to look out for when you upgrade.

## Before you let people in

- `lanting doctor` shows no failures, and `curl -s 127.0.0.1:8080/healthz` answers.
- Sign-in is on, and the dashboard is reachable only through the proxy, over https.
- Every team has a key, and someone who is not the operator has had an answer from their agent.
- `LANTING_AGE_KEY` is kept somewhere apart from the server, and a backup has been restored once on another machine.
- The roles of your teams allow what you mean their agents to do, and no more. See [Security model](security.md) for what agents can and cannot reach.
