# 在公司部署兰亭

[English](../en/deploy.md) | **简体中文**

本页写给在公司安装兰亭的人，走最短的路径：一台服务器，所有人在同一个地址登录 Dashboard，每人有自己的 Agent。每一步都链接到写有细节的页面。

## 需要准备什么

- **一台 Linux 服务器**，你有 root 权限，且只用来跑兰亭。测试环境是 Ubuntu 24.04 LTS。内核需要支持 user namespace、cgroup v2、seccomp 和 Landlock（5.13 或更新，且 `lsm=` 列表里有 `landlock`）；`lanting doctor` 会检查 Landlock 和 cgroup v2。macOS、Windows 和普通 Docker 容器都无法运行。
- **够在用的 Agent 用的内存和 CPU。** Agent 第一次被使用时启动，之后一直运行（网关重启后也会重新启动），直到被停止或其所有者被停用。每个 Agent 都受其角色的上限约束，默认是 512 MB 内存、一个 CPU、64 个进程；网关本身占用很小。
- **一个域名，以及带证书的反向代理**（Caddy、nginx 等），因为密码不能在网络上明文传输。
- **一个模型服务商的 key**：Anthropic、OpenRouter、兼容 OpenAI 或 Anthropic API 的端点，或者你自己的模型服务器（见[模型](models.md)）。
- 端口：Dashboard 监听 `127.0.0.1:3000`，网关的 API 监听 `127.0.0.1:8080`。只有 Dashboard 经过代理对外（如果用到 [Webhook](automation.md#webhooks)，再把 `/hooks/` 转到 `127.0.0.1:8080`）；API 不要求登录，只留在本机。

## 1. 安装并启动

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | bash
install -d -m 700 /etc/lanting && install -m 600 /dev/null /etc/lanting/lanting.env
nano /etc/lanting/lanting.env             # LANTING_AGE_KEY='一段你自己定的长口令'
systemctl enable --now lanting
lanting doctor                         # 没有失败项；关于口令或模型的警告可以先不管
```

安装脚本会下载静态编译的程序（按发布的 SHA-256 校验），补装缺少的网络工具，并装好以 root 运行网关的 systemd 服务，隔离 Agent 需要 root。`LANTING_AGE_KEY` 用来加密磁盘上的模型 key 和 Agent 的密钥，里面不能有 `'` 和 `\`。请把它保存在服务器和备份之外的地方，没有它什么都解不开。细节见[安装与升级](install.md)。

## 2. 添加模型

```bash
lanting credential add anthropic sk-ant-...        # 你自己的 Agent 用的 key
lanting model add anthropic:claude-sonnet-4-6      # 第一个添加的模型是默认模型
```

模型是整个网关共用的，key 不是：这样添加的 key 只属于你这个运维者，别人的 Agent 不会用它。别人的 Agent 用的是所在团队的 key（第 5 步），或者每个人在自己的**凭据**页面添加的 key。细节见[模型](models.md)。

## 3. 开启登录

两种方式选一种；两种同时开启时网关不会启动。

**兰亭自带的账号**，适合没有单点登录的公司：

```bash
lanting login on <你的名字>             # 打印一个设置密码的链接
```

链接指向 `http://127.0.0.1:3000`，所以要在你自己的电脑上通过隧道打开：先运行 `ssh -L 3000:127.0.0.1:3000 <服务器>`，再在浏览器里打开这个链接。链接 24 小时内有效，只能用一次；`lanting login link <你的名字>` 可以重新生成。你就是*运维者*，在 Dashboard 上管理整个网关。第 4、5 步是针对这种方式的。

**你们的单点登录**（oauth2-proxy、Authelia，或任何能把已登录用户放在请求头里传过来的代理）：离职的人随公司账号一起失去访问权限。完成第 2 步之后，按[在 SSO 代理之后运行多用户模式](accounts.md#multi-user-mode-behind-an-sso-proxy)配置：开启以后，`lanting model add` 和 `lanting credential add` 都会被拒绝，模型只能在 config.toml 里改。这时站在 Dashboard 前面的是你们的代理，不是兰亭；添加人员用 `lanting user add --external-id <代理为此人传来的值，比如邮箱> --display-name <名字>`，添加团队用 `lanting team add <名字> --admin <用户 id>` 和 `lanting team add-member <团队 id> <用户 id> --as-member`，离职的人用 `lanting user disable` 停用。每个人在 Dashboard 上自己创建第一个 Agent，团队的 key 由团队管理员在 Dashboard 上添加。

开启登录之前，任何能打开 Dashboard 的人都能做任何事，所以要在下一步对外开放之前开启。

## 4. 接上你的域名

让代理指向 `127.0.0.1:3000`，转发 `Host` 请求头和 WebSocket 升级，并把这个地址加进 `/root/.config/lanting/config.toml` 的 `allowed_origins`：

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

nginx 的示例见[账号与多用户模式](accounts.md#accounts)。

### 放在共用主机名的一个路径下

一个主机名下可以放多个兰亭，各占一个路径，例如 `https://app.lanting.dev/schen/`。兰亭里没有对应的配置项：代理在转发前去掉这个路径，并用 `X-Forwarded-Prefix` 请求头告诉网关，网关把它加在回复里的每个地址前面（页面、脚本、API、网页聊天、重定向、cookie）。不带这个请求头的请求按根路径回答，所以经隧道访问 `127.0.0.1:3000` 和以前一样。这个请求头只认来自回环地址的，启用 `trust_header` 时只认 `allowed_proxies` 里的，其他来源带来的一律丢弃；可信代理发来的值如果不是路径里的一段（由字母、数字和 `. _ ~ -` 组成；末尾的 `/` 会被去掉，单独一个 `/` 就是根路径），回答 400。只允许一段，是因为浏览器会把 `/a` 的 cookie 也发给 `/a/b`：不能有兰亭放在另一个兰亭的路径下面。

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }
# 浏览器发来的原始地址（含查询串），去掉 /schen。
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
    # 如果用 webhook：转到网关的 listen 地址。
    location /schen/hooks/ {
        proxy_pass http://127.0.0.1:8080/hooks/;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Prefix "";
    }
}
```

不要写成 `proxy_pass http://127.0.0.1:3000/;`：`proxy_pass` 的地址后面带了路径时，nginx 转发的是它解码、规范化之后的路径，`%2F` 变成 `/`，`..` 被合并，于是 `/schen/api/agents/<id>/memory/a%2F..%2F..%2Fsecrets` 到网关时成了 `/api/agents/<id>/secrets`。这样一来，名字里带 `/` 的记忆 key、聊天、技能目录、MCP 服务器和密钥都无法读取或删除；agent 如果存了一条 key 为 `../../<另一个 agent 的 id>` 的记忆，点“忘记”就会删掉那个 agent。`$request_uri` 是浏览器发来的原始路径，上面的 map 只去掉了 `/schen`。webhook 正好相反：它转到不要求登录的 `listen`，所以那里让 nginx 转发规范化之后的路径，也就是它拿来匹配 `/schen/hooks/` 的那个。按浏览器发来的原样，这个路径可能是 `/schen/api/…/..%2F..%2F..%2Fhooks/x`：nginx 把它当成 webhook，网关却会把它当成 API。

`allowed_origins` 里写源，不带路径：`"https://app.lanting.dev"`。webhook 的调用地址则是 `https://app.lanting.dev/schen/hooks/<id>`。代理会把浏览器发来的请求头原样转发，除非自己设置了同名的头，所以把兰亭放在主机根路径下的代理要清掉这个头，本页和[账号与多用户模式](accounts.md#accounts)里的示例都这样做了（nginx 里写 `proxy_set_header X-Forwarded-Prefix "";`，Caddy 里写 `header_up -X-Forwarded-Prefix`）。已经有兰亭放在路径下的主机名，根路径上就不要再跑兰亭：根路径实例的 `__Host-` cookie 是 `Path=/` 的，浏览器会把它发给每个路径，也就发给了不属于它的网关。被这个头改变过的回答带 `Cache-Control: private`，回给可信代理的每个回答都带 `Vary: X-Forwarded-Prefix`，所以代理前面的 CDN（例如 Cloudflare）不会把带路径的页面或脚本存下来给别人用；路径下的实例也因此用不上 CDN 缓存。CDN 上如果设了不管源站缓存头、一律缓存的规则（Cloudflare 的“Ignore cache-control header”），这层保护就失效了。

在路径下，登录用的 cookie 是 `__Secure-lanting_session` 和 `__Secure-lanting_browser`，带 `Path=/schen`（仍然是 `HttpOnly`、`SameSite=Lax`、`Secure`），浏览器只把各个兰亭自己的 cookie 发给它自己；在根路径下仍是整个主机的 `__Host-` cookie，和以前一样。Dashboard 存在浏览器里的东西（主题、语言、草稿）也按路径分开。对浏览器来说，同一个主机名下的几个兰亭，连同这个主机名下的其他页面，仍是同一个源：其中任何一个页面里的脚本都能调用这里的任何一个兰亭，浏览器会带上那个兰亭的 cookie。所以它们是同一个信任域，任何一处有漏洞都会波及全部。和 `__Host-` 不同，`__Secure-` cookie 也能被这个域名及其子域名下的任何页面写入：同名的 cookie 来了两个时，兰亭两个都不认，这个浏览器会处于登出状态，直到另一个被清掉。这样的主机名，以及它所在的域名下，只放和 Dashboard 一样可信的东西。

`lanting login on` 和 `lanting login link` 打印的链接用的是 `allowed_origins` 里的源，没有路径：打开时在 `/join` 前加上路径（`https://app.lanting.dev/schen/join#…`）。在**账号**页面生成的链接，只有页面本身是从路径地址打开的（`https://app.lanting.dev/schen/people`）才带路径；经隧道打开的账号页生成的链接用的是 `allowed_origins` 里的源，不带路径，同样要手动加上。

## 5. 添加人员、团队和 key

- 在**账号**页面邀请每个人。页面只显示一次链接：请你自己单独发给对方，兰亭不发邮件。链接 24 小时内有效，只能用一次，对方用它设置自己的密码。每个账号都自带一个主 Agent。
- 在**团队**页面建立部门，把人加进去并分配角色。角色的策略决定他们的 Agent 能做什么：工具、网络、模型、每日 token 预算。
- **给每个团队配一个 key**：在团队的**凭据**标签页添加，可以设每日上限。成员的 Agent 用所在团队的 key；团队没有 key、本人也没加 key 的话，Agent 就无法回复。

同一团队的人可以通过各自的 Agent 互相询问；你开启任务功能后，还可以互相派任务。离职的人在账号页面停用：立即退出登录，Agent 停止运行，什么都不会被删除。细节见[账号](accounts.md)、[策略](policy.md)、[询问其他人](people.md)、[任务](tasks.md)。

## 6. 备份

`lanting backup` 会把网关和每个 Agent 的数据库、Agent 的文件以及配置写进一个归档，期间一切照常运行。用[安装与升级](install.md#backup-and-restore)里的 systemd 定时器每天运行一次，并把归档复制到服务器之外。恢复时需要同一个 `LANTING_AGE_KEY`。

## 7. 升级

```bash
sudo lanting update            # 升到最新版本；--check 只显示有哪些更新
```

它会先备份，再替换程序、重启网关并确认网关有响应；没有响应就换回之前的程序，如果数据库已经迁移，就恢复它刚做的备份（root 主目录下的 `lanting-backup-before-<版本>-…`）：`systemctl stop lanting`、`lanting restore --force <归档>`、`systemctl start lanting`。有新版本发布时 Dashboard 上会显示，每个版本的发布说明会写明升级时要注意什么。

## 让大家用之前检查一遍

- `lanting doctor` 没有失败项，`curl -s 127.0.0.1:8080/healthz` 有响应。
- 已开启登录，Dashboard 只能经代理通过 https 访问。
- 每个团队都有 key，并且有一个不是运维者的人已经从自己的 Agent 那里得到过回复。
- `LANTING_AGE_KEY` 保存在服务器之外，并且已经在另一台机器上成功恢复过一次备份。
- 各团队角色允许 Agent 做的事，正好是你想让它们做的，不多不少。Agent 能访问什么、不能访问什么，见[安全模型](security.md)。
