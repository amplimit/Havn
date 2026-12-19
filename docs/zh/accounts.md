# 账号与多用户模式

[English](../en/accounts.md) | **简体中文**

<a id="accounts"></a>
## 账号

默认关闭。开启后，所有人都在同一个地址用用户名和密码登录 Dashboard：每个人只看得到自己的 Agent 及其聊天、记忆、技能和设置，看不到别人的。已有单点登录的公司请改用[单点登录](#multi-user-mode-behind-an-sso-proxy)：离职者的公司账号停用后即失去访问权限，双重验证也由该系统负责。一个网关只使用其中一种：两者同时开启时它不会启动。

```sh
lanting login on ada                    # 在网关的主机上；或在 Dashboard 的设置页面
lanting user invite bob                 # 或在它的“账号”页面
```

两条命令都会打印一个链接，只能用一次，24 小时内有效，对方通过它自己设置密码（至少 12 个字符）。没有人可以自行注册，也没有人能看到或设置别人的密码。忘记密码的人可以再要一个链接：在**账号**页面生成，或运行 `lanting login link bob`；运维者自己进不去时也用这个办法。`lanting login off` 会关闭登录，让所有人退出登录，并保留账号。以上操作都立即生效，无需重启。

**谁能做什么。** 网关的第一个用户，也就是原有 Agent 的所有者，是它的*运维者*：他们可以在 Dashboard 上更改属于整个网关的内容（模型、媒体、提供给每个 Agent 的技能和技能规则、记忆沉淀的默认值、保护密钥、浏览工作区、机器人的策略），创建团队，并添加账号。`lanting user operator bob` 可以再指定一位运维者，加上 `--remove` 则收回。其他人的权限与[使用 `trust_header`](#multi-user-mode-behind-an-sso-proxy) 时的成员相同：受其角色策略约束，Agent 的设置只能收窄它；属于网关的页面只能查看。本文中凡是说启用 `trust_header` 时只能在 config.toml 中更改的内容，Dashboard 也会拒绝运维者以外的所有人更改。任何人都不能读取别人的聊天、记忆、文件或密钥，Dashboard 也不为运维者提供这样的途径；但能给别人生成链接的人自己也能使用该链接，因此运维者必须是值得信任的人。链接被使用会留下痕迹：本人原来的密码会失效，审计日志中也有记录。把大家加入[团队](policy.md#policy)，就能让他们共用凭据并遵守同一套策略；团队管理员按登录用的用户名添加他们。

**有人离开时**，在“账号”页面或用 `lanting user disable bob` 停用其账号：对方会立即退出登录，无法再登录，其 Agent 会停止且不再启动，其定时任务和 webhook 在此期间也不会执行任何操作。不会删除任何内容，`lanting user enable bob` 可以重新启用；其 Agent 会在下次使用时启动。

**在它前面**仍需要一个带证书的代理，因为密码不能以明文经过网络，办公室的网络也不例外；网关自己拒绝监听回环以外的地址。只转发 `dashboard_listen`：`listen` 是命令行、Agent 和渠道适配器使用的端口，不要求登录，因此任何能在网关主机上使用 shell 的人都可以做任何事。把公开地址加入 config.toml 的 `allowed_origins`，加在 `lanting setup` 写好的那一行里（同一个键只能出现一次），并让代理传递 `Host` 请求头：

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

密码以 Argon2id 哈希的形式保存在网关的数据库中。浏览器在 cookie 中持有一个随机令牌（`HttpOnly`、`SameSite=Lax`，经 https 时为 `Secure`），数据库只保存它的哈希；30 天未使用、本人让它退出（**你的账号**页面会列出已登录的浏览器），或本人在另一个浏览器上修改了密码时，它就会退出登录。同一个用户名输错五次密码后，之后每次尝试都要等待，最长 30 秒；本人以前登录过的浏览器除外（由另一个 cookie `lanting_browser` 识别），因此一直猜密码的人无法把别人挡在自己的浏览器之外。在这种情况下，新的浏览器可以用链接登录。登录、失败的登录、链接和各项更改都记录在审计日志中（`login.*`、`user.*`），在主机上进行的也会记录，并标注 `on_host`；用不存在的用户名进行的尝试记录在网关的日志中。[备份](install.md#backup-and-restore)包含账号及其密码的哈希，但不包含任何浏览器的登录状态和链接。

<a id="multi-user-mode-behind-an-sso-proxy"></a>
## 在 SSO 代理之后运行多用户模式

如需在非回环地址上暴露服务，请配置反向代理并启用 trust-header 模式：

```toml
listen = "0.0.0.0:8080"

[trust_header]
enabled = true
# 允许设置身份头的对端（即你的代理发起连接的地址）；
# 其他对端一律返回 403。为空表示仅限回环地址。
allowed_proxies = ["192.0.2.10/32"]
# 携带用户身份的请求头（默认 "X-User-ID"）。
header = "X-Forwarded-Email"
```

在 trust-header（多用户）模式下，以及对使用[账号](#accounts)时运维者以外的所有人：

- 运维者创建团队（`lanting team add <name> --admin <user-id>`；使用账号时也可以在 Dashboard 上创建）。团队角色定义每个成员的 Agent 能做什么。
- 团队管理员可以为其团队的角色设置任何策略，但 `can_run_wake_checks` 除外，它只能由运维者开启。请谨慎任命。
- 每个 Agent 的策略覆盖只能收窄成员的角色策略。

网关从一个请求头 `trust_header.header`（默认 `X-User-ID`）读取用户身份，且只接受来自 `allowed_proxies` 对端的连接上的该头。它按以下顺序将该值解析为兰亭用户：

1. 当 `match_user_id` 开启且该值是规范形式（小写、带连字符）的内部用户 id 时：对应该用户。`match_user_id` 对 `X-User-ID` 默认开启，对其他请求头默认关闭。只有在用户无法在身份提供方自行选择名称时，才应为其他请求头开启它，否则用户可能把别人的内部 id 用作自己的名称。
2. 外部 id 与该值相等的用户。匹配是精确且区分大小写的：`Alice@example.com` 和 `alice@example.com` 是不同的身份，因此请严格按代理发出的值配置。外部 id 为可见 ASCII 字符（允许中间有空格），不含逗号，且不能是 UUID。

其他情况一律返回 403；用户不会被自动创建。请求中该头出现多次时会被拒绝。请求头名称不能是 HTTP 已在使用的名称（`Host`、`Cookie`、`Authorization`、`Connection` 等）。

使用代理将发送的值来创建用户：

```sh
lanting user add --external-id alice@example.com --display-name "Alice"   # 自动生成内部 id
lanting user add 0190a3c4-... --display-name "Bob"                         # 仅内部 id（X-User-ID 部署）
lanting user list                                                          # id、名称、外部 id
lanting user set-external-id <existing-id> ops@example.com                 # 例如单用户引导时创建的用户
lanting user set-external-id <existing-id> --clear
```

将 SSO 代理指向 `dashboard_listen`。其 `/api` 与 `listen` 提供相同的 API，并遵循同样的规则：只从 `allowed_proxies` 对端读取身份头，因此代理与网关在同一主机时，`allowed_proxies = ["127.0.0.1/32"]` 即可覆盖。UI、`/api` 和 `/ws` 都要经过 SSO 代理路由，不要留未认证的路径：代理跳过的路径会把客户端发送的任何请求头原样放行。Web 聊天的 WebSocket 只接受来自页面自身源（其 scheme 和 `Host`）或 `allowed_origins` 中所列源的连接，因此请让代理转发 `Host` 头（oauth2-proxy 默认如此，nginx 需 `proxy_set_header Host $host`），或在其中列出 Dashboard 的公开源。

<a id="oauth2-proxy"></a>
### oauth2-proxy

oauth2-proxy（当前的 v7 版本）位于 Dashboard 之前，全部部署在同一主机上，oauth2-proxy 之前再放一个终止 TLS 的代理。`--pass-user-headers`（默认开启）使 oauth2-proxy 在转发到上游的每个请求（包括 WebSocket 升级请求）中替换 `X-Forwarded-User` 和 `X-Forwarded-Email`：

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

`X-Forwarded-User` 携带 OIDC 的 `sub` claim。许多提供方（Keycloak、Authentik）在此使用 UUID，而 UUID 不能作为外部 id，因此请以邮箱作为用户标识。若 oauth2-proxy 作为 nginx 的 `auth_request` 端点运行，而不是位于 Dashboard 之前，请使用 `--set-xauthrequest` 启动它，并像下一个示例那样将其 `X-Auth-Request-Email` 响应头复制到转发的请求中。

<a id="nginx-auth_request-with-authelia"></a>
### nginx `auth_request` 配合 Authelia

nginx 终止 TLS，询问 Authelia 请求是否已认证，并将 Authelia 的 `Remote-User` 响应头复制到发往 Dashboard 的请求中。`proxy_set_header` 会替换客户端发送的任何 `Remote-User`：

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
lanting user add --external-id alice --display-name "Alice"   # Authelia 用户名
```

同样的做法也适用于其他任何会把某个请求头替换为已认证用户名的代理。使用 Cloudflare Access 时，设置 `header = "Cf-Access-Authenticated-User-Email"`，并把 `allowed_proxies` 设为 `cloudflared` 发起连接的地址。兰亭不校验 `Cf-Access-Jwt-Assertion` 令牌，因此源站必须只能经由 `cloudflared` 访问；此外，Access 的 bypass 策略会转发未经任何认证的请求。
