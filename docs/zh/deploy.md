# 在公司部署 Havn

[English](../en/deploy.md) | **简体中文**

本页写给在公司安装 Havn 的人，走最短的路径：一台服务器，所有人在同一个地址登录 Dashboard，每人有自己的 Agent。每一步都链接到写有细节的页面。

## 需要准备什么

- **一台 Linux 服务器**，你有 root 权限，且只用来跑 Havn。测试环境是 Ubuntu 24.04 LTS。内核需要支持 user namespace、cgroup v2、seccomp 和 Landlock（5.13 或更新，且 `lsm=` 列表里有 `landlock`）；`havn doctor` 会逐项检查。macOS、Windows 和普通 Docker 容器都无法运行。
- **够同时运行的 Agent 用的内存和 CPU。** 每个运行中的 Agent 都受其角色的上限约束，默认是 512 MB 内存、一个 CPU、64 个进程；网关本身占用很小。没人用的 Agent 不会运行。
- **一个域名，以及带证书的反向代理**（Caddy、nginx 等），因为密码不能在网络上明文传输。
- **一个模型服务商的 key**：Anthropic、OpenRouter、兼容 OpenAI 或 Anthropic API 的端点，或者你自己的模型服务器（见[模型](models.md)）。
- 端口：Dashboard 监听 `127.0.0.1:3000`，网关的 API 监听 `127.0.0.1:8080`。只有 Dashboard 经过代理对外；API 不要求登录，只留在本机。

## 1. 安装并启动

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash
install -d -m 700 /etc/havn && install -m 600 /dev/null /etc/havn/havn.env
$EDITOR /etc/havn/havn.env          # HAVN_AGE_KEY='一段你自己定的长口令'
systemctl enable --now havn
havn doctor                         # 没有失败项
```

安装脚本会下载静态编译的程序（按发布的 SHA-256 校验），补装缺少的网络工具，并装好以 root 运行网关的 systemd 服务，隔离 Agent 需要 root。`HAVN_AGE_KEY` 用来加密磁盘上的模型 key 和 Agent 的密钥：请把它保存在服务器和备份之外的地方，没有它什么都解不开。细节见[安装与升级](install.md)。

## 2. 添加模型

```bash
havn credential add anthropic sk-ant-...        # 或 openrouter，或你自己的端点
havn model add anthropic:claude-sonnet-4-6      # 第一个添加的模型是默认模型
```

也可以在 Dashboard 上按团队添加 key，让一个部门的 Agent 用自己的 key 和预算。细节见[模型](models.md)。

## 3. 开启登录

两种方式选一种；两种同时开启时网关不会启动。

- **Havn 自带的账号**，适合没有单点登录的公司：`havn login on <你的名字>` 会打印一个链接，你在里面设置自己的密码。你就是*运维者*，管理整个网关。
- **你们的单点登录**（oauth2-proxy、Authelia，或任何能把已登录用户放在请求头里传过来的代理）：离职的人随公司账号一起失去访问权限。见[在单点登录代理后面的多用户模式](accounts.md#multi-user-mode-behind-an-sso-proxy)。

开启登录之前，任何能打开 Dashboard 的人都能做任何事，所以要在下一步对外开放之前开启。在此之前，可以通过 SSH 隧道访问：`ssh -L 3000:127.0.0.1:3000 <服务器>`，然后打开 `http://localhost:3000`。

## 4. 接上你的域名

让代理指向 `127.0.0.1:3000`，转发 `Host` 请求头和 WebSocket 升级，并把这个地址加进 `/root/.config/havn/config.toml` 的 `allowed_origins`：

```toml
allowed_origins = ["http://localhost:3000", "http://127.0.0.1:3000", "https://havn.example.com"]
```

```
# Caddy
havn.example.com {
    reverse_proxy 127.0.0.1:3000
}
```

nginx 的示例见[账号与多用户模式](accounts.md#accounts)。

## 5. 添加人员和团队

在 Dashboard 的**账号**页面邀请每个人：他们会收到一个链接，24 小时内有效、只能用一次，用来设置自己的密码。每个账号都自带一个主 Agent。在**团队**页面建立部门，把人加进去并分配角色；角色的策略决定他们的 Agent 能做什么（工具、网络、模型、每日 token 预算）。同一团队的人可以通过各自的 Agent 互相询问；运维者开启任务功能后，还可以互相派任务。离职的人在账号页面停用：立即退出登录，Agent 停止运行，什么都不会被删除。细节见[账号](accounts.md)、[策略](policy.md)、[询问其他人](people.md)、[任务](tasks.md)。

## 6. 备份

`havn backup` 会把网关和每个 Agent 的数据库、Agent 的文件以及配置写进一个归档，期间一切照常运行。用[安装与升级](install.md#backup-and-restore)里的 systemd 定时器每天运行一次，并把归档复制到服务器之外。恢复时需要同一个 `HAVN_AGE_KEY`。

## 7. 升级

```bash
sudo havn update            # 升到最新版本；--check 只显示有哪些更新
```

它会先备份，再替换程序、重启网关并确认网关有响应；没有响应就换回之前的程序。有新版本发布时，Dashboard 上会显示。每个版本的发布说明会写明升级时要注意什么。

## 让大家用之前检查一遍

- `havn doctor` 没有失败项，`curl -s 127.0.0.1:8080/healthz` 有响应。
- 已开启登录，Dashboard 只能经代理通过 https 访问。
- `HAVN_AGE_KEY` 保存在服务器之外，并且已经在另一台机器上成功恢复过一次备份。
- 各团队角色允许 Agent 做的事，正好是你想让它们做的，不多不少。Agent 能访问什么、不能访问什么，见[安全模型](security.md)。
