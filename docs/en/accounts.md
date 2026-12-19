# Accounts and multi-user mode

**English** | [简体中文](../zh/accounts.md)

<a id="accounts"></a>
## Accounts

Off by default. Turned on, the dashboard asks everyone to sign in with a name and a password, at one address: each person sees their own agents, with their chats, memory, skills and settings, and nobody else's. A company with single sign-on uses [that](#multi-user-mode-behind-an-sso-proxy) instead, where whoever leaves loses access with their company account and a second factor is that system's. A gateway uses one of the two: it does not start with both.

```sh
lanting login on ada                    # on the gateway's host; or on the dashboard's settings page
lanting user invite bob                 # or on its people page
```

Each prints a link, good once and for 24 hours, by which the person chooses their own password (at least 12 characters). Nobody signs up by themselves, and nobody sees or sets another's password. Whoever forgot theirs gets another link, from the **people** page or with `lanting login link bob`; that is also the way back in for the operator. `lanting login off` turns it off, signs everyone out and keeps the accounts. All of it holds at once, without a restart.

**Who may do what.** The gateway's first user, whose agents were there before, is its *operator*: they change on the dashboard what is the whole gateway's (models, media, skills for every agent and the rules on skills, dreaming's defaults, protecting secrets, browsing workspaces, bots' policies), make teams, and add people. `lanting user operator bob` names another, `--remove` takes it back. Everyone else has what members have [with `trust_header`](#multi-user-mode-behind-an-sso-proxy): their role's policy holds, which their agents' settings can only narrow, and the gateway's pages are there to read. Where this README says that with `trust_header` only config.toml changes something, the dashboard refuses it to everyone but the operator. Nobody reads another's chats, memory, files or secrets, and the dashboard gives the operator no way to; but who can give someone a link can also use it themselves, so an operator is someone to trust. A link used shows: the person's own password stops working, and the audit log has it. Put people in a [team](policy.md#policy) to share credentials and give them a policy; a team's administrator adds them by the name they sign in with.

**Someone who leaves** is disabled, on the people page or with `lanting user disable bob`: they are signed out at once, cannot sign in, and their agents stop and do not start. Their scheduled tasks and webhooks do nothing meanwhile. Nothing is deleted, and `lanting user enable bob` lets them in again; their agents start when they are next used.

**In front of it** there is still a proxy with a certificate, as a password must not cross a network in the clear, an office's neither; the gateway refuses to listen beyond loopback itself. Forward `dashboard_listen` only: `listen`, the port of the CLI, the agents and the channel adapters, asks for no login, so whoever has a shell on the gateway's host can do everything. Add the public address to `allowed_origins` in config.toml, in the line `lanting setup` wrote (a key is there once), and pass the `Host` header on:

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

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
server {
    listen 443 ssl;
    server_name lanting.example.com;
    # ssl_certificate …
    client_max_body_size 50m;
    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Prefix "";
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 1h;
    }
}
```

Passwords are kept as Argon2id hashes in the gateway's database. A browser holds a random token in a cookie (`HttpOnly`, `SameSite=Lax`, `Secure` over https) of which the database has a hash; it is signed out after 30 days unused, when its person signs it out (the **account** page lists them), or changes their password on another. After five wrong passwords for a name each further try waits, up to 30 seconds, except on browsers the person signed in on before (a second cookie, `lanting_browser`, tells them): someone who keeps guessing keeps no one out of theirs. On a new browser in such a case, a link lets them in. Sign-ins, failed ones, links and changes are in the audit log (`login.*`, `user.*`), those made on the host too, with `on_host`; a try with a name nobody has is in the gateway's log. A [backup](install.md#backup-and-restore) has the accounts with the hashes of their passwords, but no browser's sign-in and no link.

<a id="multi-user-mode-behind-an-sso-proxy"></a>
## Multi-user mode behind an SSO proxy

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

- The operator creates teams (`lanting team add <name> --admin <user-id>`; with accounts also on the dashboard). Team roles define what each member's agents may do.
- Team admins can set any policy on their team's roles, but for `can_run_wake_checks`, which is the operator's to turn on. Appoint them with care.
- A per-agent policy override can only narrow the member's role policy.

The gateway reads the user's identity from one header, `trust_header.header` (default `X-User-ID`), and only on connections from an `allowed_proxies` peer. It resolves the value to a Lanting user in this order:

1. When `match_user_id` is on and the value is an internal user id in canonical form (lowercase, hyphenated): that user. `match_user_id` defaults to on for `X-User-ID` and off for any other header. Turn it on for another header only if users cannot choose their own names at the identity provider, otherwise a user could take another user's internal id as their name.
2. The user whose external id equals the value. Matching is exact and case-sensitive: `Alice@example.com` and `alice@example.com` are different identities, so provision the value exactly as your proxy emits it. External ids are visible ASCII (inner spaces allowed), without commas, and cannot be UUIDs.

Anything else gets 403; users are never created on the fly. A request carrying the header more than once is refused. The header name cannot be one HTTP already uses (`Host`, `Cookie`, `Authorization`, `Connection`, ...).

Provision users with the value the proxy will send:

```sh
lanting user add --external-id alice@example.com --display-name "Alice"   # generates the internal id
lanting user add 0190a3c4-... --display-name "Bob"                         # internal id only (X-User-ID setups)
lanting user list                                                          # id, name, external id
lanting user set-external-id <existing-id> ops@example.com                 # e.g. the single-user bootstrap user
lanting user set-external-id <existing-id> --clear
```

Point the SSO proxy at `dashboard_listen`. Its `/api` is the same API as `listen`, under the same rule: the identity header is read only from an `allowed_proxies` peer, so with the proxy on the gateway host `allowed_proxies = ["127.0.0.1/32"]` covers it. Route the UI, `/api` and `/ws` through the SSO proxy, without unauthenticated paths: a path the proxy skips would pass through whatever header the client sent. The web chat's WebSocket is accepted from the page's own origin (its scheme and `Host`) or from one in `allowed_origins`, so have the proxy pass the `Host` header on (oauth2-proxy does by default, nginx with `proxy_set_header Host $host`), or list the dashboard's public origin there.

### oauth2-proxy

oauth2-proxy (a current v7 release) in front of the dashboard, all on one host, with a TLS-terminating proxy in front of oauth2-proxy. `--pass-user-headers` (on by default) makes oauth2-proxy replace `X-Forwarded-User` and `X-Forwarded-Email` on every request it forwards upstream, WebSocket upgrades included:

```sh
oauth2-proxy \
  --http-address=127.0.0.1:4180 \
  --upstream=http://127.0.0.1:3000/ \
  --provider=oidc --oidc-issuer-url=https://sso.example.com \
  --client-id=lanting --client-secret-file=/etc/oauth2-proxy/client-secret \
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
lanting user add --external-id alice@example.com --display-name "Alice"
```

`X-Forwarded-User` carries the OIDC `sub` claim. Many providers (Keycloak, Authentik) use a UUID there, which cannot be an external id, so key users on the email. When oauth2-proxy runs as an nginx `auth_request` endpoint instead of in front of the dashboard, start it with `--set-xauthrequest` and copy its `X-Auth-Request-Email` response header into the forwarded request as in the next recipe.

### nginx `auth_request` with Authelia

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
    proxy_set_header X-Forwarded-Prefix "";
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
lanting user add --external-id alice --display-name "Alice"   # the Authelia username
```

The same pattern works for any other proxy that replaces a header with the authenticated user's name. With Cloudflare Access, use `header = "Cf-Access-Authenticated-User-Email"` and set `allowed_proxies` to the address `cloudflared` connects from. Lanting does not check the `Cf-Access-Jwt-Assertion` token, so the origin must be reachable only through `cloudflared`, and an Access bypass policy forwards requests nobody has authenticated.
