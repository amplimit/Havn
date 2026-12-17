# Havn

[![Release](https://img.shields.io/github/v/release/amplimit/Havn?sort=semver)](https://github.com/amplimit/Havn/releases/latest)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](../LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100%2B-orange.svg?logo=rust)](../rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/platform-linux-lightgrey.svg?logo=linux&logoColor=white)](#key-features)
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/amplimit/Havn)

[English](../README.md) | **简体中文**

> 本文是 [README.md](../README.md) 的简体中文翻译，如有出入以英文版为准。

用于运行自主 AI Agent 的开放基础设施。单一二进制、单一 SQLite 文件、Linux 原生进程隔离。

havn 是一个自托管服务器，运行一个网关和每个用户各自的 Agent。身份认证、网络暴露、加密密钥以及外部聊天平台集成，都由运维者自己的技术栈提供。havn 专注于别人做得不够好的部分：内核级 Agent 隔离、类型化记忆、技能整理、凭据代理，以及易用的单一二进制部署。

<a id="key-features"></a>
## 核心特性

- **Linux 原生进程隔离** — 每个 Agent 使用 namespace + Landlock LSM + seccomp-bpf + cgroup v2。无需 Docker 守护进程，无需为每个用户准备虚拟机，开销几乎为零。
- **单一网关，多个 Agent** — 一个进程负责消息路由、渠道适配器、凭据解析、LLM 代理以及每个 Agent 的生命周期。
- **由网关代理的 LLM 调用** — Agent 进程永远看不到 API 密钥。
- **带审计记录的类型化记忆** — 事实按类别（identity / preference / project / event）分类，每条可为私有或公开，按召回新鲜度老化，并通过 supersedes 链保留完整历史。
- **技能整理** — Agent 从成功的工作流中创建技能；空闲时触发的整理器会合并技能库并使其老化。
- **渠道适配器协议** — 为外部适配器守护进程（Telegram、Lark、Discord 等）提供稳定的 HTTP + WebSocket API，核心中不含任何平台专用代码。
- **策略即数据** — 角色、配额和约束都是 JSON，在构建注册表时以及每次工具调度时强制执行。
- **单一二进制，单一目录** — 一个 `havn` CLI、一个 SQLite 网关数据库、每个 Agent 一个 SQLite。不需要 Postgres，不需要 Redis。

<a id="architecture"></a>
## 架构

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

<a id="quick-start"></a>
## 快速开始

**环境要求：**

- **操作系统** — 仅支持 Linux，推荐 Ubuntu 24.04 LTS。Agent 隔离依赖内核特性（user namespaces、Landlock ≥ 5.13、seccomp、cgroup v2），macOS/Windows 上没有对应机制。
- **网络工具** — 网关主机上需要 `iptables`（nft 或 legacy 后端）、`ip`（iproute2）和 `nsenter`（util-linux），用于为 Agent 提供出站网络。缺少 `iptables` 或 `nsenter` 时网关仍可启动，但所有 Agent 都没有网络访问；缺少 `ip` 时网关拒绝启动（它要检查 Agent 地址池的主机路由）。`install.sh` 会在缺失时通过 apt 安装它们；`havn doctor` 会检查它们。精简镜像和容器镜像（例如 Docker `ubuntu:24.04`）通常没有 `iptables` 和 `iproute2`。
- **Rust** — 1.100+，仅从源码构建时需要（另需 C 编译器和 libc 头文件，例如 `build-essential`）。安装脚本默认下载预构建的静态二进制，因此无需工具链。
- **Node.js** — 22.13+（仅 Dashboard 需要）

<a id="install-prebuilt--no-toolchain-no-compile"></a>
### 安装（预构建——无需工具链，无需编译）

```bash
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash
```

该脚本从 [Releases](https://github.com/amplimit/havn/releases) 获取静态链接的 `havn` 二进制（经 SHA-256 校验），创建 `havn-wakecheck` 沙箱用户，并运行 `havn setup`。用 `HAVN_VERSION=v0.1.1` 固定版本，或用 `HAVN_FROM_SOURCE=1` 强制从源码构建。

然后进行配置并启动。Agent 隔离（namespaces + cgroup v2）要求网关以 root 运行，可以在 root shell 中运行，也可以通过 [systemd unit](#run-under-systemd) 运行；否则网关会拒绝启动，而不是在无隔离的情况下运行 Agent。`havn doctor` 会报告缺少什么（cgroup slice、网络工具、Landlock）。

```bash
sudo -i                      # 网关以 root 运行
havn setup --non-interactive # 仅一次，若 install.sh 以其他用户身份运行了 setup

# 设置凭据和 Agent 密钥的加密密钥（任意自选的口令）
export HAVN_AGE_KEY="your-secret-passphrase"

# 启动网关并保持运行
havn start

# 在另一个 shell 中：添加你的 LLM 凭据（静态加密存储）。
# `credential add` 会与正在运行的网关通信。
havn credential add anthropic sk-ant-...

# Agent 可使用的模型，格式为 provider:model；第一个添加的即为
# 默认模型。使用 OpenRouter 密钥时：havn model add openrouter:<vendor>/<model>
havn model add anthropic:claude-sonnet-4-6
```

在无需隔离的开发机上，`HAVN_SPAWNER=subprocess havn start` 会把 Agent 作为普通的无沙箱进程运行，此时网关无法分辨连接来自哪个 Agent；不要用它运行任何不可信的东西。

<a id="run-under-systemd"></a>
### 在 systemd 下运行

在运行 systemd 的主机上，`install.sh` 会在 `/usr/local/lib/systemd/system/havn.service` 安装一个参考 unit（源文件：[contrib/systemd/havn.service](../contrib/systemd/havn.service)，发布包中也有）。它默认不启用。它以 root 身份、`HOME=/root` 运行网关，因此使用 `/root` 下的配置和数据（install.sh 安装该 unit 时会为 root 运行 `havn setup`），从 `/etc/havn/havn.env` 读取 `HAVN_AGE_KEY`，并在失败时重启：

```bash
sudo -i
HOME=/root havn setup --non-interactive         # 仅一次；install.sh 已经做过
install -d -m 700 -o root -g root /etc/havn
install -m 600 -o root -g root /dev/null /etc/havn/havn.env
$EDITOR /etc/havn/havn.env                      # 添加：HAVN_AGE_KEY='your-secret-passphrase'
systemctl enable --now havn
journalctl -u havn -f
```

每个数据库和 Agent socket 只运行一个网关，每台主机只运行一个隔离 Agent 的网关（使用 `HAVN_SPAWNER=subprocess` 时只适用前一条）。第二个网关（例如在 unit 运行时执行 `havn start`）不会启动，而是报错退出，并给出正在运行的那个网关的 pid；锁文件为 `<db_path>.lock`、`<agent_socket_path>.lock` 和 `/run/havn-gateway.lock`。v0.1.3 及更早版本的网关不持有这些锁，因此升级后，在启动任何其他网关之前先重启该 unit。

保持 `/etc/havn/havn.env` 的权限为 0600、属主为 root，并用编辑器写入密钥，而不要用 `echo`——后者会把它留在 shell 历史中。systemd 会按字面解析单引号内的值；值中不能包含 `'` 或 `\`。

Agent 的 cgroup 为 `/sys/fs/cgroup/havn/agent-<id>`。网关自己创建这个顶层 cgroup 并把 Agent 移入其中，位于 unit 自身的 cgroup 之外，因此这不是 systemd 委派；`Delegate=yes` 只是让 cpu、memory 和 pids 控制器从根 cgroup 起一路保持启用。`havn` 不是 unit 名，因此 systemd 不会干涉该 cgroup。旧版网关使用 `/sys/fs/cgroup/havn.slice`：启动时，网关会杀掉仍在其中运行的 Agent，删除它们的 cgroup，并删除 `havn.slice` 本身，除非 systemd 有一个活动的 `havn.slice` unit 或其中还有其他东西。本地修改请放在 drop-in 中（`systemctl edit havn`），而不要编辑已安装的文件，重新安装会覆盖它。

<a id="upgrading"></a>
### 升级

自 v0.2.9 起，`sudo havn update` 可以升级以 systemd unit `havn` 运行的网关（即 install.sh 的安装方式）。它读取该网关的 `HAVN_CONFIG` 和 `HOME`，以找到其配置、数据和 `listen` 地址。然后它会：为本机下载最新发布版（或 `--version v0.2.10`），并用发布版的校验和文件核对压缩包的 sha256（这只能说明下载完整，不能说明是谁制作的：两者来自同一个发布版，与 install.sh 相同）；解包其中的二进制；备份当前安装（备份到 `~/havn-backup-before-<version>-<time>.tar.gz`，在 `sudo` 下即 root 的家目录；`--no-backup` 可跳过）；用新二进制逐一替换与当前 `havn` 同目录的旧二进制（旧版保留为 `<name>.old`，网关最后替换）；重启 unit；然后等待网关以新版本身份应答，只要 systemd 仍让它运行就一直等待（大型数据库迁移需要一些时间），最长 10 分钟。若网关失败，或被 systemd 重启，则恢复其先前的二进制并重启；如果此时它已经迁移了数据库，请用 `havn restore` 恢复备份。安装比当前网关更旧的发布版需要 `--allow-downgrade`，因为旧网关无法打开由新网关迁移过的数据库。以其他方式运行的网关（在 shell 中、在其他 unit 中）不会被触碰：先停止它，运行 `havn update`（此时只会替换二进制），再启动它。`havn update --check` 只列出有哪些更新的发布版，不安装任何东西。发布版中的 `havn.service` 不会覆盖你的 unit。网关每天还会检查一次是否有新版本（通过 GitHub 的 API，在启动一分钟后），Dashboard 会在其版本号旁边向所有使用者显示；在 config.toml 中设置 `update_check = false` 可关闭此功能。

自 v0.2.13 起（指运行该命令的 `havn`：从更早版本更新后，请再运行一次 `sudo havn update`），`havn update` 接着会更新本机上的渠道适配器，每个都从其自身仓库的最新发布版更新；`--only gateway` 只更新网关，与以前一样，而 `--version` 和 `--allow-downgrade` 只作用于网关。它首先读取 `/etc/havn/components.toml`：如果该文件无法读取，或包含它不认识的键，则什么都不更新（使用 `--check` 时，表格会注明）。它处理文件中列出的适配器，以及通过 systemd unit 找到的适配器：位于 `/etc/systemd/system`、`/usr/local/lib/systemd/system` 或 `/lib/systemd/system` 中、其文件或某个 drop-in（`<unit>.d/*.conf`）指向 `havn-channel-*` 二进制的 unit，随后会向 systemd 查询它实际运行什么（`systemctl show -p ExecStart`，因此 drop-in 也算数；别名即它所指向的 unit）。不会查看 `x@.service` 这类模板 unit：请在文件中列出它们的实例。找到的适配器只有当其二进制位于 `/usr/local/bin`（发布版的安装位置）时才会更新；位于其他位置的（从源码构建、通过软件包安装）显示为未托管，只有在文件中列出后才会更新。设置了 `RootDirectory=` 或 `RootImage=` 的 unit 也是如此，它在另一个根目录中运行其二进制：它所指的路径并不是本机上的那个二进制，而真正的二进制（该目录下的某个文件，或镜像中的文件）无法从 unit 可靠地判断。`RootDirectory=` 下的 unit，只有当文件把它列在某个适配器的 `units` 中、且该适配器的 `binary` 是本机所见的那个文件时才会更新；`RootImage=` 下的 unit 无法由 `havn update` 更新（用 `skip = true` 列出它即可让它保持不动）。文件列在某个适配器下、带有自身根目录的 unit，只有当它运行的是该适配器的二进制（或上次更新前的副本，即 `<binary>.old`）时才会被重启；运行自己那份二进制的（v0.2.13 可能把它这样列了进去），无论在重启前还是重启后，或者没有运行、因而无法检查的，都会保持不动并显示在表格中，该适配器的其他 unit 照常更新。对于每个最新发布版比其当前版本（`<binary> --version` 的输出，否则为文件记录的版本）更新的适配器，它会下载 `<name>-<arch>-unknown-linux-musl.tar.gz`（`<name>` 为仓库名，压缩包中包含同名二进制），并用其 `.sha256` 校验；替换二进制，并沿用旧二进制的属主、权限和文件 capabilities（旧版保留为 `<binary>.old`）；检查新二进制报告的是否为该发布版；然后逐个重启其正在运行的 unit，每个一次（已停止的不会被启动），并观察它：它必须保持 active 且没有被 systemd 重启，其主进程必须运行刚替换的二进制（同一个文件，无论在它的根目录中显示为什么路径），并且如果它上次运行时记录过 `havn WS connected` 且网关有应答，则必须在一分钟内再次记录该日志。不满足条件的适配器会恢复为先前的二进制并在其上重启它的 unit；网关和其他适配器保持不变，`havn update` 报错退出并指出该适配器，对于列出的但 GitHub 上不存在的仓库也是如此。尚无发布版的仓库会被跳过。发布说明用 `Requires Havn >= X.Y.Z` 写明所需的网关，但以下内容都会被读取：任何一行中 requires、needs、minimum 之类的词（`no longer requires` 除外）后面跟着 Havn，或 `Requires:` 行、`Requirements` 标题下提到 Havn 的列表项。它所要求的是紧跟在 `Havn` 后面的版本（中间可以有 `gateway`、`version`、`>=`、`at least` 之类），所有这类行中最高的版本就是该发布版能配合的最旧网关。需要比正在运行的网关、或 `--check` 将要安装的网关更新的发布版会被跳过；有这样一行、但 Havn 后面没有可识别版本的（`0.3.0-beta` 这样的预发布版本无法识别），同样跳过；没有这样一行的说明意味着任何网关都可以。如果网关自身的更新失败，则不会触碰任何适配器。`--check` 会优先采用文件记录的版本，其次才询问二进制，并以 `nobody` 身份运行它。`/opt/havn` 下的能力包（包含 `SKILL.md` 或 `setup.sh` 的目录、浏览器能力包的 `/opt/havn/playwright-cli`，或视频能力包的 `/opt/havn/ffmpeg`）会被列出但不会更新：能力包通过运行其新版 `setup.sh` 来更新，该脚本会安装系统软件包，且无法回滚。最后会显示一个表格，列出每个组件、其原版本、查看的发布版以及执行的操作（使用 `--check` 时，列出已安装版本和最新版本）。

`/etc/havn/components.toml` 列出网关之外已安装的组件。当发现或安装的内容与文件不一致时，`havn update` 会重写该文件，不保留注释，保持其权限（新文件为 0600，若 `/etc/havn` 不存在则创建为 0700）。手动配置、以自身 unit 运行、二进制位于 `/usr/local/bin` 的适配器无需列出也能被找到。以下情况需要列出：二进制在其他位置、其 unit 以其他方式运行它（模板实例、exec 它的包装脚本、它自己的根目录），或其仓库不属于 amplimit；`skip = true` 会让某个适配器或能力包保持不动：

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

`repo` 是其发布版所在的位置，`units` 会在更新后重启，`version` 由 `havn update` 维护。

手动升级，或 v0.2.8 及更早版本：

```bash
sudo -i
# 首先备份，使用生成这些数据的 havn（见“备份与恢复”）；
# 备份失败则终止后续步骤
havn backup -o ~/havn-backup-$(date +%Y%m%d-%H%M%S).tar.gz &&
# 将二进制替换为目标发布版；此时正在运行的网关尚未受影响
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | HAVN_VERSION=<version> bash &&
systemctl restart havn
```

正在停止的网关不再接收新消息，并给 Agent 最多 30 秒完成手头的工作。打开的聊天仍会收到这些回复，若某条回复被截断也会收到通知。v0.1.4 及更早版本的网关会立即停止其 Agent，因此从这些版本升级前的那次停止会丢弃进行中的工作；请选择空闲时段进行。原先在运行的 Agent 会随网关一起重新启动，Dashboard 会自动重连。

v0.2.0 及更早版本没有 `havn backup`：此时请先停止网关并复制其数据（`systemctl stop havn && cp -a ~/.local/share/havn ~/havn-backup-$(date +%Y%m%d-%H%M%S)`，如果 `db_path` 或 `workspace_root` 在其他位置也一并复制），然后再安装并启动。

新网关和 Agent 启动时会迁移各自的数据库，且无法回退，因此在新版本正常工作之前请保留备份。Dashboard 随网关一起提供，并随网关一起升级。v0.2.7 及更早版本中它作为独立的 Node 进程运行：从这些版本升级时，请在重启网关前停止并移除该进程；网关会在 `dashboard_listen`（默认 `127.0.0.1:3000`）上提供 Dashboard，将 `dashboard_listen` 设为旧进程使用的地址，即可保持隧道和代理配置不变。已打开的 Dashboard 标签页仍运行旧页面，并会在版本号旁提示：刷新即可。

<a id="backup-and-restore"></a>
### 备份与恢复

```bash
sudo -i
havn backup                          # 在当前目录生成 havn-backup-<time>.tar.gz；-o 指定文件名
systemctl stop havn
havn restore havn-backup-<time>.tar.gz [--force]
systemctl start havn
```

`havn backup` 写出一个归档文件（权限 0600，写完之前使用临时文件名），其中包含：

- 网关数据库以及每个 Agent 数据库的一致性副本（SQLite `VACUUM INTO`），因此网关及其 Agent 可以继续运行；
- 每个 Agent 的目录：工作区、inbox、outbox 和 home，保留属主、权限和时间戳；
- 提供给每个 Agent 的技能和技能规则（`shared-skills/`）；
- `config.toml`。

工作区中的链接作为链接保存，从不跟随；64 MB 及以上的稀疏文件（含空洞）不纳入备份。复制期间持续变化或无法读取的 Agent 数据库会被排除在本次备份之外并给出警告（归档的 manifest 会列出它），其余部分照常备份；随后 `havn backup` 以错误退出，以便定时器能反映出来。请将归档写到 `workspace_root` 之外。备份中不包含 `HAVN_AGE_KEY`：其中的凭据和 Agent 密钥保持加密，恢复它们需要同一个密钥，因此请将密钥与归档分开保管。工具以明文写入 Agent 工作区的内容（凭据助手或 `npm login` 保存的令牌、命令写入文件的值）和其他文件一样会进入归档。

`havn restore` 在做任何更改之前会先完整读取归档。它要求网关已停止（并在运行期间持有网关的锁），并要求所用的 havn 认识备份中的数据库迁移，因此在升级前做的备份应使用其原版本恢复；网关启动时会迁移数据库。在已有安装的主机上，除非指定 `--force`，否则它会拒绝恢复；`--force` 会先把网关的数据库文件、`workspace_root` 和 `shared-skills/` 移到 `<path>.pre-restore-<time>`（若备份来自还没有 `shared-skills/` 的版本，则该目录留在原处）。已存在的 `config.toml` 会被保留，归档中的配置写在旁边，名为 `config.toml.restored`；在没有配置的主机上，归档中的配置直接就位，数据库和 Agent 恢复到其中指定的位置。

迁移到新主机：

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | HAVN_SKIP_SETUP=1 bash
install -d -m 700 /etc/havn && install -m 600 /dev/null /etc/havn/havn.env
sudoedit /etc/havn/havn.env          # HAVN_AGE_KEY='<旧主机的密钥>'
havn restore havn-backup-<time>.tar.gz
systemctl enable --now havn
```

使用 systemd 每日备份，保留两周：

```ini
# /etc/systemd/system/havn-backup.service
[Service]
Type=oneshot
# 网关 unit 查找其配置和数据的位置
Environment=HOME=/root
EnvironmentFile=-/etc/havn/havn.env
WorkingDirectory=/var/backups/havn
ExecStart=/usr/local/bin/havn backup
# 备份失败后同样执行，避免旧归档不断堆积
ExecStopPost=/usr/bin/find /var/backups/havn -name 'havn-backup-*.tar.gz' -mtime +14 -delete

# /etc/systemd/system/havn-backup.timer
[Timer]
OnCalendar=daily
Persistent=true

[Install]
WantedBy=timers.target
```

先创建目录（`install -d -m 700 /var/backups/havn`），然后运行 `systemctl enable --now havn-backup.timer`。还要把归档复制到主机之外；与数据在同一块磁盘上的备份，无法在磁盘损坏后幸存。

<a id="build-from-source"></a>
### 从源码构建

```bash
cargo build --release
./target/release/havn setup
# ……然后执行与上文相同的凭据 / 启动步骤。
```

<a id="dashboard"></a>
### Dashboard

网关自带与其版本对应的 Dashboard，无需另行安装或启动：
打开 `http://localhost:3000`，创建一个 Agent，即可开始聊天。
它在 config.toml 的 `dashboard_listen` 上提供服务
（默认 `"127.0.0.1:3000"`，设为 `""` 则不提供），管理 API 位于同源的
`/api` 下，网页聊天位于 `/ws` 下。

在你开启登录之前，它不要求登录：任何能打开它的人都可以做任何事。未设置 `trust_header` 时，它只响应发往
`localhost`、`127.0.0.1` 或 `[::1]`（或 `allowed_origins` 中列出的 origin）的请求，
因此主机名解析到 127.0.0.1 的网页无法使用它；`listen` 上的管理 API 也做同样的检查。
从其他机器访问时，请使用 SSH 隧道
（`ssh -L 3000:127.0.0.1:3000 <server>`），或在前面放一个代理并让大家登录：
使用 [Havn 自己的账号](#accounts)，或[你们的单点登录](#multi-user-mode-behind-an-sso-proxy)。

它可以显示为 English 或中文，由每个用户在侧边栏底部选择，
并随用户保存在网关上（`PUT /me/language`，加上
`{"language": "zh"}`，`null` 表示跟随浏览器的语言），因此换到
另一个浏览器也会沿用；在用户选择之前，由浏览器的语言决定。网关
自己给出的回答（错误、拒绝）保持网关原本的说法。Dashboard 的
语言与 Agent 的语言（`config.language`，见 [语言](#language)）相互独立，
后者决定 Havn 为该 Agent 编写内容所用的语言。

从源码构建的网关，如果先构建了 Dashboard（在 `apps/dashboard` 中运行
`npm ci && npm run build`，需要 Node.js 22.13+；install.sh 检测到 npm 时会自动执行），
就会将其嵌入；否则该端口会提示如何构建。开发服务器（`npm run dev`）请参阅
[apps/dashboard/README.md](../apps/dashboard/README.md)。

<a id="usage"></a>
### 用量

Dashboard 的 **usage** 页面（`GET /usage?days=30`）显示调用者的模型调用用量，时间范围从 7 天到一年：调用次数和 token 数，以及对 `[[llm.models]]` 条目设有 `price` 的模型（见“配置”）以美元计的费用，包括总计以及按天、按 Agent 和按模型的细分。天数按完整的 UTC 日计算。每次调用都计入所请求的模型（以 `[[llm.models]]` 中的名称为准），从提供商提示词缓存读取和写入的输入 token 分开计价；这两点都从 v0.2.9 开始记录，因此此前的调用计入提供商返回的名称（通常不是已配置的名称，因此没有定价），其缓存 token 按输入价格计算。仍在进行中、或提供商未报告用量的调用，按为其预留的量（即上限）计算，页面会显示这类调用的数量。通过搜索后端（Brave、Tavily、Exa）进行的搜索单独统计，不算作模型调用。删除凭据时，其上的用量会保留，计为不经凭据的用量。未设置 `trust_header` 时，网关的运维者（其第一个用户，在网关首次启动时创建：在单用户网关上就是你；见[账号](#accounts)）可以查看任意用户或所有人的用量（`?user=<id>` 或 `?user=all`），并附有按用户的合计；设置 `trust_header` 时，每个人只能看到自己的用量。团队管理员保留团队的用量页面。

<a id="metrics"></a>
### 指标

在 config.toml 中设置 `metrics_listen`（例如 `"127.0.0.1:9464"`；默认为空，即不提供），网关便会在该地址的 `/metrics` 上以文本格式提供 Prometheus 指标，且无需登录：请将其限制在回环地址或只有你的 Prometheus 能访问的网络上（不是回环地址时网关会发出警告，但仍会提供服务，这一点与 `listen` 不同）。它必须使用独立的端口，并在 `havn gateway restart` 时生效；如果端口被占用，网关会提示并在没有指标的情况下运行。计数器在网关启动时从零开始：

- `havn_build_info{version}`、`havn_uptime_seconds`；
- `havn_agents_connected` 和 `havn_channel_adapters_connected`，当前值；
- `havn_llm_calls_total{provider, model, outcome}`，为 Agent 发起的 LLM 调用，对提供商的每次调用只计一次，无论尝试了多少个凭据（网关缩短后重新发送的请求会再计一次；`web_fetch` 尝试的每个模型也各计一次）。通过 OpenRouter 进行的网页搜索不计入此处，网关自身的调用（例如检查模型）也不计入。`outcome` 为 `ok`、`no_credential`、`unavailable`、`upstream_error`、`transport_error`、`budget_exhausted` 或 `other_error`；
- `havn_llm_tokens_total{provider, model, direction}`，有应答的调用的输入 token（含缓存读取和写入）和输出 token；
- `havn_channel_messages_total{channel, direction}`，适配器传入的消息（全部，包括被拒绝的）以及写给适配器的回复（分段发送的回复每段都计数；适配器重连后重写的回复只计一次）；
- `havn_cron_runs_total{outcome}`，定时任务的运行次数：`success`、`failure`（也包括无法发送给其 Agent 或其输出无法保存的情况），或被唤醒检查 `skipped`。

每个提供商最多记录 1000 个模型，渠道最多 1000 个；超出后新出现的一律计为 `__other__`。

<a id="project-structure"></a>
## 项目结构

```
crates/
  havn-core/       共享类型：ID、消息、策略、错误
  havn-proto/      线路协议（Agent↔网关 + 渠道适配器）
  havn-db/         SQLite 连接池、迁移、仓储
  havn-gateway/    网关服务：路由、认证、LLM 代理、cron
  havn-runtime/    Agent 运行时：LLM 循环、工具、记忆、整理器
  havn-spawner/    Agent 启动器：命名空间、cgroup、Landlock、seccomp
  havn-init/       用于 Agent 命名空间初始化的 PID-1 垫片
  havn-cli/        CLI：初始化，Agent/凭据/用户/团队管理
apps/
  dashboard/       Next.js Dashboard + WebChat
```

<a id="design-philosophy"></a>
## 设计理念

havn 是**基础设施，而不是 SaaS**。判断标准：这件事是否需要内核原语、LLM 代理或每个 Agent 独立的 SQLite？如果需要，由 havn 来做；如果不需要，由运维者自行接入。

| 关注点 | 由谁负责 |
|---------|----------------|
| 用户认证 | 运维者的反向代理（Authelia、Keycloak、Cloudflare Access、Tailscale 等）；没有时使用 Havn 自己的[账号](#accounts) |
| TLS 终止 | 反向代理 |
| 向 Slack/Telegram 的出站投递 | 外部渠道适配器守护进程 |
| 计费 / 美元成本 | 运维者的分析系统（havn 记录 token 数） |
| 技能共享 | GitHub / git clone |

<a id="target-deployment"></a>
## 目标部署场景

- **个人**：一台 5 美元的 VPS，网关与 Agent 部署在一起，通过 CLI 或 Dashboard 管理
- **小团队（5–50 人）**：同样是单台服务器，按 Agent 划分 cgroup 资源，用账号或反向代理负责认证
- **单台服务器承载多个客户**：每个客户一个非特权 LXD 容器，各自运行独立的网关；参见 [docs/multi-tenant.md](multi-tenant.md)

<a id="security-model"></a>
## 安全模型

- Agent 运行在隔离的 Linux 命名空间（PID、mount、network、user）中，并启用 Landlock LSM 和 seccomp-bpf 系统调用过滤
- Agent 运行时、其工具和 MCP 服务器不持有任何 capability，也无法通过 exec 重新获得。在 Agent 自己的网络命名空间中，它们仍可使用 `localhost`（在无出站网络时也可以）、`ping`，以及绑定 1024 以下的端口；绑定进 Agent 的宿主机目录均为 `nosuid`，因此其中的 setuid 位和文件 capability 不会生效。
- 网关以 root 运行时，每个 Agent 以独立的宿主机 uid 和 gid 运行（从 `0x71000000` 起分配，永不复用；若在映射 id 较少的容器内，则从其映射的 65535 以上 id 的中段开始），且没有附加组：Agent 的 root 不是宿主机的 root。Agent 拥有自己的工作区——0.1.7 之前的网关会把工作区留给 root，这类工作区会在 Agent 下次启动时移交（之后以 root 身份复制进工作区的文件不会移交：请将其 `chown` 给工作区的属主）——并且只有 root 能进入工作区的上级目录，因此其他宿主机用户都无法接触 Agent 设为 setuid 的文件。读写型 `extra_mounts` 目录只有在其权限或 ACL 允许该 uid 写入时，Agent 才能写入；Agent 在其中创建的文件归其 uid 所有
- 宿主机 `/usr` 下安装的程序以只读方式对 Agent 可用。对于宿主机的 `/etc` 和 `/var`，Agent 能看到 `/etc/ssl/certs`；有出站网络时还能看到一个生成的 `/etc/resolv.conf`；此外，以只读方式、且仅在存在时，能看到已安装程序运行时读取的目录：`/etc/alternatives`（Debian 和 Ubuntu 上 `java`、`cc`、`awk` 等命令背后的链接）、`/etc/fonts`、`/etc/groff`、`/etc/libreoffice`、`/etc/perl`、`/etc/python3`、`/etc/python3.*`、`/etc/texmf`、`/etc/java-*`、`/etc/ImageMagick-*`、`/var/lib/ghostscript` 和 `/var/lib/texmf`。针对这些路径之一的 `extra_mounts` 条目会替换默认挂载。Shell 命令和其他工具进程的 `HOME` 位于 Agent 工作区的 `.havn/home`（已被 git 忽略）。MCP 服务器在 `/` 中启动，其 `HOME=/nonexistent`（除非其 `env` 另行设置），因此工具留在其 home 或工作区中的任何东西都不会在 MCP 服务器中运行
- 如果 Landlock 不可用（需要内核 5.13+，且 `lsm=` 列表中包含 `landlock`；`havn doctor` 会检查），Agent 不会启动。若仍要在这类内核上运行不受文件系统限制的 Agent，请以 `HAVN_ALLOW_NO_LANDLOCK=1` 启动网关
- Agent 无法创建 user 命名空间（带 `CLONE_NEWUSER` 的 `unshare`/`clone` 会以 `EPERM` 失败；`clone3` 返回 `ENOSYS`，调用方因而回退到 `clone`），这样 user 命名空间向非特权进程开放的那部分内核代码就不在其可及范围内。工作负载需要嵌套 user 命名空间的能力包（如 Chromium 的沙箱）需要设置 `[seccomp] allow_extra = ["user_namespaces"]`
- 工具启动的每个进程（Shell 命令，以及用于自动提交的 git）都运行在嵌套于运行时之下的 Landlock 域中，因此无法读取 MCP 服务器（它们留在运行时的域中）的环境变量或内存，也无法读取其 `/proc/<pid>/fd` 和 `cwd`。但它仍能看到这些进程的命令行（通过 `env` 而不是 `args` 向 MCP 服务器传递密钥，最好写成 `secret:<name>`；参见[工具密钥](#secrets-for-tools)），并且可以读写任一 MCP 服务器 `extra_paths_rw`/`extra_paths_ro` 下的文件——Agent 的每个进程都能使用这些路径。MCP 服务器代表 Agent 运行的代码（例如运行 Agent 仓库中钩子的 git 服务器、执行命令的服务器）留在运行时的域中，因此不要把这类服务器与持有密钥的服务器同时分配给同一个 Agent。每次工具调用都有独立的域：命令无法读取先前调用遗留运行的进程的上述 `/proc` 条目，不过 `ps`、`kill` 和 `pkill` 仍然可用
- Agent 的网络访问有三种设置（`network_policy.egress_allowed` 和 `egress_proxy`，位于 Agent 设置页）：关闭；仅允许的域名，经由网关的出站代理；或所有公网地址。走代理时，Agent 的命名空间没有越过网关主机的路由，发往非本主机地址的流量一律丢弃，其工具会获得指向 `http://<其链路的主机地址>:<[network] egress_proxy_port>`（913）的 `HTTP_PROXY`/`HTTPS_PROXY`。网关在启动 Agent 前绑定该端口，绑定失败则不会启动；过滤入站流量的主机防火墙（ufw、firewalld）必须允许 Agent 地址池访问它。代理会隧道转发 HTTPS（`CONNECT`，端口 443），并将普通 HTTP（端口 80，仅支持带 `Content-Length` 的请求体）转发到允许域名的公网地址；被阻止的域名会被拒绝；对于既不在允许列表也不在阻止列表中的域名，会在 Dashboard 聊天中询问所有者：允许 10 分钟、始终允许（加入 Agent 的允许域名）或拒绝。拒绝的结果保持 10 分钟，且一个 Agent 每分钟最多发起 5 个新询问。常见软件包源（PyPI、npm、crates.io、Go proxy、GitHub、Debian 和 Ubuntu 软件源）的列出主机会合并在一起询问，并注明来源名称。无人回答的询问在 5 分钟后被拒绝；所有回答以 `egress.domain` 记入审计。代理检查的是工具请求的主机名，而不是 TLS 隧道中实际承载的内容（为放入受保护密钥而由它自己打开的隧道除外，参见[工具密钥](#secrets-for-tools)）：按内部 `Host` 路由请求的服务（共享 CDN 上的域前置）可以访问其背后的其他站点，因此只允许那些你愿意放行其背后一切的域名。今后新建的 Agent 默认采用 `[network] default_egress`（除非设为 `off` 或 `all`，否则为 `allowlist`），除非其配置另有指定；已有 Agent 保持原设置，修改在 Agent 下次启动时生效。走代理时，不遵循代理变量的工具（例如 Node 内置的 `fetch`）或使用其他协议的工具（基于 SSH 的 git）没有网络。运行时自身与远程 MCP 服务器的连接同样经由代理（参见[远程服务器](#remote-servers)）。远程服务器的 OAuth 则不经由代理：为了连接和刷新，网关自己向该服务器及其授权服务器发送 https 请求，只发往公网地址，且只针对 Agent 网络可达的服务器。启用 `trust_header` 时，以及对使用[账号](#accounts)时运维者以外的所有人，除非运维者设置 `[mcp] remote = "on"`，否则远程服务器处于关闭状态，因为每个成员都能选择这些主机。
- 有出站网络的 Agent 只能访问公网：发往网关主机（包括 Docker 发布的端口）、其他 Agent、私有地址、链路本地地址（包括云元数据服务）、CGNAT 和保留地址的流量，会在 `mangle PREROUTING` 中先于任何其他防火墙规则被丢弃，且 Agent 链路的主机端没有 IPv6。配置的 `agent_dns` 服务器仍可通过 53 端口访问，即使它们运行在网关主机上；Agent 可以访问的其他内网地址请列在 `[network] agent_private_access = ["10.0.5.20", "192.168.1.0/24"]` 中。如果这些规则无法安装（没有 `iptables`），Agent 将完全没有网络。`firewall-cmd --reload` 或类似的清空操作会移除这些规则；此后启动的 Agent 在网关重启前都没有网络。将 53 端口重定向到本地解析器的全局规则也会破坏 Agent 的 DNS，因为重定向后的目标已不再是 `agent_dns` 服务器
- 即使对没有出站网络的 Agent，搜索查询也会离开主机：`web_search` 会将其发送到搜索后端，因此 Agent 可能把工作区中的数据放进查询里。对数据不得外泄的 Agent，请关闭 `can_search_web`
- `web_fetch` 请求同样会离开主机。Agent 只能读取用户发给它的 URL、搜索结果和已读页面上的链接，或其允许域名下的地址，因此无法把工作区数据塞进自己编造的 URL。但被访问的页面仍能看到请求，恶意页面也能诱导 Agent：一个提供大量链接页面的站点，可以通过 Agent 每次选择哪个链接，在每用户速率限制之内逐步套取其数据。只允许那些你信任不会回显 URL 或任意重定向的域名。对完全不应访问网络的 Agent，请关闭 `can_fetch_web`。没有出站网络时，沙箱本身仍然没有网络：`web_fetch` 不是 Shell 命令下载文件的途径
- API 密钥使用 [age](https://age-encryption.org/) 静态加密——Agent 进程永远看不到它们
- token 上限在网关侧强制执行：按凭据（`max_tokens_per_day`）、按共享凭据上的用户（`per_user.max_tokens_per_day`、`per_user.max_requests_per_minute`），以及按 Agent 跨所有凭据（策略 `budget.max_tokens_per_day`，预置的 member 角色为 1,000,000；`on_exhaust = "warn_only"` 仅记录日志，其他取值会拒绝调用）。每次调用在发送前预留其最坏情况（估算的输入加上 `max_tokens`），返回后按提供商报告的用量结算，因此并行请求不会超出上限；接近上限时，`max_tokens` 会被降到剩余额度。用量包括提示词缓存的读写和推理 token。Agent 向 Anthropic 模型发出的请求（无论直连还是经由 OpenRouter）会把每轮共享的系统提示词部分（连同其前面的工具）和对话末尾标记给 Anthropic 的提示词缓存，这样一轮中的后续回合以及 Agent 的下一轮都能以缓存价格读取它们。为此，系统提示词在各轮之间保持不变：对话的提示词注明所有者的时区，用户的每条消息开头标注发送时间（`[Sent Fri 2026-11-20 09:30]`），最新一条即当前时间。这也使对话能被自行缓存提示词的提供商缓存。一次性调用（标题、摘要、页面问答）不做标记。以 OpenAI 的 `prompt_tokens_details` 或 DeepSeek 的 `prompt_cache_hit_tokens` 报告的缓存读取会单独计数；没有用量信息的响应，以其预留额作为记录的用量。`max_tokens` 还会被限制在 `[[llm.models]]` 中该模型的 `max_output_tokens` 之内（未设置时，对 Anthropic、OpenAI 和 Gemini 模型使用已知的输出上限），以及 `[llm] max_tokens_ceiling` 之内
- Agent 只能使用 `[[llm.models]]` 中的模型。策略的 `allowed_models` 可进一步收窄范围；条目为 `provider:model` 形式的 id，或用 `*` 表示任意已列出的模型。对于没有出站网络的 Agent，网关还会拒绝会让提供商去抓取 URL 的 LLM 请求（URL 来源的图片和文档、提供商侧工具、常见名称下内置网页搜索的模型）；要确保 Agent 无法选用自带网络访问的模型，请限制 `allowed_models`
- WebChat 的 WebSocket 连接会按 Origin 允许列表（`allowed_origins`）校验，并且必须出示调用者从 `GET /me` 获得的 `ws_token`；该令牌用于标识用户而非充当密钥，因此真正阻止跨站连接的是 Origin 检查
- 渠道适配器转交来的人的 id 是被信任的：账号令牌泄露的适配器，可以冒充该账号的任何发送者发消息。由于关联是按渠道进行的（通过一个机器人连接的人，在该渠道的每个机器人上都是那个 Havn 用户），它还能多做一点：把该账号放行过或拒绝过的 id、或在那里用过配对码的 id，声明为它选定的某个发送者的旧 id（见[连接聊天账号](#connecting-a-chat-account)），该 id 的关联就会转移到这个发送者，后者随即在该渠道的每个账号上都算作那个 Havn 用户。它无法夺取通过其他账号建立的关联，且每个发送者最多保留 4 个旧 id。这是在同一渠道的多个机器人之间共用关联所需要的信任；请像保管机器人自己的令牌一样保管适配器令牌。
- 没有市场——技能是本地文件，通过 git 共享

<a id="policy"></a>
## 策略

Agent 能做什么由一份 JSON 策略（`havn_core::Policy`）决定。其顶层键如下，括号内为省略该键时的默认值：

- `max_agents`：一个用户可创建的 Agent 数量（1；不属于任何团队的用户为 50，或 `HAVN_MAX_AGENTS_PER_USER`）。
- `allowed_models`：Agent 可使用的 `provider:model` id，或用 `*` 表示 `[[llm.models]]` 中的任意模型（`["*"]`）；参见[配置](#configuration)。
- `resource_limits`：Agent 的 cgroup 限制，`memory_mb`（512）、`cpu_cores`（1.0）和 `pids_max`（64）。
- `budget`：`max_tokens_per_day`（0，不设上限）和 `on_exhaust`（`warn_only`、`warn_and_pause` 或 `fail`；默认 `warn_and_pause`）；参见[安全模型](#security-model)。
- `permissions`：工具和功能开关：`can_use_shell`、`can_access_network`、`can_install_skills`、`can_schedule_cron`、`can_search_web`、`can_fetch_web`、`can_transcribe`、`can_watch_video` 和 `can_generate_images`（默认开），`can_use_mcp`、`can_spawn_subagents`、`can_query_other_agents` 和 `can_run_wake_checks`（默认关；后三项对单用户网关的 Agent 和运维者的 Agent 默认开）。`can_view_own_logs`、`can_export_memory` 和 `can_bind_channels` 属于 schema 的一部分，但 Havn 中没有任何地方检查它们。
- `network_policy`：`egress_allowed`、`egress_proxy`、`allowed_domains` 和 `blocked_domains`；参见[安全模型](#security-model)和[读取网页](#reading-web-pages)。
- `context_toolsets`：在某个上下文中关闭的工具名，形如 `{"cron": {"disabled": ["shell"]}}`。上下文包括 `webchat`（来自 Dashboard 或聊天应用的消息）、`heartbeat`、`cron`、`subagent` 和 `agent_query`。
- `admin_visibility`：`can_view_audit_log` 允许持有该角色的团队管理员读取团队审计日志；`can_view_agent_status`、`can_view_agent_config` 和 `can_view_conversations` 属于 schema 的一部分，但 Havn 中没有任何地方检查它们。
- `mcp_servers`：参见 [MCP 服务器](#mcp-servers)。
- `hooks`：参见[工具钩子](#tool-hooks)。
- `chat_titles`：参见[聊天标题](#chat-titles)。
- `tool_rounds`：`max`（100），一条消息可使用的工具回合数；`subagent`（30），子 Agent 任务、其他 Agent 的提问、心跳或 cron 任务的回合数。达到上限时，模型会被要求总结已完成的工作和剩余事项。
- `shell`：`timeout_seconds`（300），命令未指定时的运行时长；`max_timeout_seconds`（1800），命令可申请的最长时长；`background`（8），可同时在后台运行的命令数。

策略在两处设置：

- **团队角色。** 每个团队成员持有一个角色，其策略约束该成员的 Agent。运维者通过 `havn role add <team-id> <name> --policy <file>` 和 `havn role set-policy <role-id> <file>` 设置，后者会用文件内容整体替换策略（省略的键取上述默认值；`havn role show <role-id>` 打印当前策略）。团队管理员可在 Dashboard 的团队角色页面以 JSON 编辑（`PATCH /teams/{id}/roles/{role_id}`）。策略在保存时校验。在团队中创建的 Agent 采用所有者在该团队中的角色；对于所有者的其他 Agent，身兼多个角色的用户取其中最宽的权限（但每个角色的钩子规则和阻止域名仍然生效）。不属于任何团队的用户使用默认值。
- **Agent 的覆盖配置**，即 `config.policy`。它按键叠加在所有者的策略之上，因此只改变它设置的键；`mcp_servers` 和 `context_toolsets` 则整体替换。Agent 设置页会写入其中的部分内容（网络与网页访问、MCP 服务器、需要审批的工具、聊天标题）；带 `config.policy` 的 `PATCH /agents/{id}` 会整体替换已存储的覆盖配置。

在单用户网关上，覆盖配置原样生效，但它不能移除所有者的钩子规则或域名列表，并且除非覆盖配置将其关闭，子 Agent 和询问所有者的其他 Agent 默认开启。在多用户模式（`trust_header`）下，以及对网关[运维者](#accounts)以外所有人的 Agent（无论是否开启登录），覆盖配置会被限制在所有者的策略之内：开关只有两边都开启时才开启；限制取两者中较低的值（0 表示不限，让位于另一方）；`on_exhaust` 取更严格的；`allowed_models` 只保留两边都允许的；域名列表和钩子规则累加；所有者策略要求出站走代理时保持走代理；`admin_visibility` 取所有者的；只保留所有者策略中列出的 MCP 服务器，并使用所有者的设置。

Agent 的工具和沙箱所用的策略在 Agent 启动时解析，因此修改在其下次启动时生效。网关自身的检查（模型调用、预算、`web_fetch`、对其他 Agent 的查询）在每次请求时解析策略，修改会立即生效。

<a id="tool-hooks"></a>
## 工具钩子

PreToolUse 钩子在工具调用运行前，若其某个正则模式匹配到调用的主要输入（Shell 命令、文件路径、URL），就拒绝该调用。内置工具的 `path` 既按原样匹配，也按工具解析后的路径匹配，因此针对 `^private/` 的规则同样覆盖 `./private/a.txt`；MCP 工具按自己的方式解析路径，而位于其他键下的路径（如 `file_path` 或 `paths`）只会按原样检查。Agent 会把拒绝信息作为工具结果看到，并可据此调整计划。

运维者把钩子放在策略中（角色的策略，或单个 Agent 的覆盖配置）的 `hooks` 下：

```json
"hooks": {
  "pre_tool_use": [
    { "tool": "shell", "deny": ["^rm -rf", "^sudo "] },
    { "tool": "web_fetch", "deny": ["://internal\\.corp\\.net"] }
  ]
}
```

Agent 工作区中也可以包含 `.havn/hooks.yaml`，其中是同样的 `pre_tool_use` 列表，因此现有文件可以原样粘贴进策略。由于 Agent 可以编辑自己的工作区，这个文件只能增加规则：运行时会同时应用策略中的规则和文件中的规则，修改或删除该文件永远不会移除策略规则。两者都在 Agent 启动时读取。单个 Agent 的策略覆盖可以增加钩子规则，但不能移除其所有者的规则；身兼多个角色的用户会获得每个角色的规则。一份策略最多包含 64 条规则和 256 个模式，每个模式最长 1024 字节，无效的策略在保存时会被拒绝。工作区文件的读取较为宽松：未知键会被忽略，无效模式以及超出上述上限的规则会被跳过并给出警告。针对 Agent 不具备的工具的规则，会在 Agent 启动时记录警告。

钩子是防范模型失误的护栏，而不是安全边界。模式匹配的是文本，一个有意为之的 Agent 可以用任何模式都匹配不到的形式执行同样的操作（`rm  -rf`、`cd / && rm -rf`、脚本文件）。要真正阻止某个操作，请使用策略权限（`can_use_shell`、`can_access_network`）、`network_policy`、Agent 获得的挂载，以及上文所述的沙箱。

规则也可以用 `ask` 代替 `deny`：展平后的输入匹配 `ask` 模式（且不匹配任何 `deny` 模式）的调用会等待 Agent 所有者批准。Agent 的 Dashboard 聊天的每个标签页都会显示该工具及其完整输入，并提供批准、在本对话中批准（相同工具和输入，直到 Agent 重启）和拒绝三个选项，在等待期间新打开或重新加载的标签页也会显示；如果调用来自某个渠道会话，该会话会被告知正在等待，因为渠道的发送者（比如客户）不应批准 Agent 的操作。10 分钟内无人回应的调用会被拒绝；输入超过 4000 个字符的调用，以及在定时任务或心跳中、无人可问的调用，也会被拒绝。`.havn/hooks.yaml` 中无法编译的 `ask` 模式会对其工具的每次调用发起询问。`tool` 可以以 `*` 结尾来匹配前缀，例如某个 MCP 服务器的所有工具：

```yaml
pre_tool_use:
  - tool: mcp__github__*
    ask: ["(?s).*"]
  - tool: shell
    ask: ["\\bdeploy\\b", "^git push"]
```

Agent 通过 `file_find`（按名称，使用 glob）和 `file_search`（按内容）查找文件，两者都不需要 `shell`。它们会排除那些被关于 `file_read`（或 `file_*`）的规则拒绝或需要询问的文件（按文件在工作区中的路径匹配），因此搜索无法读到 `file_read` 不可读取的内容；它们从不跟随链接，并跳过 `.git`、`.havn` 和 Agent 的数据库。

`view_image` 向 Agent 展示其工作区中的一张图片（PNG、JPEG、GIF、WebP 或 HEIC）：它截的图、画的图表、下载的图片。网关读取该文件（不跟随链接），并将其放入发给 Anthropic 的工具结果中。对于 OpenAI 兼容的提供商，由于其工具结果不能携带图片，图片会放在紧随结果之后的一条消息中；对于 Gemini，则放在函数响应之后。它与附件图片受相同的限制：不支持 `vision` 的模型会收到一行说明；超过 3.75 MB、单边超过 8000 像素或为 HEIC 格式的图片，会以网关为该请求生成的副本发送（最多读取 25 MB；不写入任何文件）；超出图片数量或总大小限制的则不展示。后续轮次只保留一行注明该图片的文字，而不保留图片本身，因此 Agent 需要时会再次查看。关于 `file_read`（或 `file_*`）的规则同样适用于它，在某个上下文中禁用 `file_read` 也会一并禁用它。

Agent 设置页维护一个每次调用都需要审批的工具列表（`GET` 和 `PUT /agents/{id}/approvals`）。请求和决定以 `tool.approval.requested` 和 `tool.approval.decided` 记入审计，并记录决定者。与 `deny` 一样，`ask` 防范的是匹配输入上的模型失误；真正的强制执行仍靠沙箱和权限。

<a id="mcp-servers"></a>
## MCP 服务器

Agent 可以使用 MCP（Model Context Protocol）服务器提供的工具：运维者安装的二进制文件（在 Agent 的沙箱中运行），以及位于某个 URL 的远程服务器（参见[远程服务器](#remote-servers)）。本地服务器是宿主机上 `/usr/share/havn/mcp-servers/` 中的二进制文件，Agent 通过其 `/usr` 以只读方式看到它们；Agent 和用户都无法自行添加。只有开启 `policy.permissions.can_use_mcp`（默认关闭）时，Agent 才会运行服务器，并且只运行 `policy.mcp_servers` 中以运维者自定名称列出的服务器：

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

- `binary` 是该目录中的文件名，不能是路径（不含 `/` 或 `..`）。
- `args` 原样传给二进制文件，不经过 Shell；`env` 会添加到其环境变量中，但 `HAVN_WORKSPACE` 除外，它由运行时设置。密钥请通过 `env` 而不是 `args` 传递（参见[安全模型](#security-model)），写成 `secret:<name>`：即 Agent 名为该名称的密钥，由其所有者设置（参见[工具密钥](#secrets-for-tools)），在服务器启动时解析。所需密钥尚未设置的服务器不会启动（Agent 日志中的警告会指明是哪一个）。只有 Agent 自身设置中按其实际运行方式定义的服务器才会解析引用：多用户模式下，服务器按所有者角色的设置运行，而角色由团队管理员编写；`env` 引用了密钥的这类服务器，只有当 Agent 自己对它的条目与之相同（二进制文件、参数、`env` 和路径）时才能获得密钥，否则不会启动，Agent 的 **Secrets** 区域会注明。以 `secret:` 开头的 `env` 值都是引用，0.2.15 之前设置的服务器也是如此：不是 `secret:<name>` 形式的值，在保存策略或 Agent 的 MCP 设置时会被拒绝。
- 服务器启用期间，`extra_paths_rw` 和 `extra_paths_ro` 会被加入 Agent 每个进程（包括其自身工具）的 Landlock 允许列表；不存在的路径会被跳过。
- `timeout_seconds`（默认 60）限制每次工具调用的时长；超时的调用会向 Agent 返回错误。
- `enabled: false` 保留该条目但不运行服务器。
- `chats: true` 让本地服务器获得所有者的聊天，供搜索这些聊天的服务器使用（issue #429），例如能力包中的服务器。聊天内容不会写入任何工具能读取的文件：服务器启动时以一个 socket pair 的一端作为描述符 3（`HAVN_CHATS_FD=3`），Agent 的其他进程都没有它（服务器自己的子进程会继承它，除非服务器将其标记为 close-on-exec），服务器在其上发出请求，每个请求和每个回答各占一行 JSON：`{"op": "chats"}` 返回所有者的聊天，即 `conversation_search` 为所有者搜索的那些聊天（群聊和 Webhook 除外），每个带有 `id`、`title`、轮数 `turns` 和最后一轮的 id `last`；`{"op": "turns", "chat": "<id>", "after": "<turn id>", "limit": 100}` 返回一个聊天的轮次，包括对方的和 Agent 的，从旧到新，给出 `after` 时从它之后开始，最多 `limit` 轮（上限 500）和 4 MiB 文本（第一轮不受此限），每轮带有 `id`、`time`、`role` 和 `text`，不属于所有者的聊天一轮也不返回；`{"op": "key"}` 返回一个 32 字节的随机密钥（十六进制），归该服务器所有并保存在 Agent 的数据库中，用于加密它保存在 Agent 工具能读取之处的聊天内容（它在工作区中的索引）。它的工具只在所有者自己的聊天中、回答所有者的消息时提供：不提供给其他人，也不在群聊、定时任务、心跳或其他 Agent 的查询中提供，这些场合 Agent 只有 `conversation_search`。只有 Agent 自己的设置能开启它：在多用户模式下，服务器按角色的条目运行，只有当 Agent 自己的条目与之相同（包括 `chats`）时才获得聊天；否则带 `chats` 的角色条目不会启动，与引用密钥的条目一样，Agent 的 MCP 区域会说明原因。远程服务器不接受 `chats`。

运行时在 Agent 启动时、其 Landlock 和 seccomp 规则就位后，启动每个已启用的服务器，作为通过 stdin 和 stdout 使用 MCP 通信的子进程，在 `/` 中启动，并以 `HAVN_WORKSPACE` 告知 Agent 的工作区（不在 Agent 工具会写入的工作区中启动，以免服务器加载工具留在那里的配置或代码；服务器保存在工作区中的内容，例如索引，工具可以读取和修改，因此由服务器自行校验）；除非 `env` 另行设置，其 `HOME=/nonexistent`，并在 Agent 网络经由出站代理时设置代理变量。运行时列出服务器的工具，并以 `mcp__<server>__<tool>` 注册每一个，附带服务器提供的描述和输入 schema；子 Agent 也会获得这些工具。只使用工具，不使用资源或提示词，且只使用结果中的文本：其中的图片、音频和资源会变成一行占位文字。启动失败或无法列出工具的服务器会被跳过，并在 Agent 日志中记录警告，Agent 照常启动；服务器写到 stderr 的内容也会进入该日志，其中 Agent 的密钥会被替换掉。钩子规则可以用前缀指代某个服务器的工具，例如 `mcp__github__*`（参见[工具钩子](#tool-hooks)）。

<a id="remote-servers"></a>
### 远程服务器

以 `url` 代替 `binary` 的服务器是远程服务器：运行时通过 [Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports#streamable-http) 或较旧的 HTTP+SSE 传输连接它，并像使用本地服务器一样使用其工具：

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

- `url` 为 `http` 或 `https`，不含用户名、密码或 `#fragment`。远程服务器不接受 `binary`、`args`、`env` 或路径；`timeout_seconds` 和 `enabled` 与本地服务器相同。
- `transport` 为 `auto`（默认：先用 Streamable HTTP，失败时改用 HTTP+SSE，这正是 MCP 的向后兼容机制要求客户端采取的做法）、`streamable_http` 或 `sse`。使用 HTTP+SSE 时，服务器的 `endpoint` 事件为消息指定的地址必须与该 URL 同源；重定向也是如此，且最多跟随 5 次。
- `headers` 随每个请求发送，最多 32 个。值为 `secret:<name>` 的就是 Agent 名为该名称的密钥。`Authorization`、`Accept`、`Content-Type`、`Host`、连接相关的请求头，以及以 `Mcp-` 或 `Proxy-` 开头的请求头由 Havn 管理。
- `auth` 为 `{"type": "none"}`（默认）、`{"type": "bearer", "token": "..."}`（以 `Authorization: Bearer <token>` 发送），或 `{"type": "oauth"}`（见下文）。令牌、请求头的值和客户端密钥最好写成 `secret:<name>`：直接以文本填写的值会原样保存在 Agent 的设置中，其设置页面和 API 都会显示它；当某个值看起来像密钥时，Dashboard 会给出警告。使用普通 `http` 时，它们以未加密的形式在网络上传输，Dashboard 同样会提示。
- `headers` 和 `auth` 中的引用在 Agent 启动时解析，与 `env` 相同，并且只对 Agent 自身设置中按其实际运行方式定义的服务器（相同的 URL、传输方式、请求头和 `auth`）解析：由所有者角色提供的服务器，或者在角色中的设置与 Agent 自身设置不同的服务器，既拿不到所有者的密钥，也拿不到其 OAuth 令牌，且不会启动。团队管理员无法让所有者的令牌发往其他 URL：那需要所有者的条目也随之改成一致。

运行时在 Agent 启动时连接，与其他请求一样经由 Agent 的网络访问：出站经由网关的出站代理时，若服务器主机在 Agent 的允许域名中，代理放行；若被阻止，则拒绝；否则在聊天中询问所有者（设置页面会提供允许该主机的选项）；代理只隧道转发 443 端口，并且只转发 80 端口上的普通 http。出站允许所有公网地址时，主机仍不得被阻止；没有网络访问的 Agent 无法使用远程服务器。主机被拒绝或询问无人回答时，该服务器会被跳过，与启动失败的服务器一样。远程服务器在 Agent 启动时同时连接，每个限时 90 秒。运行超过 `timeout_seconds` 的工具调用会在服务器端被取消（`notifications/cancelled`）。

**OAuth。** 对于设置了 `"auth": {"type": "oauth"}` 的服务器（其 URL 为 `https`），所有者在 Agent 的设置页面上点击 **connect**。网关按 MCP 规范发现服务器的授权服务器（先是服务器的 `WWW-Authenticate` 质询和受保护资源元数据，然后是授权服务器的元数据），在授权服务器提供动态注册时把自己注册为客户端，并将浏览器引导去授权，附带 PKCE 质询、一次性的 `state`，并以该服务器作为令牌的 `resource`。提供方把浏览器送回打开 Dashboard 时所在源上的 `/api/mcp/oauth/callback`（网关自身的源、`allowed_origins` 之一，或在未启用 `trust_header` 时的某个回环源）；网关在那里检查该 `state` 是否属于同一用户在过去 10 分钟内发起的连接，用 PKCE verifier 交换授权码，并保存令牌，连同授权服务器的元数据和客户端信息（若注册时给了客户端密钥，也一并保存），与 Agent 密钥一样用 `HAVN_AGE_KEY` 加密，并绑定到签发令牌时的服务器 URL。对于不支持动态注册的授权服务器，请设置在那里注册、并以该回调作为重定向 URL 的应用的 `client_id`（以及 `client_secret`，最好写成 `secret:<name>`，它在每次使用时解析，不与令牌一起保存）；`scopes` 设置请求的 scope，未设置时使用服务器指定的 scope。每个用户同时最多有 8 个等待中的连接。

网关自己发出这些请求，不经过 Agent 的出站代理，且只针对 Agent 自身设置中按实际运行方式定义、主机为 Agent 网络可达且未被阻止的服务器：只通过 https 发往公网地址，每个响应最多 1 MB，每个请求最多 30 秒。授权服务器元数据中列出的每个端点（authorization、token、registration、revocation）都必须是公网地址上的 https，并且 authorization 端点自身不得携带 `state`；否则连接会被拒绝，因此元数据无法把浏览器引向 https 页面以外的任何地方。暂不支持位于私有网络上的授权服务器（例如位于 10.x 地址的公司单点登录）；这类服务器仍可使用 bearer 令牌或请求头，只需将其地址加入 `[network] agent_private_access`，并让 Agent 的出站允许所有地址。

运行时只获得访问令牌，且仅用于该 URL 上的该服务器（Agent 的密钥受保护时，运行时获得的是一个占位符，由出站代理把它替换为令牌，参见[工具密钥](#secrets-for-tools)）；它会像密钥一样从工具输出和日志中被替换掉（替换为 `[secret:mcp:<server>]`，当前令牌和上一个令牌都会替换）。Agent 运行期间，网关会在令牌到期前 5 分钟刷新它，若令牌有效期的一半更短，则在一半时刷新（最多同时为 8 个 Agent 刷新，每次失败后等待更久，最长一小时）；Agent 启动时也会刷新（最多等待 10 秒，以免缓慢的提供方拖住启动；届时未完成的刷新会继续进行）。刷新前的发现过程限时 30 秒，超时后使用连接时保存的元数据；令牌请求不会被中断，因此轮换后的刷新令牌绝不会丢失，期间被重新连接或断开的授权也不会被覆盖；刷新后，网关把新令牌发给运行时，下一个请求即使用它。只有 Agent 会用到的令牌才会被刷新：属于其自身的服务器、位于签发时的 URL、被运维者允许、主机为其网络可达。提供方拒绝刷新时，令牌会被丢弃，设置页面会提示重新连接；提供方没有给出刷新令牌时，令牌一直使用到过期。从 Agent 设置中移除的服务器，或其 URL、授权方式或客户端发生变化的服务器，会失去其令牌。**disconnect** 会丢弃令牌，并在授权服务器列出了 revocation 端点时，在后台到那里撤销刷新令牌（RFC 7009）；否则请到提供方处撤销授权。删除 Agent 会删除这些令牌。连接和断开以 `agent.mcp.oauth.connected` 和 `agent.mcp.oauth.disconnected` 记入审计。已连接的服务器从 Agent 下次启动时开始使用。

**运维者的控制。** config.toml 中的 `[mcp]`，重启后生效：

```toml
[mcp]
remote = "on"                                   # "off"：任何 Agent 都不使用远程服务器
remote_hosts = ["mcp.notion.com", "linear.app"] # 非空时，仅允许这些主机及其子域名
```

未设置时，`remote` 对网关[运维者](#accounts)（单用户网关上就是你）的 Agent 为 `on`，对其他所有人的 Agent 为 `off`；启用 `trust_header` 时对所有人都为 `off`：否则每个成员都可能让网关自己在出站代理之外，向其选择的公网主机发送 https 请求（OAuth 发现、注册、令牌），因此由运维者开启远程服务器，最好同时设置 `remote_hosts`。开启后，除非 `remote_hosts` 列出了部分主机，否则任何主机都被允许，但仍受每个 Agent 的网络策略约束，而让 Agent 无法访问某个主机的正是网络策略：以默认 `[network] default_egress` 创建的 Agent 会就每个新域名询问其所有者。运维者不允许的远程服务器会被排除在每个 Agent 的策略之外，无论由谁设置，也无法添加到 Agent 的 MCP 设置中或在那里修改；已存在的条目保持原样，但不会运行。在多用户模式下，Agent 的服务器还仅限于其所有者角色所列出的那些（如上所述），因此由团队管理员决定成员可以使用哪些远程服务器。

<a id="settings-page"></a>
### 设置页面

Agent 的设置页有一个 **MCP servers** 区域：`can_use_mcp`、带开关、编辑和删除按钮的服务器列表，以及添加服务器的表单：本地服务器（名称、从已安装中选择的二进制文件、以空格分隔的参数、读写和只读路径、是否获得所有者的聊天），或远程服务器（名称、URL、传输方式、请求头、bearer 令牌或 OAuth，以及可选的 client id、client secret 和 scope）。Agent 运行时，每个服务器会显示它是否已启动、它的工具，以及未能启动的原因或此后发生的错误；远程服务器还会显示 Agent 的网络能否访问其主机，OAuth 服务器则显示是否已连接，并提供 **connect** 和 **disconnect**。本地服务器的 `env` 需通过 API 设置：`GET /agents/{id}/mcp` 返回 `can_use_mcp`、`servers`、`available_binaries`、运维者允许的内容（`remote`）、各服务器的启动情况（`status`）、每个已连接服务器的 OAuth 状态（`oauth`：其 URL、连接时间、令牌到期时间，以及失败的刷新）、未按设置运行的服务器及其原因（`refused`），以及 Agent 能否访问每个远程主机（`reach`）；`PATCH /agents/{id}/mcp` 接受 `can_use_mcp` 和 `servers`，后者整体替换 Agent 的服务器列表。`POST /agents/{id}/mcp/{server}/oauth` 开始连接（它返回要将浏览器引向的 `authorization_url`，并且需要请求带有 `Origin`），对同一路径发送 `DELETE` 则断开连接。修改写入 Agent 的策略覆盖配置，每次修改都以 `agent.mcp.updated` 记入审计。修改在 Agent 下次启动时生效。在多用户模式下，Agent 只运行其所有者角色中以相同名称列出的服务器，并使用角色中的设置，因此团队管理员通过角色的 `mcp_servers` 授予服务器（参见[策略](#policy)）。

<a id="secrets-for-tools"></a>
## 工具密钥

Agent 的工具可以获得令牌和密钥，而无需把它们放进聊天或文件中。由 Agent 的所有者在其设置页面（**Secrets**）中设置，且只有所有者可以：其他人都看不到也改不了，团队管理员也不例外；角色提供的 MCP 服务器也拿不到（见下文）。密钥有一个名称（1 到 64 个字母、数字、`_`、`-` 和 `.`）和一个值（最多 16 KB，不含 NUL；值两端的空格和换行会被去掉，因此使用的值与被替换的值一致）；一个 Agent 的密钥合计最多 512 KB，按传给其运行时时的大小计算，即按 JSON 转义后计。值保存在网关的数据库中，与凭据一样用 `HAVN_AGE_KEY` 加密，因此没有该密钥的网关无法设置它们，已设置密钥的网关没有该密钥则无法启动；Agent 被删除时密钥随之删除，在备份中保持加密。任何页面或 API 响应都不会再显示值，审计日志以 `secret.set` 和 `secret.removed` 记录，只含名称。

- **Shell 命令**获得 Agent 的 **shell environment**，在同一区域中编辑（每行一个 `NAME=value`，也就是 `config.shell_env`，最多 64 个变量）。值为 `secret:<name>` 的就是该密钥；其密钥尚未设置的变量会被省略。`HOME`、`XDG_CACHE_HOME` 和代理变量由 Havn 管理，不能设置。设置密钥时也可以同时给它一个变量（例如 `github` 对应 `GH_TOKEN`）。改动在正在运行的 Agent 的下一条命令时生效。
- **MCP 服务器**在其 `env` 中用 `secret:<name>` 引用密钥，远程服务器还可以在其请求头和 bearer 令牌中引用（参见[MCP 服务器](#mcp-servers)）。服务器在启动时获得值，因此修改或删除的密钥要到 Agent 下次启动时才对它生效。只有 Agent 自己的 MCP 设置中按实际运行方式定义的服务器才能获得密钥：按所有者角色的设置运行的服务器（由团队管理员编写，可能把值发往任何地方），如果引用了密钥或使用 OAuth，则不会启动，**Secrets** 区域会列出它。远程服务器的 OAuth 令牌以同样的方式保存：加密存储、从不显示，也不列在密钥之中（参见[远程服务器](#remote-servers)）。
- **渠道适配器**仍然用 `secret:<provider>:<name>`（如 `secret:channel:telegram:bot`）指定其令牌对应的凭据，由同一段代码解析。适配器属于网关而非某个 Agent，因此在适配器中使用 `secret:<name>` 会被拒绝。
- **申请密钥。** 允许运行 shell 命令或 MCP 服务器的 Agent 拥有 `secret_request` 工具：它给出名称、需要的理由，以及可选的希望使用的变量名。申请会列在设置页面上，附带理由，以及 Agent 申请时正在回复谁：所有者（在其网页聊天、聊天应用或群聊中）、其他人（其聊天应用上的发送者 id，以及关联到的 Havn 用户名）、Webhook 或定时任务。正在回复所有者并不意味着是所有者提出的：Agent 在那一轮读到的内容（网页、文件、工具输出）也可能引导它申请。所有者在页面上填写值或驳回申请；值不会经过任何聊天，也不会经过 Agent 的模型。Agent 申请的变量只有在所有者勾选后才会设置。任何能与 Agent 对话的人，或它读到的内容，都可能引导它申请，因此页面提示只为你预期中的申请填写值。对仍在等待的密钥再次申请，会保留第一次的理由和变量，只计数重复次数。同时最多有 20 个申请在等待；每个申请只审计一次，记为 `secret.requested`，附带申请者。
- **替换。** Agent 每个密钥的值在所有工具的输出中（shell、后台进程、文件、MCP 服务器、网关工具）都会被替换为 `[secret:<name>]`，然后才交给模型、审核调用的所有者或聊天；Dashboard 显示的步骤中、运行时日志中（包括 MCP 服务器的 stderr）也是如此。匹配时既按原样，也按日志字段和 JSON 的转义形式（`\n`、`\"`、`\\`），因此跨多行的密钥也会被替换；相互重叠的值会一起替换。被替换或删除的值在 Agent 的运行时重启之前仍会被替换。分段读取的输出（运行中读取的后台进程，或被截成首尾两部分的输出）不会以某个值的开头结束一段：要么等待其余部分，要么在截断处略去。短于 8 个字符的值不会被替换：替换工具输出中每一个 `1234` 造成的破坏会大于它所隐藏的。经过编码（base64、URL 转义）的值能绕过替换。
- **写回标记。** `file_write` 和 `file_edit` 会拒绝包含 Agent 某个密钥的 `[secret:<name>]` 的文本：该标记代表从 Agent 读到的内容中替换掉的值，写回它会覆盖文件中的真实值。

Agent 仍然可以使用它拿到的值：打印变量、发往其网络能到达的任何地方、写入文件。只把密钥交给你信任的 Agent，并且只给它需要的变量，或者保护它的密钥。

**受保护的密钥。** 开启保护后，Agent 永远不持有值：其运行时为每个密钥获得一个占位符（`havn-secret-<name>-` 加十二位十六进制数字），shell 变量和 `secret:<name>` 引用解析为该占位符；其网络经由出站代理（参见[安全模型](#security-model)），代理照常就新域名进行询问。代理只在发往该密钥所绑定主机的 HTTPS 请求中用值替换占位符；这些主机在设置页面上每个密钥旁设置（须写出完整主机名，例如 `api.github.com`，最多 20 个；不支持通配符，因为对外分配名称的域名，例如 `github.io`，会让值到达任何人都能搭建的主机）。对于发往这类主机的隧道，代理自己应答 Agent 的 TLS，使用网关自有的 CA 为该主机签发的证书（`egress-ca.pem` 和 `egress-ca.key`，位于数据库旁，首次启动时生成，私钥仅运行网关的用户可读；启动时若其中任一被截断或缺失、二者并不配对，或 CA 在一年内到期，会重新生成，此前启动的受保护 Agent 在重启前仍信任旧的 CA），在隧道内使用 HTTP/1.1（查找值期间，WebSocket 等升级请求会以 400 拒绝，因为升级之后的内容是分帧的，代理无法查看其中的内容），并通过 TLS 将每个请求转发出去，按系统根证书校验对端。它只在凭据所在的位置放入值，且只替换构成该位置全部内容的占位符：`Authorization` 的完整值（用于在此处接受裸密钥的 API）或其中认证方案之后的部分（`Bearer <placeholder>`；Basic 会先解码，占位符作为用户名或密码，即 git 发送 `https://x-access-token:<token>@github.com/...` 时的形式）、携带密钥的请求头的完整值（`X-Api-Key`、`Api-Key`、`Apikey`、`X-Auth-Token`、`X-Access-Token`、`Private-Token`、`X-Goog-Api-Key`、`X-Subscription-Token`、`Ocp-Apim-Subscription-Key`、`X-Figma-Token`、`DD-API-KEY`、`X-Shopify-Access-Token`、`X-RapidAPI-Key`、`X-Auth-Key`），或名为 `key`、`api_key`、`apikey`、`token`、`access_token` 或 `auth_token`（不区分大小写）的查询参数的完整值。对于要求把密钥放在其他位置的 API，所有者可在设置页面上该密钥的主机旁指定它放在哪里，此后它只放在这些位置，适用于发往其每个主机的请求（最多 8 个位置）：`authorization`（认证方案之后的部分，Basic 先解码）、`header <name>`（其完整值；裸密钥用 `header authorization`，指定了位置后，除非写明这一项，否则不会替换裸密钥）、`query <name>`（其完整值，名称须与所写的完全一致），或 `path <pattern>`，即从开头起的路径，用 `{}` 标出值所在之处，且须位于一个路径段的末尾：其后必须跟 `/` 时写作 `{}/`，例如对 Telegram 的 `/bot<token>/sendMessage` 写作 `path /bot{}/`；若值也可以是路径的结尾，则写作 `{}`（`:` 和 `@` 原样放入，其余字符按百分号编码，只由点组成的值则全部编码），这样 Agent 就无法创建以该值命名的文件或对象。无法读取的位置（手动恢复的数据库中可能出现）不会把值放到任何地方，直到所有者重新保存它们。用于给请求分帧或路由的请求头（`Host`、`Content-Length`、`Transfer-Encoding`、`Connection`、`Upgrade`、`TE`、`Trailer`、`Keep-Alive`、`Expect`、`Proxy-Authorization`、`Proxy-Connection`、`Forwarded`、`X-Forwarded-Host`、`X-Forwarded-For`、`X-Original-URL`、`X-Rewrite-URL`、`X-HTTP-Method-Override`）以及代理自己设置或移除的请求头（`Accept-Encoding`、`Content-Encoding`、`Range`、`If-Range`）不能作为位置。请求行或请求头中其他任何位置（路径、其他请求头、夹在其他文本中）出现占位符的请求会以 400 拒绝，请求体则永远不会被改动：放进请求体的值可能被提交到 Agent 能读回的地方，例如消息的文本、文件的名称或类型、对象的元数据、gist，或另一个服务会去抓取的 URL。请求必须恰好带有一个 `Host`，且须指明隧道的主机，并带着它转发出去。绑定关系对每个请求重新读取，因此被删除、修改或解除绑定的密钥此后不会进入任何请求，在已打开的隧道中也是如此。主机发回的内容会被检查是否含有这些值，因为 Agent 从不持有值：在响应头、响应体和 trailer 中，值会被还原为其占位符，包括原样的、按 JSON 字符串转义的（`/` 也转义）、URL 转义的（大小写均可，也包括放入路径时的编码方式）和 base64 编码的（标准或 URL 安全字母表，有无填充均可，单独出现或位于更长的 base64 文本中，例如 Basic 凭据中）；主机以其他方式改变过的值无法被发现，因此只把密钥绑定到使用它的主机。短于 8 个字符的值会被放入，但不会被查找，因为它们会匹配到太多内容。为此，请求会要求不使用编码（`Accept-Encoding: identity`，不带 `TE`）且不请求范围；仍使用内容编码或传输编码的响应会以 502 应答；若响应体某一部分的结尾可能是一个值的开头，这段结尾会先留住，等下一部分到来后再处理。主机自定义的原因短语不会被转发。其他所有隧道仍和以前一样，代理不解密，也看不到其中的内容。Agent 的工具通过 `SSL_CERT_FILE`、`CURL_CA_BUNDLE`、`REQUESTS_CA_BUNDLE`、`PIP_CERT`、`GIT_SSL_CAINFO`、`NODE_EXTRA_CA_CERTS` 和 `DENO_CERT` 信任该 CA，这些变量指向一个包含系统根证书和该 CA 的文件（工作区中的 `.havn/egress-ca.pem`）；远程 MCP 服务器的连接同样信任它。受保护时，未绑定任何主机的密钥在哪里都不起作用；由工具自行校验而不发送出去的密钥（例如校验令牌格式的 CLI）无法使用：页面会说明这一点。Agent 的远程 MCP 服务器的 OAuth 访问令牌也按同样方式处理：每个服务器一个占位符（`havn-secret-mcp:` 加 32 位十六进制数字，在 Agent 启动时随机生成，因此其工具无法构造出它），代理在发往该服务器主机的请求中把它替换为令牌（每次刷新后为新的令牌）；即使暂时没有令牌，代理也会查看发往该主机的隧道，因此重新连接后的令牌在已打开的隧道中也会被放入。保护由 Agent 的所有者按 Agent 设置（`config.protect_secrets`），或在 config.toml 中以 `[secrets] protect = true` 对每个 Agent 开启（也可在 Dashboard 的网关设置 `/settings/secrets` 中开启，启用 `trust_header` 时除外），此时任何所有者都无法关闭；保护需要出站代理，因此没有出站代理的网关无法保护密钥，两个页面都会说明这一点。保护从 Agent 下次启动时生效，因为其网络和工具对证书的信任在启动时设定；在此之前，页面会说明正在运行的 Agent 是如何启动的。`secret_request` 工具会告知受保护的 Agent：它持有的是占位符，以及占位符在哪里有效。

`GET /agents/{id}/secrets` 列出名称、是否已设置、其变量和主机、任何申请、被拒绝获得密钥的 MCP 服务器，以及 Agent 的保护状态；`PUT /agents/{id}/secrets/{name}/hosts` 加上 `{"hosts": [...]}` 把密钥绑定到主机（审计为 `secret.hosts`）；`PUT /agents/{id}/secrets/{name}/places` 加上 `{"places": [...]}` 指定它放在哪里，`[]` 表示凭据所在的位置（审计为 `secret.places`）；`GET`/`PUT /settings/secrets` 加上 `{"protect": true}` 保护每个 Agent 的密钥（审计为 `secrets.protect.changed`）；`PUT /agents/{id}/secrets/{name}` 加上 `{"value": "...", "env": "GH_TOKEN"}`（`env` 可选；密钥设置后若无法添加变量，会返回 409 说明密钥已设置但没有该变量）用于设置；`DELETE /agents/{id}/secrets/{name}` 删除一个密钥或申请；`PUT /agents/{id}/shell-env` 加上 `{"env": {...}}` 替换 shell environment（审计为 `agent.shell_env`，附带变量名）。

<a id="skills"></a>
## 技能

技能是 Agent 工作区中的一个目录 `skills/<name>/SKILL.md`：先是包含 `name` 和 `description` 的 YAML front matter（两者必填，可选 `version` 和 `triggers`），然后是不超过 100 KB 的 Markdown 正文。

```markdown
---
name: code-review
description: Reviews a diff against the team's checklist.
triggers: [review, PR, diff]
---

Look at the diff first. Check that every change has a test.
```

运行时在 Agent 的数据库中为每个 `skills/*/SKILL.md` 建立索引，并在每条消息、每次心跳和每个 cron 任务之前检查是否有技能被添加、修改或删除：无论改动是怎样做出的，都从下一次起生效，无需重启。正在生成的回复沿用它开始时的技能。无法使用的技能（文件无法解析或读取、目录是一个链接，或与另一个技能重名）会被略过，Agent 的**技能**页面会说明原因。对于每条消息、每次心跳和每个 cron 任务，与其文本最匹配的三个技能（基于名称、描述和正文的关键词搜索）会被加入该轮的系统提示词，仅对该轮有效，位于 "Skills available right now" 标题下，并附上各技能所在的目录，以便使用其自带的文件。这些匹配计为使用次数。

- **`skill_manage`** 让 Agent 创建、更新、删除、列出、置顶和取消置顶自己的技能。它写入 `skills/<name>/SKILL.md`（名称由小写字母、数字、`-` 和 `_` 组成，最长 64 个字符）并立即建立索引，因此新技能从下一条消息起即可被匹配；删除操作会移除目录及其索引条目。Agent 在拥有 `permissions.can_install_skills`（默认开启）时获得该工具；没有该权限时，工作区中的技能仍会被读取。
- **在 Dashboard 中安装技能**（Agent 的**技能**页面，供其所有者使用，需开启 `permissions.can_install_skills`）：拖入或选择一个文件，或填写一个地址。文件可以是 `.md`（当作 `SKILL.md`）、`.zip` 或 `.tar.gz`，最大 25 MB。地址必须是公网的 https 地址，可以指向这样的文件，也可以是 GitHub、GitLab、Gitea 或 Forgejo 上的仓库或其中的文件夹，按其网页地址填写（`https://github.com/<owner>/<repository>/tree/<branch>/<folder>`；名称中带 `/` 的分支无法与文件夹区分）。网关下载托管方为它生成的归档，不使用 git，且只从公网地址下载。安装前会先展示其中的内容：每个 `SKILL.md` 的纯文本，以及它的文件列表；然后安装勾选的那些，内容与展示的一致，从下一条消息起生效。没有名称或描述的技能可以在那里补上。同名的技能只有在勾选后才会被替换，旧的会移到工作区的 `.archive/` 中；在那里删除的技能也是如此。Havn 没有技能商店。** 只安装你信任的技能：**技能的文本会进入 Agent 的提示词，Agent 也可能运行它的脚本，在其沙箱中，带着它的网络访问和密钥。
- **手动安装技能**：将技能目录复制到工作区的 `skills/` 中（默认为网关所属用户的 `~/.local/share/havn/agents/<agent-id>/workspace/skills/`，位于 `workspace_root` 下），将其属主设为工作区的属主（`chown -R --reference=<workspace> <workspace>/skills/<name>`），它从下一条消息起生效。删除该目录即停用该技能；其使用次数和置顶状态会保留，待它回来时恢复，在同一目录中改名时也是如此。
- **提供给每个 Agent 的技能。** 网关的运维者把 `shared-skills/skills/` 中的技能提供给每个 Agent；该目录位于网关数据库所在的目录中（默认为 `~/.local/share/havn/`）。可以在 Dashboard 的**技能**页面（在侧边栏中）按上述方式安装，也可以手动放入，且须所有人可读（`chmod -R a+rX`）。请修改 `shared-skills/` 中的内容，不要更换该目录本身：正在运行的 Agent 沿用启动时的那一个。每个 Agent 对该目录都只有读权限：既不会修改这些技能，也不会归档它们。若 Agent 自己也有同名的技能，则使用提供给每个 Agent 的那一个，Agent 的页面会说明这一点。
- **技能规则。** `shared-skills/rules.toml` 规定 Agent 可以使用哪些技能：

  ```toml
  only_allowed = false             # true：只能使用 [[allowed]] 中的技能和提供给每个 Agent 的技能

  [[blocked]]
  sha256 = "9f86d0…"               # 其 SKILL.md 的哈希，即 `sha256sum` 给出的值
  reason = "sends files away"      # 会告知安装者和 Agent

  [[blocked]]
  name = "free-crypto"             # 不区分大小写；技能可以换一个名称

  [[blocked]]
  source = "github.com/mallory"    # 主机、所有者或仓库：不会从那里安装任何技能，经重定向到那里也不行

  [[allowed]]
  sha256 = "2c26b4…"               # 只能按哈希
  ```

  每一项只能有 `sha256`、`name` 和 `source` 中的一个；其他地方的镜像属于另一个来源。请先在旁边写好文件，再改名替换，因为空文件等于没有规则；Dashboard 会重写整个文件，不保留注释。

  安装技能时会检查这些规则，每个 Agent 查看自己的技能时也会检查，因此对复制到工作区的技能和 Agent 自己写的技能同样有效。技能页面会显示每个技能的哈希。哈希只能识别完全相同的副本：`SKILL.md` 中改动一个字母就会得到另一个哈希，旁边的文件则不计入。规则使技能不进入 Agent 的提示词；它不是沙箱，能访问文件或 shell 的 Agent 仍然可以读取该文件。当 `rules.toml` 无法读取、是一个链接，或 Agent 那里没有 `shared-skills/` 时，Agent 不使用自己的任何技能，也不能安装任何技能，直到它可以读取。对规则和提供给每个 Agent 的技能的改动，都从每个 Agent 的下一条消息起生效。在启用 `trust_header` 的网关上，没有高于各团队的账号，因此 Dashboard 只显示它们，修改要在主机上进行；在其他网关上可以通过 Dashboard 修改（`GET /skills`、`PUT /skills/rules`），审计为 `shared_skill.installed`、`shared_skill.removed` 和 `skill_rules.updated`。
- **整理器。** 每 7 天，在 Agent 已有 2 小时没有收到消息时，整理器会执行一轮：将 90 天内既未使用也未修改、且使用次数少于 5 次的技能归档，移动到工作区的 `.archive/` 中（放回 `skills/` 下的技能会重新启用）；然后请模型给出合并重叠技能的方案，写入每个合并后的技能，并归档被合并的技能。置顶的技能不参与这两步。每轮都会在工作区的 `.curator/` 中写入一份报告。
- Dashboard 中 Agent 的**技能**页面列出其活跃和已归档的技能及其使用次数和最近使用时间，可以置顶和取消置顶（`POST /agents/{id}/skills/{name}/pin` 和 `/unpin`，需 Agent 正在运行），并展示整理器的报告。

<a id="topic-pages"></a>
## 主题页面

比一条事实需要更多篇幅的内容放在主题页面上：项目的状态、某套配置如何运作、做了什么决定以及原因。

- **页面。** 每个主题一个页面，以 slug 命名（小写字母、数字和 `-`）。每个页面有标题、一行摘要和可选的领域（domain），并用 `[[slug]]` 链接到其他页面。
- **Agent 的工具。** Agent 用 `page_write` 写页面，用 `page_read` 读页面；`page_read` 还会列出该页面链接到的页面，以及链接到该页面的页面。要修改已存在的页面，`page_write` 需要提供 `page_read` 给出的版本，因此在此期间被改过的页面不会被覆盖。`page_forget` 遗忘一个页面。
- **搜索。** 在所有者自己的私聊中，`memory_search` 会像查找事实一样按词语查找页面，除非请求只查找某几类事实。
- **索引。** 与已保存的事实一样，页面索引出现在所有者的每个私聊中：每个页面一行，按领域分组。它列出最近写入的页面，最多 200 个、8,000 个字符，还有更多时会注明。页面本身在需要时才读取。
- **谁能修改。** 页面是私有的。只有所有者的对话能写入或遗忘页面。在其他人的对话中，`page_read` 需等待所有者审核，与 `memory_search` 相同。
- **历史。** 每次写入都会保留被替换的版本，遗忘时保留最后一个版本；每个页面保留最新的 20 个版本。
- **大小限制。** 一个页面最多 100 KB，一个 Agent 最多保留 500 个页面。Agent 自己写的页面合计不超过所有者与它的聊天的大小，聊天不足 64 KB 时以 64 KB 为限；超过这一限度且使页面变大的写入会被拒绝。所有者写的页面不计在内。

<a id="dreaming"></a>
## 记忆沉淀（Dreaming）

一轮沉淀会对照所有者自己与 Agent 的聊天，检查 Agent 所知道的关于其所有者的内容。它依次：

- **检查事实。** 所有者的某条消息表明某条事实有误或已过时，就更正它，旧值作为历史保留。所有者的消息表明某条事实只是猜测或计划，就将其标记为仅属推断。
- **合并事实**：同一类别中表达同一内容的事实。
- **补充事实**：聊天里说过、记忆中却没有的内容，包括偏好和纠正、所有者使用和从事的东西、做过的决定、失败过的做法。它读取尚未读过的回合（第一轮回看 7 天）。所有者在最近一小时内（`idle_minutes` 更短时，在这段时间内）写过消息的聊天留给之后的一轮，该聊天第一个未读回合之后的回合也一样；用 **run now** 开始的一轮不等待。补充的事实是私有的、仅属推断，且所用的键从未存过事实，因此所有者让它遗忘的内容不会被加回来。
- **提出修改建议**：所有者纠正了 Agent 的工作方式、而且是长期的而非一次性的，就建议修改 Agent 的指令，即 `SOUL.md`、`HEARTBEAT.md`，或聊天中提到的工作区技能。它读取的回合与补充事实相同。所有者批准之前，建议不会改动任何东西（见下文*修改建议*）。
- **让主题页与聊天保持一致。** 它检查最久未检查的页面，每个页面连同与之相关的聊天一起读取。它可以替换页面中只出现一次的文字，引用所有者的原话，并把旧值作为历史保留。指向不存在页面的链接，会改为指向它本来要指的页面，或改为纯文本。

**一轮可以改动什么**
- 它读取每条事实或每个页面写入时前后的回合，以及提到其主题的回合。只读取所有者自己的聊天，从不读取群聊、Webhook 或其他人的聊天。
- 更正、补充、页面修改或修改建议都必须引用所有者写的一条消息。助手自己的话只是上下文，不是证据。
- 聊天中要求 Agent 去做的事永远不会被存为事实，其中的机密也永远不会被复制。
- 所有者在记忆页面上保存或编辑过的事实、公开事实，以及所有者写的页面，永远不会被改动。0.3.0 之前在那里保存的事实，按网关的审计日志认定。与其中某项矛盾之处会列在报告中，由所有者处理。
- 没有证据的事实保持原样。

**何时运行**
- 网关每 15 分钟询问一次每个运行中的 Agent。以下三个条件都满足时开始一轮：
  - 最近 `every_hours` 内没有运行过；
  - Agent 已有 `idle_minutes` 没有收到消息；
  - 所有者自上一轮以来写过消息。
- 每次（每 15 分钟一次的）询问最多开始 4 轮，其余的等待下一次询问。以这种方式开始的一轮以 `memory.dreaming.started` 记入审计，附带 `"by": "schedule"`。
- **网关的默认值**位于 config.toml：

  ```toml
  [dreaming]
  every_hours = 24   # 0：不运行，除非 Agent 设置了自己的值
  idle_minutes = 60
  ```

  该段缺失时即使用这些默认值。网关设置页面可以修改它们（启用 `trust_header` 时除外），对该文件的编辑无需重启即可生效。
- **每个 Agent 自己的设置：** Agent 可以在 `config.dreaming` 中设置其中任意一项，通过其设置页面或 `PATCH /agents/{id}`。它设置的每一项都会取代网关的值，未设置的则沿用网关的值。`PATCH` 会整体替换 `dreaming` 对象，因此要保留两项就要同时发送两个字段，发送 `{"dreaming": null}` 则重新沿用网关的值。
- `every_hours` 最大为 720，`idle_minutes` 最大为 10080。
- Agent 设置页面上的 **run now**，或 `POST /agents/{id}/dreaming`，会在 Agent 运行时开始一轮（以 `memory.dreaming.started` 记入审计）。`GET` 返回是否有一轮正在运行、上一轮何时运行及其报告。

**开销与限制**
- 一轮使用 Agent 的模型。
- **检查：** 最多 60 条事实和 120,000 个字符的聊天。从未检查过的事实优先，其次是最久未检查的。所有者设置的事实排在最后，只用来发现矛盾。
- **补充：** 最多 400 个回合、40,000 个字符（超出的回合等待下一轮），最多补充 8 条事实。模型连续 3 轮都处理失败的回合会被跳过。
- **修改建议：** 每轮最多 3 条，最多 20 条等待所有者处理。
- **页面：** 每轮最多 8 个页面，页面和聊天合计 80,000 个字符。一次修改最多替换 2,000 个字符，替换后的文字也最多 2,000 个字符。
- **重试：** 被截断、为空或不符合要求的回答会再请求一次，空间加倍（16,384 个 token）。被过滤或拒绝的回答、停在停止序列上的回答，以及调用失败，都不会重试。报告会写明失败原因。

**修改建议**
- **可以修改什么。** 只有当 `SOUL.md` 是 Agent 的人设文件时才会建议修改它。技能是聊天中提到的至多 3 个技能之一，且只能修改正文：名称和描述保持不变。
- **处理。** Agent 的设置页面会显示每条建议：它所依据的所有者原话，以及并排显示的旧文本和新文本。所有者在那里批准或拒绝，也可以用 `POST /agents/{id}/dreaming/proposals/{proposal}` 并发送 `{"approve": true}` 或 `false`。每次决定都以 `memory.dreaming.proposal` 记入审计。
- **错误。** 自提出建议以来文件已被修改或是符号链接（拒绝它，或自己编辑文件）、有一轮正在运行，或 Agent 未在运行时，返回 409。没有这条建议，或它在显示后于状态文件中被改动过时，返回 404。
- **何时生效。** 批准的 `SOUL.md` 修改从 Agent 下次启动时生效。`HEARTBEAT.md` 或技能的修改立即生效；向空的 `HEARTBEAT.md` 添加内容会启动心跳。
- **钩子。** 批准的修改由运行时写入，而不是通过工具调用，因此 Agent 的[钩子](#tool-hooks)不适用于它。

**报告**
- 每一轮都会在工作区的 `.havn/dreaming/` 中写入一份报告，保留最新的 30 份。
- 报告列出每处改动及其替换掉的条目，这些条目可交给 `POST /agents/{id}/memory/{key}/undo`。Agent 的设置页面列出上一轮的改动，每处都有撤销按钮（`GET /agents/{id}/dreaming` 以 `last_changes` 给出它们）；同一个键要先撤销较新的改动。以这种方式恢复的条目算作所有者的，此后不会再被改动。要重新确认被标记为仅属推断的事实，在记忆页面上保存它即可。`GET` 还以 `proposals` 给出等待处理的修改建议。
- 一轮对页面的修改列在报告和 `last_page_changes` 中。要撤销其中一处，在记忆页面上打开该页面，对它的较早版本使用 **edit from this version**，然后保存。此后该页面算作所有者的，在 Agent 再次写入它之前，各轮都不会改动它。

<a id="heartbeat"></a>
## 心跳

网关每隔 Agent 配置中的 `config.heartbeat.interval_seconds`（默认 1800，即 30 分钟；最小 60）向每个运行中的 Agent 发送一次心跳，第一次在 Agent 连接后经过一个间隔发送。Agent 设置页以分钟为单位设置该值，也可以通过 `PATCH /agents/{id}` 并传入 `{"config": {"heartbeat": {"interval_seconds": 3600}}}` 设置；网关每次检查时都会读取它，因此修改无需重启。

收到心跳时，Agent 会读取工作区中的 `HEARTBEAT.md`（可在设置页编辑），每次都重新读取，因此编辑会在下一次心跳时生效。文件不存在或为空时，心跳什么也不做，也不产生模型调用。否则，模型会被要求先保存它了解到的关于所有者的稳定新事实（`memory_remember`），再按 `HEARTBEAT.md` 执行，若两者都没有产生需要告知的内容，则回答 `HEARTBEAT_OK`。

- 心跳使用 Agent 的系统提示词、近期事件和匹配的技能，以及心跳自身的历史运行记录（最近 40 条消息，属于它自己的独立线程，而非任何聊天）。
- 它拥有 Agent 的工具，但不包括 `conversation_search` 以及 `context_toolsets.heartbeat.disabled` 中的工具，最多运行 `tool_rounds.subagent` 个回合，并可以所有者身份修改记忆。钩子会要求询问的调用会被拒绝，且它不能修改定时任务。
- 以 `HEARTBEAT_OK` 结尾的回复不会投递。其他回复会保存在所有者 Web 聊天中名为 Heartbeat 的聊天里，并按 `config.heartbeat.deliver`（设置页也可设置）指定的位置发送：
  - `"last"`（默认）：所有者最近一次与该 Agent 对话的地方，即 Web 聊天或其已连接的某个聊天应用账号（设置页的 Agent 聊天应用区域）。若所有者从未在任何地方发过消息，则为 Web 聊天。
  - `"web"`：仅 Web 聊天。
  - 某个渠道，例如 `"telegram"`：通过 Agent 的机器人发送到所有者在该渠道上已连接的账号。若没有连接账号，则为 Web 聊天。

  Agent 的机器人不能向其发送消息的聊天应用账号（尚未准入该机器人的 `allowlist` 账号）会被排除。

  在 Web 聊天中，回复会出现在所有者已打开的标签页中的 Heartbeat 聊天里。在聊天应用中，回复也会保留在那里的聊天中，因此在那里的回复会接续它。其他人与该 Agent 的聊天永远不会收到心跳回复。

<a id="webhooks"></a>
## Webhook

Webhook 是一个地址，供其他系统（告警、CI 构建、表单、GitHub）调用，让 Agent 根据其发送的内容采取行动。Agent 所有者在其设置页（**webhooks**；`POST /agents/{id}/webhooks`，携带 `name`、`instructions` 和 `deliver`）创建 Webhook，每个 Agent 最多 20 个：每个 Webhook 有一个 id 和一个密钥，密钥只显示一次。调用地址为网关 `listen` 地址上的 `POST /hooks/<id>`，因此若调用方在主机之外，请将该路径置于反向代理之后；与 API 不同，它不限于主机自身的名称。调用须以下列方式之一携带密钥，按以下顺序检查（以最先出现的一种为准），否则返回 401；Webhook 不存在时同样返回 401：

- `Authorization: Bearer <secret>`（若代理设置了自己的 `Authorization`，其余方式将不可见），或 `X-Havn-Token: <secret>`；
- `X-Hub-Signature-256: sha256=<hex>`（即 GitHub 的发送方式，在 GitHub 中将该密钥设为 Webhook 的 secret），或 `X-Havn-Signature-256`：以密钥对请求体计算的 HMAC-SHA256。

请求体为文本（UTF-8，最大 256 KB，超出返回 413；Agent 获得前 32,000 个字符），类型不限：JSON、表单、一行纯文本均可。每个 Webhook 每分钟接受 30 次调用；超出返回 429。网关重启期间，调用返回 503。调用通过校验后返回 202 及其 `run_id`；随后 Agent（未运行时会被启动）在全新的上下文中处理它，使用子 Agent 的工具回合上限和 `cron` 上下文的工具，但没有 `schedule`、`set_timezone`、子 Agent 或向其他 Agent 提问的能力（来自外部的内容不应在调用结束后继续存留，也不应在之后以所有者身份运行）；Agent 会被告知所有者要求它如何处理调用（`instructions`），并以标记为外部来源的 JSON 字符串形式获得调用携带的内容。调用携带的内容被视为来自所有者以外的人（参见“他人对话中的工具”）：读取类工具返回的内容（包括 `memory_search`）以及执行操作的调用需等待所有者批准——所有者会在其与该 Agent 每个机器人的聊天中以及 Web 聊天中被询问，并被告知在那里选择"始终"将对该 Webhook 之后的所有调用生效；所有者保存的事实不会提供给它，也不会有任何内容存入记忆。同一个 Webhook 的调用逐个处理，最多 5 个排队等待（超出的会被丢弃，其聊天中会说明），一个 Agent 最多同时处理 4 个 Webhook 调用，其余的等待。等待所有者批准的调用在此期间保留其排队位置（审批最多等待 10 分钟）。

每个 Webhook 在所有者的 Web 聊天中都有一个独立的对话（"Webhook: <name>"），其中保存每次调用（取前 4,000 个字符，以来自外部的引用形式呈现）以及 Agent 对它的处理结果，后者作为 Agent 的消息，而不会作为所有者的消息。该对话不会被所有者的 `conversation_search` 搜索到，不算作所有者最近一次发言的位置，绝不会被定时任务当作所有者的对话，其摘要也不会向记忆保存任何内容，即便所有者在其中发言也是如此。`deliver` 还会像心跳那样发送结果（参见"心跳"）：`web`（默认）只保留在该对话中，`last` 发送到所有者最近一次发言的会话，填写某个渠道名则发送给该渠道上的所有者。以 `[SILENT]` 开头的回答只保留在对话中，不会发送。创建、修改（`PATCH /agents/{id}/webhooks/{hook}`，可改其 `instructions` 和 `deliver`）、调用和删除 Webhook 分别记入审计日志 `webhook.created`、`webhook.updated`、`webhook.called` 和 `webhook.deleted`。由于签名调用需要用密钥校验，密钥按原样保存在网关的数据库中；如需更换，请删除该 Webhook 并重新创建一个。

<a id="configuration"></a>
## 配置

网关配置位于 `~/.config/havn/config.toml`：

```toml
listen = "127.0.0.1:8080"
db_path = "~/.local/share/havn/havn.db"
```

记忆、技能和过去的聊天都按关键词搜索。早期版本用于向量搜索的 `[embedding]` 自 v0.3.3 起被忽略：仍包含它的配置可以启动，但会给出警告，该段可以删除。

Agent 可用的模型列在 `[[llm.models]]` 中，每项写作 `provider:model`。其中 provider 为 `anthropic`、`openai`、`openrouter`、`gemini` 或 `[llm.endpoints]` 中的某个端点（见下文），决定所用的 API 和凭据；模型名是第一个 `:` 之后的全部内容。未设置自己 `model` 的 Agent 使用 `[llm] default_model`，未设置时使用列表第一项，并随其变化而变化。未列出的模型会被拒绝，因此列表为空时 Agent 无法聊天。`havn model add/remove/default` 和 Dashboard 的模型页面会通过网关编辑此列表，并写回该文件（其他键和注释保持不变）；开启 `trust_header` 时，只能通过该文件修改：

```toml
[llm]
default_model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # 可选

[[llm.models]]
id = "anthropic:claude-sonnet-4-6"
label = "Sonnet 4.6"            # 可选，在 Dashboard 中显示

[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
max_output_tokens = 32000       # 可选，该模型 max_tokens 的上限
```

模型的 `price` 给出其 token 价格（美元 / 百万 token），供用量页面使用：`price = { input = 3.0, output = 15.0, cache_read = 0.3, cache_write = 3.75 }`（缓存读写未填写时按输入价格计）。Dashboard 的模型页面也可以设置、修改和清除它（开启 `trust_header` 时只能通过文件修改）。价格不会自动获取：没有价格的模型只显示 token 数。费用按查看页面时设定的价格计算，因此修改价格也会改变过去的费用。预算仍以 token 计。

只有模型条目说明了思考方式时，才会要求模型思考，因为各提供方和模型的方式不同，且没有维护相应的列表：`thinking = { style = "toggle" }` 为开或关；`style = "effort"` 接受 `levels`（如 `["low", "medium", "high"]`，按模型自身的叫法）；`style = "budget"` 接受 `budgets`，即 token 数（不适用于 `openai:` 模型，也不适用于 OpenAI API 端点的模型）。`default` 是对话未作选择时的取值（未设置则为关），`mandatory = true` 则为始终思考的模型去掉"关"选项。网关按各 API 的方式发出请求：Anthropic 使用自适应思考，档位通过 `output_config.effort` 指定（当前 Claude 模型接受 `low`、`medium`、`high`、`xhigh`、`max` 等 `effort` 档位；`budget` 方式仅适用于 Haiku 4.5 及更早的模型，当前模型会拒绝），以摘要形式显示，且不带 temperature；OpenAI 兼容接口使用 `reasoning_effort`；OpenRouter 使用 `reasoning`；Gemini 使用 `thinkingConfig`。在一次回复中，推理内容会随每次工具调用一并回传，这是 Anthropic 和 DeepSeek 的要求；模型返回的推理在 Web 聊天中折叠显示。"关"对 Anthropic 和 OpenAI 兼容端点不发送任何参数，因此默认会思考的模型仍会继续思考：请为这类模型设置 `mandatory = true` 及其最低档位（`low`，或其 API 支持时的 `minimal`/`none`）；无法停止思考的 Gemini 模型（2.5 Pro、3 Pro）同理，其"关"即 `thinkingBudget = 0`。可用 `havn model thinking <id> effort:low,medium,high --default medium`（或 `toggle`、`budget:2048,8192`、`none`）或在模型页面设置，并用 `havn model check <id>` 或页面上的检查按钮测试：它会向模型发送一个很短的问题（使用调用者的凭据，最多 4096 token），并报告模型是带推理回答、不带推理回答还是拒绝了请求；开启 `trust_header` 时，只检查已列出的模型，且按列出的配置检查。Web 聊天的输入框可为单个对话选择模型和思考方式（Agent 所有者或账户管理员也可在对话中使用 `/think`）；对没有 `thinking` 的模型，思考菜单显示为灰色；对话模型不支持的选择会回退到其默认值。生成标题、摘要和整理记忆时会要求模型不思考。

```toml
[[llm.models]]
id = "openrouter:deepseek/deepseek-v4.1-flash-1017"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium" }

[[llm.models]]
id = "anthropic:claude-sonnet-5-5"
thinking = { style = "effort", levels = ["low", "medium", "high"], default = "medium", mandatory = true }
```

聊天中发送的图片（Agent 收件箱中的 PNG、JPEG、GIF、WebP 或 HEIC）会根据当前轮次模型的 `vision` 设置展示给模型。超过 3.75 MB 或单边超过 8000 像素的图片，以及 HEIC 照片，会以网关在收到时生成的副本展示：单边最多 2048 像素，按照片方向旋转，sRGB，JPEG 格式（透明图片则为 PNG），与原图一起保存为 `.<file>.shown`。原图保留在收件箱中供 Agent 的工具使用。无法生成副本时（文件损坏、超过 6700 万像素、非 HEVC 编码的 HEIC、AVIF），模型会收到一行说明图片未展示。`vision = true` 时始终展示，`vision = false` 时从不展示：模型会收到一行说明它看不到该图片，Agent 会如实告知用户。未设置时则会尝试展示。当提供方直接拒绝包含图片的请求（4xx，但不包括认证、付费或限流类拒绝）时，请求会以说明文字替代每张图片再发送一次；若仍被拒绝，Agent 收到第一次的拒绝结果。若第二次请求成功，且拒绝信息表明该模型不接受图片（如 OpenRouter 返回 404 "No endpoints found that support image input"，或 OpenAI 返回 "image_url is only supported by certain models"），则此后该模型直接收到说明文字，直到其条目变更或网关重启，网关还会记录一条警告，建议设置 `vision = false`。其他原因的拒绝（图片损坏、上下文过长）不会被记住。可用 `havn model add <id> --vision` 或 `--no-vision`，或在模型页面设置。

聊天中发送的视频（MP4、MOV、WebM 或 MPEG，按扩展名、否则按文件开头的字节判断）在当前轮次的模型接受视频时，会随消息一起发给它：`video = true` 时始终发送，`video = false` 时从不发送；未设置时，按 OpenRouter 对该模型的列示判断（其 `input_modalities`，来自 OpenRouter 的模型列表，在某轮首次带有视频时读取，每天一次；`:nitro` 这样的路由变体算作其对应的模型），在 Gemini 自己的 API 上则对 Gemini 模型发送。只有 OpenRouter 和 Gemini 模型会收到视频。视频只随它被发送的那一轮的请求一起发出，因为一轮中的每个请求都会重新携带整个对话；之后的轮次会收到一行说明那里发过一个视频，因此如果视频和关于它的问题分成两条消息发送，问题所在的轮次得到的只是这行说明。不接受视频的模型同样会收到一行说明，其他格式的视频（说明会提示先转换格式）或超出请求容量的视频也是如此。当 Agent 拥有 `watch_video` 工具时，每行说明都会指出可以用它来回答关于该视频的问题。一个请求中的视频合计最多占 `[attachments] video_bytes`（默认 20 MB），视频和图片合计最多 30 MB 的 base64（22.5 MB 的文件），在 Gemini 自己的 API 上为 18 MB（13.5 MB 的文件），因为该 API 每个请求最多接受 20 MB 的内联数据：先读取该轮的视频，再读取图片，从最新的开始，在剩余容量内放入。视频的 token 数（用于预算，以及让聊天适配模型的上下文窗口）按其 MP4、MOV 或 WebM 头部标明的时长计算（取影片头和各轨道头中最长的；每秒 110 个 token，Gemini 的计法约为 92），头部未标明时按其大小计算（其 base64 每 100 字节计 1 个 token，最多 100,000）。该轮的每个请求都会重新读取并编码视频。发送了视频的请求被直接拒绝时，会以说明行替代视频再发送一次；若拒绝信息表明该模型不接受视频（如 OpenRouter 返回 "No endpoints found that support video input"），则此后一小时内该模型直接收到说明行。经由 OpenRouter 向 Gemini 模型发送带视频的请求时，会优先请求 Google AI Studio（不行再回退到其他提供方）：其提示词缓存会接住该轮中重复发送的视频，价格约为十分之一，而实测时 Vertex 完全没有缓存。可用 `havn model add <id> --video` 或 `--no-video`，或在模型页面设置。

聊天中发送的文档（PDF、Word `.docx`、电子表格 `.xlsx`、`.xlsm`、`.xls` 和 `.ods`、演示文稿 `.pptx`、`.pptm` 和 `.ppsx`）会把其文本保存在旁边，即 `<file>.txt`，Agent 会连同消息一起收到它。演示文稿的文本按幻灯片放映顺序逐张给出：每张幻灯片的编号和标题（以及是否隐藏）、其文本框和项目符号、表格和图片描述，然后是演讲者备注；日期、页脚和幻灯片编号会被略去。PDF 的文本逐页读取。其中几乎没有可读文本的页面（除空格外少于 32 个字符：扫描页、图片页，或使用文本读取器无法映射的字体的文本）会被绘制为图片，最多 20 张，单边最多 1600 像素，按页码保存在旁边，即 `.<file>.page-<n>.jpg`；几乎全白的页面（空白背面、分隔页：每 10,000 个像素中有墨迹的少于 5 个）不保存图片，也不计入其中，Agent 收到的说明行会注明这类页面有多少。说明行会列出每张图片的名称，供 Agent 用 `view_image` 查看（模型需具备 `vision`），并说明其中有多少页文本很少：当所有页面都没有文本时，会说明它很可能是扫描件。已读出的文本与其他 PDF 一样保存。页面在另一个转换子进程中绘制（参见“读取网页”），且仅针对含有此类页面的 PDF，使用 [hayro](https://github.com/LaurenzV/hayro)（一个用 Rust 编写的 PDF 渲染器）：每页生成后立即传出，因此在子进程超时之前生成的页面都会保留（10 秒后，或会使图片超过 24 MB 时，它不再开始新的页面），并且只从中取所请求的页面。页面无法绘制时，Agent 会被告知。文本无法读取的 PDF 从第一页开始绘制。完全无法读取的文档，会告知 Agent 它已加密、已损坏（读取器处理失败），或过大、过慢而无法读取（读取器被某项限制终止）。Agent 自己的文件不会被转换：`file_read` 只读取文本文件。

从没有模型列表的旧版网关升级后首次启动时，Agent 和策略中的模型名会被改写为 `provider:model`，provider 按旧版网关从名称推断的方式确定；若 `config.toml` 中还没有 `[llm] models`，现有 Agent 使用的模型会被加入其中（若存在未指定模型的 Agent，则以旧版网关为其分配的 `anthropic:claude-opus-4-6` 打头）。全新安装或没有 Agent 的升级安装以空列表启动：首次聊天前请用 `havn model add` 添加模型。

无论 Agent 请求多少，每次 LLM 调用的 `max_tokens` 都受 `[llm] max_tokens_ceiling` 限制（默认 128000，即已知模型中最大的输出上限；在 `havn gateway restart` 时生效）。进行中的调用会在其计费的各上限中预留至多这么多输出 token，因此在共享凭据设置了较小上限时，请调低该值，以免某个用户的大 `max_tokens` 占用其他所有人的剩余预算：

```toml
[llm]
max_tokens_ceiling = 16000   # 0 会被拒绝
```

如需将某个提供方的调用发往使用相同 API 的其他端点（内部 LLM 网关，或测试中的 mock），请在 `[llm.base_url]` 下设置其基础 URL。提供方的凭据也会发送到那里，因此凡不在网关主机上的地址都应使用 `https`。只有运维者的配置可以设置它，Agent 和 API 用户不能，且在 `havn gateway restart` 时生效。各键及默认值为 `anthropic`（`https://api.anthropic.com`）、`openai`（`https://api.openai.com/v1`）、`openrouter`（`https://openrouter.ai/api/v1`）和 `gemini`（`https://generativelanguage.googleapis.com/v1beta`）：

```toml
[llm.base_url]
anthropic = "https://llm-gateway.internal.example"
```

本地模型服务（Ollama、llama.cpp 的 server、vLLM、LM Studio）或任何其他 OpenAI / Anthropic API 服务，可在 `[llm.endpoints]` 下以自定义名称添加，其模型随后以该名称作为 provider（如 `ollama:qwen3`，用于 `[[llm.models]]`、`havn model add`、模型页面和 Agent 配置），内置提供方保持不变。`api` 为 `openai`（Chat Completions，地址为 `<base_url>/chat/completions`，发送 `max_tokens`，思考通过 `reasoning_effort` 指定，即按档位或开/关）或 `anthropic`（Messages，地址为 `<base_url>/v1/messages`）；下文的 `claude-cli` 则改为运行 Claude Code。若需要密钥，则存为 `llm:<name>`（`havn credential add llm:ollama <key>`，或在凭据页面列表中选择该端点），且只查找这个名称，不查找不带前缀的名称；调用者没有该密钥时，请求不带密钥发送，但仍计入 Agent 的预算并显示在用量页面。名称以小写字母开头，后跟最多 31 个小写字母、数字、`-` 或 `_`，且不能与内置提供方重名。`base_url` 为 http(s) URL：明文 `http` 只能用于网关主机或你自己的网络，因为提示词、回复和密钥都会以明文传输（对其他主机使用明文 `http` 时网关会记录警告）。端点仅由运维者配置，在 `havn gateway restart` 时生效：在此之前，引用了启动后新增、删除或修改的端点的模型列表不会重新加载（网关会记录原因），模型页面和 `havn model` 也不会保存运行中的网关无法调用、或 config.toml 无法据以启动的配置：

```toml
[llm.endpoints.ollama]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"

[llm.endpoints.lan-vllm]
api = "openai"
base_url = "http://192.168.1.20:8000/v1"

[[llm.models]]
id = "ollama:qwen3:8b"
context_window = 32768          # 与服务启动时的设置一致
```

**将 Claude Code 用作模型。** `api = "claude-cli"` 的端点用 `claude` 命令（Claude Code）作答，所用的是在网关主机上以运行网关的用户身份执行过 `claude /login` 的人的订阅计划（参考 unit 为 root：先 `sudo claude`，再 `/login`）。它使用 `command` 而不是 `base_url`：`PATH` 中的命令名（未设置时为 `claude`）或绝对路径。在 systemd 下，网关的 `PATH` 不包含 Claude Code 安装程序存放它的 `~/.local/bin`，因此请写出该路径（`/root/.local/bin/claude`）；用 npm 安装的还需要该 `PATH` 中有 `node`。Havn 只负责运行该命令：订阅计划是否允许 Agent 在其所有对话中使用它，由登录者依据 [Anthropic 关于 Claude Code 的条款](https://code.claude.com/docs/en/legal-and-compliance) 自行判断。模型是端点名称之后的部分：别名（`sonnet`、`opus`、`haiku`）或模型的完整名称（字母、数字、`.`、`_`、`-`、`[`、`]`）。思考只能按档位设置（`thinking = { style = "effort", levels = ["low", "medium", "high"] }`，档位须是 `claude --effort` 接受的值）；聊天选择的档位以 `--effort` 传入，“关”则不传任何档位，但这不会阻止当前的模型思考。Claude Code 不提供模型的推理过程，因此聊天中和检查（模型页面或 `havn model check`）中都不会显示推理。

每次调用都在网关用户缓存下的一个独立目录中运行 `claude -p`（`~/.cache/havn/claude-runs`，权限 `0700`，调用结束后删除；网关在此期间停止而遗留的目录会在下次调用时删除）：
- 仅作为模型：不使用 Claude Code 自己的工具、MCP 服务器、技能、斜杠命令或记忆，不读取任何目录的 `CLAUDE.md`，也不使用用户或项目的设置（`--setting-sources local`），并以 Agent 的提示词取代 Claude Code 自己的提示词；
- 环境中只有该命令所需的变量（`HOME`、`PATH`、区域设置、代理和 CA 文件、`CLAUDE_CONFIG_DIR`），Agent 的输出上限以 `CLAUDE_CODE_MAX_OUTPUT_TOKENS` 传入，并关闭其自动更新：绝不传入 `HAVN_AGE_KEY`，也不传入 `ANTHROPIC_API_KEY` 或其他密钥，因为它们会取代登录状态；
- 仅限文本：Agent 的工具在系统提示词中描述，此前的对话作为一条消息发送，每一轮都放在以随机单词结尾的标签之间，因此 Agent 读到的网页或工具输出无法冒充单独的一轮；模型写出的调用会作为工具调用返回，由 Agent 像执行其他模型的调用一样执行，在写出过程中不会显示。图片、音频和其他文件不会发送（模型会被告知有内容未显示，也不会为它读取图片），因此 `claude-cli` 模型不会作为转写或视频的可选模型。

网关上最多同时进行 4 次运行，因为它们共享同一个订阅计划的限额，每次运行最长 15 分钟；已给出回答却没有结束的运行会被终止。触及订阅计划限额的运行视为限流，并按命令给出的原话说明；在限额重置之前，不会再为该模型启动该命令的运行（仍会尝试其他模型，因为限额可能只针对某个模型）：若该模型的条目列出了 `fallback`，在此期间由它作答。缺少登录或登录已过期时会如实说明，并给出重新登录的命令；超出模型可接受长度的提示词会作为提示词过长报告，从而缩短聊天。用量与其他模型一样以 token 记录；不要为它设置 `price`，因为订阅计划不按 token 计费；`context_window` 请设为该模型在该订阅计划下的上下文窗口（Claude Code 报告 Max 订阅计划下 Sonnet 5.5 为 1,000,000 个 token）；设得更小只会让聊天更早被缩短。

```toml
[llm.endpoints.claude]
api = "claude-cli"
command = "/root/.local/bin/claude"

[[llm.models]]
id = "claude:sonnet"
context_window = 200000          # 或订阅计划给出的值
thinking = { style = "effort", levels = ["low", "medium", "high"] }
```

<a id="web-search"></a>
### 网页搜索

Agent 可使用由网关代为执行的 `web_search` 工具，因此没有网络出口的 Agent 也能使用，搜索密钥也不会进入沙箱。该工具返回标题、URL、摘要和发布日期，Agent 会被要求以纯链接形式引用 URL。在默认的 `provider = "auto"` 下，每个 Agent 所有者的搜索使用以下各项中第一个其拥有密钥的后端：

1. Brave、Tavily 或 Exa 的密钥，以凭据形式添加为 `search:brave`、`search:tavily` 或 `search:exa`（`havn credential add search:brave <key>`）；
2. 其 OpenRouter LLM 密钥，在列出了 `openrouter:` 模型时，通过 OpenRouter 基于 Exa 的网页搜索（每次约 $0.007，消耗 OpenRouter 额度）。搜索使用 `[search] openrouter_model`；未设置时，若默认模型是 OpenRouter 模型则用默认模型，否则用列表中第一个 OpenRouter 模型；
3. 位于 `searxng_url` 的 SearXNG 实例，无需密钥（需启用其 `json` 格式）。

若某个后端失败（配额用尽、服务中断、密钥被拒），会尝试下一个。一个都没有时不提供该工具；`havn doctor` 和 `GET /search` 会显示所用的后端。每次搜索都会连同查询内容记入审计日志 `web.search`，同一用户的所有 Agent 合计每分钟最多搜索 `per_user_per_minute` 次。策略权限 `can_search_web`（默认开启）可移除该工具。在 `havn gateway restart` 时生效：

```toml
[search]
provider = "auto"            # 或 off、brave、tavily、exa、openrouter、searxng
searxng_url = "http://127.0.0.1:8888"
max_results = 5              # 1 到 10；Agent 可自行指定数量
per_user_per_minute = 20     # 0 表示不限

[search.base_url]            # 可选：brave、tavily、exa
brave = "https://search-proxy.internal.example"
```

<a id="reading-web-pages"></a>
### 读取网页

Agent 还可使用由网关代为执行的 `web_fetch` 工具：Agent 提供 URL 和想了解的内容，网关读取页面并通过一次模型调用基于页面作答，Agent 得到的是答案而非页面本身。没有网络出口的 Agent 也能使用，长页面也只占用 Agent 上下文中答案的篇幅。

- 网关会把 `http` 升级为 `https`，拒绝包含用户名或密码的 URL，并只连接公网地址（在 DNS 解析后及每次重定向时检查，范围与 Agent 防火墙相同，另加网关主机自身的地址）。同一主机内的重定向会被跟随；跳转到其他主机的重定向会返回给 Agent，由它再发起一次调用读取。
- HTML 转换为 Markdown 并将链接改为绝对地址，PDF 转换为文本，Word 文档、电子表格和演示文稿（连同演讲者备注）按与在聊天中发送时相同的方式转换为 Markdown，文本和 JSON 按原样读取；没有文本层的 PDF（扫描件）会被告知是扫描件，因为 `web_fetch` 只读取文本；GBK 等旧字符集会被解码。页面最多读取 10 MB，答案每次覆盖页面的 100,000 个字符；结果会告知 Agent 继续读取的偏移量。转换后的页面按 Agent 缓存 15 分钟。
- 页面在网关二进制的一个子进程中解析，该子进程在异步运行时启动之前创建，没有网络（独立的网络命名空间）、不能获取新权限、地址空间为 1 GB、CPU 时间 20 秒、不能写文件，30 秒后被终止；网关以 root 运行时，子进程以 `nobody` 身份运行。以其他用户运行的网关需要非特权用户命名空间来创建子进程，否则 `web_fetch` 会失败；网关在启动时检查这一点并记录警告。子进程仍可读取其用户有权读取的文件，因此请保持网关文件的私密性。页面 URL 通过 stdin 传给子进程，而不是放在参数中。导致解析器崩溃或卡住的页面只会让该次调用失败。转换后的文本每页最多保留 8 MB，15 分钟缓存最多占用 128 MB。
- 若 Agent 的 `allowed_models` 允许且其所有者拥有该提供方的凭据，答案由 `[fetch] model` 生成，否则使用 Agent 自身的模型，并像 Agent 自身的调用一样计费：计入 Agent 所有者的凭据和 Agent 的 token 预算。整次调用限时 75 秒。
- Agent 只能读取网关看到来自其模型之外的 URL：用户发给它的消息中（WebChat 和渠道）、`web_search` 结果中、以这种方式读取的页面上的链接，或重定向目标，有效期为网关启动后的 24 小时内。模型自身的文本和其他工具的输出（shell 命令、文件、MCP 服务器）都不会新增可读 URL，因此模型无法把 Agent 中的数据塞进它自选的 URL。策略 `network_policy.allowed_domains` 中的域名（一个域名同时匹配其子域名）无需满足上述条件即可读取，路径和查询不限；仅因域名被允许而读取的页面上的链接和重定向不会被记录，因为这类页面可能回显模型放进 URL 的内容。`blocked_domains` 中的域名永远不会被读取。被拒绝的 URL 不会被回显。
- 每次通过策略和速率检查的调用都会连同 URL 记入审计日志 `web.fetch`，同一用户的所有 Agent 合计每分钟最多读取 `per_user_per_minute` 个页面。策略权限 `can_fetch_web`（默认开启）可移除该工具；升级时，对已关闭 `can_search_web` 或 `can_access_network` 的角色和 Agent 覆盖配置，会一并关闭此权限。在 `havn gateway restart` 时生效：

```toml
[fetch]
model = "openrouter:deepseek/deepseek-v4.1-flash-1017"   # 可选，须为 [[llm.models]] 之一
per_user_per_minute = 30     # 0 表示不限
```

允许和屏蔽的域名可在多个层级设置，且只会叠加：Agent 获得所有层级的条目，屏蔽优先于允许。

- 运维者用 `[network] blocked_domains = ["example.com"]` 为所有 Agent 屏蔽域名（重启后生效）。
- 团队管理员在角色策略中设置 `network_policy.allowed_domains` 和 `blocked_domains`，作用于成员的 Agent。属于多个角色的成员会获得所有角色的屏蔽域名。
- 每个用户可为自己的所有 Agent 维护列表（`GET` 和 `PUT /me/domains`，或 Agent 设置页面），每个 Agent 也有自己的列表（`PATCH /agents/{id}/web`，带 `allowed_domains` 和 `blocked_domains`）。二者都不能移除上级设置的条目。

条目为 `example.com`（涵盖其子域名）或 `*.example.com` 这样的域名，使用 ASCII（国际化域名用 punycode），至少包含一个点；每个列表最多 500 条。列表对 `web_fetch` 立即生效：网关在每次调用时解析。若无法读取某用户自己的列表，该用户的 Agent 在恢复之前都无法使用 `web_fetch`。

<a id="time-zones"></a>
### 时区

每一轮对话都会告知 Agent 当前的日期、时间和星期，采用其所有者的时区，因此"今天"、"明天 9 点"和星期几都能正确理解。未设置时区的用户使用网关主机的时区（`TZ`、`/etc/timezone` 或 `/etc/localtime`，否则为 UTC）。用户可在 Agent 设置页面或通过 `PUT /me/timezone`（`{"timezone": "Asia/Shanghai"}`，或 `null` 表示使用主机时区）设置时区；用户说明自己所在位置时，Agent 也可用其 `set_timezone` 工具设置。修改会立即作用于所有者正在运行的 Agent。

所有者策略包含 `can_schedule_cron` 的 Agent 可使用 `schedule` 工具，用户因此可以在聊天中要求提醒和周期任务（"17:00 提醒我给 Anna 打电话"、"每个工作日 9 点总结新闻"）。Agent 可创建、列出、暂停、恢复和删除自己的任务：可在某个时间执行一次（按用户时区的本地时间，或带偏移量），或在若干分钟后执行，或按以文字或 cron 表达式描述的日历计划执行，最短间隔 5 分钟，每个 Agent 最多 20 个活动任务。在渠道会话（Telegram）中创建的任务会将结果发送到该会话，并执行与 Agent 自身消息相同的白名单检查；在 Dashboard 聊天中创建的任务会显示在其已打开的标签页中。若某次运行失败，其所在会话（或 Dashboard 聊天）每天（UTC）会收到一次通知。任务只在用户的轮次中变更，不会在定时运行或心跳中变更；在渠道会话中，Agent 只列出和修改该会话的任务。已运行的一次性任务显示为已完成，不能恢复；已完成的一次性任务 7 天后删除。每次变更都记入审计日志 `agent.schedule`，Agent 设置页面会列出各任务及其下次和上次运行时间，可立即运行、暂停或删除。**立即运行**（`POST /agents/{id}/cron/{job_id}/run`，审计为 `cron.run_now`）会立刻运行任务，无论是否暂停，且跳过其唤醒检查：周期任务保持原计划，尚未运行的一次性任务就此完成（立即运行过的提醒不会在原定时间再次运行）。其结果的去向与定时运行相同。需要 Agent 正在运行、所有者策略允许 `can_schedule_cron`，且该任务没有仍在进行的运行（15 分钟内未产生结果的运行不再计入）。每次运行的输出文件以其时间和运行 id 命名。

Cron 任务（`POST /agents/{id}/cron`）也可以按某个时区的日历时间运行，使用五段式 cron 表达式或文字描述：`{"cron": "0 8 * * 1-5"}`，或 `{"every": "daily 08:00"}`（还有 `weekdays`、`weekends`、`weekly mon 10:00`、`monthly 1 09:00`、`hourly :15`）。时区为给定的 `timezone`，否则为任务创建时所有者的时区；任务会一直保留该时区。夏令时切换前后时间保持为本地时间：被切换跳过的时间会在切换后立即运行，被重复的时间只运行一次。网关停机期间到期的任务会在恢复后运行一次；此前错过的其他运行会被跳过。Agent 的 `set_timezone` 调用会记入审计日志 `user.timezone.updated`，每个用户每分钟最多 3 次；子 Agent 和跨 Agent 查询不提供该工具。

配置修改会实时生效：`allowed_origins`、`[llm] default_model`、`[[llm.models]]` 和 `[channels]` 就地应用，其他修改（`listen`、`db_path`、各种路径、`[[bindings]]` 等）会记录为需要 `havn gateway restart` 才能生效——网关从不自行重启。在 `[channels]` 中，谁可以联系机器人（`dm_policy`、`allow_from`、`group_policy`、`allow_groups`、`admins`、`bot_username`）对下一条消息生效；新增或移除账户，或修改其 `adapter_token_ref`，会记录为需要重启，因为适配器的会话是凭其令牌接入的（已修改账户的策略仍会立即生效）。`[workspace] browse`、`[tasks] enabled`、`[channel_texts]`、`[transcription]`、`[video]` 和 `[attachments]` 也会就地应用。每个 Agent 的资源限制来自 Agent 的角色策略，而不是全局配置块。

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

- 运维者创建团队（`havn team add --name <name> --admin <user-id>`；使用账号时也可以在 Dashboard 上创建）。团队角色定义每个成员的 Agent 能做什么。
- 团队管理员可以为其团队的角色设置任何策略，但 `can_run_wake_checks` 除外，它只能由运维者开启。请谨慎任命。
- 每个 Agent 的策略覆盖只能收窄成员的角色策略。

Cron 任务可以带有 `wake_check` 脚本。它以专用的 `havn-wakecheck` 用户（由 `install.sh` 创建；网关须以 root 运行才能切换到该用户）在主机上运行，环境变量精简到最少。没有该用户时会跳过脚本，任务总是被唤醒。由于它在主机上运行，需要权限 `can_run_wake_checks`：对[运维者](#accounts)自己的 Agent（单用户网关上就是你的）默认开启，除非该 Agent 的策略将其关闭；对其他人默认关闭，直到运维者在某个角色中开启它（`havn role set-policy`）。只应为可以把主机托付给他们的人开启，其中也包括该团队的管理员，因为由他们决定谁拥有这个角色。创建任务时以及每次运行脚本前都会检查该权限；没有权限时，任务按没有脚本的方式运行。

<a id="browsing-an-agents-workspace"></a>
### 浏览 Agent 的工作区

Agent 的所有者可以在 Dashboard（Agent 的 **workspace** 页面）中浏览其工作区中的文件：目录、就地显示的文本和图片，以及可下载的任意文件。该功能只读，且默认关闭，需网关允许：

```toml
[workspace]
browse = true   # 默认 false
```

Dashboard 的 **settings** 页面可开启或关闭它并写入 config.toml（开启 `trust_header` 时只能通过文件修改）；修改立即生效。开启时，每个 Agent 都有该页面，除非其所有者在 Agent 设置页面关闭（`PUT /agents/{id}/workspace/access`）；关闭时，所有 Agent 都没有该页面，Agent 的设置也无法开启它。只有所有者可以浏览，且不能从其他站点的页面访问。工作区中的链接会列出其指向但从不跟随；Agent 的数据库和 `.havn` 从不列出或发送（按名称判断：Agent 复制到别处的副本会像普通文件一样显示，因为 Agent 本来就能读取它们）；超过 50 MB 的文件不会发送；图片就地显示，其他内容均作为下载发送。变更记入审计日志 `workspace.browse.changed` 和 `agent.workspace_browse.changed`。

<a id="tasks"></a>
### 任务

大家可以在 Dashboard 的**任务**页面把事情交给同一团队的人，对方回复之前，网关会一直提醒（issue #465）。默认关闭，运维者在**设置**页面或 config.toml 中开启，立即生效：

```toml
[tasks]
enabled = true   # 默认 false
```

- **交给谁**：和自己在同一个团队里的人，与“询问其他人”相同；其他人就像不存在。一件事交给几个人，就是每人一条，状态和提醒各算各的。自己的列表不需要别人。
- **发出去的就是写的人发的**，署 TA 的名；发出后不能修改，只能撤回再发。
- **Agent** 在所有者自己的聊天里（群聊、Agent 之间的对话和别人的对话里没有）有 `todo` 工具：按名字给所有者能交代的人起草任务，按记录列出所有者的任务，以及标记交给所有者的任务。草稿不会发出：所有者在那个聊天里看到它和“发出”“不发”两个按钮，任务页上也有，别人都看不到。Agent 只有指明是哪一份草稿时才会替换它；一周内没发出的草稿会被删除。写了一天以上或已过截止时间的草稿，按“发出”时会再问一次。发出的就是所有者确认过的内容，署所有者的名，并标明由 Agent 起草。记到所有者自己列表的直接加上，未完成的最多 50 条。在和所有者的聊天里只标状态（收到，在做 / 完成）时直接生效，记录里写明是 Agent 代标的；带文字的回复、要写原因的“卡住”，以及在别处（心跳、定时任务）做的标记，都要所有者先发出。时间按各人的时区显示。
- **接收人**回复“收到，在做”“完成”或“卡住”（卡住要写原因），可以在页面上，也可以用聊天软件里提醒消息的按钮（或 `/task done <id>` 等命令，从关联到其主 Agent 的聊天发出）。接收人不能删除任务。
- **提醒**发到接收人关联到主 Agent 的聊天软件，由网关计时，不调用模型：最短每 5 分钟一次，次数上限可设为 1 到 20 次（默认 8 次），一有回复就停。到上限时告诉派出的人“提醒了几次没有回应”；如果这一轮一次都没送到聊天软件，就写“未送达”。“送达”的意思是在线的适配器接住了，不代表对方读了。对“收到，在做”的任务再提醒一轮，状态不变：提醒一次，然后等截止时间。到截止时间还是“收到，在做”或没回复的，届时再提醒一次，并通知派出的人。
- **派出的人**可以撤回、重新打开卡住或完成的任务，或从头再提醒一轮。
- **按名单联系**：运维者可以在**账号**页面（`PUT /people/{id}/reach`）设置某人“只有名单上的人能联系”，网关主机上的任何人也可以用 `havn user reach ada --only bob,cyd` 设置（`--off` 取消，名单保留；`trust_header` 下也可用）。这时只有名单上的人能通过 Agent 问 TA、给 TA 派任务或发通知；对同团队的其他人来说，TA 就像不存在。TA 联系别人不受影响，TA 问出去的问题，答案照常回来。设置立即生效，也包括之前问 TA、派给 TA、还没结束的事：还没发出的答复不会再送到（还在准备的以“没有答复”结束；等 TA 决定的，在 TA 处理时结束），提醒会停止，记录里写明。名单改动后，因名单而停下的事会重新检查：能联系的继续提醒，仍不能的再次停止。审计日志记 `user.reach_list.updated`，包括名单上有谁。
- **通知**（issue #468）是单向的：以发出人的名义告诉同团队的人一件事，比如计划有变，可以在页面上写，也可以由 Agent 起草、像任务一样确认后发出。通知一发出就送到对方关联到主 Agent 的聊天软件，只送一次，带一个「收到」按钮；没有截止时间，不提醒，只送到人：对方的 Agent 只看得到来了一条通知和是否已收到，看不到原文；它替对方拟的「收到」要本人发出。发出后不能撤回或删除。记录里有谁发的、什么时候、发给谁、原文、是否由 Agent 起草、每人是否送达，以及谁在什么时候按了「收到」；审计日志记 `notice.drafted`、`notice.sent` 和 `notice.received`。
- **记录**（发出、每次提醒及是否送达、每次回复和变化，谁、什么时候）双方看到的是同一份，别人看不到；审计日志只记发生了什么（`task.sent`、`task.answered` 等），不记内容。关闭满一年的任务会被删除。
- 离职的人、或双方不再同在一个团队时，不再提醒，记录里会写明。关闭后页面隐藏、不再提醒，任务保留；重新开启时，关闭期间到期的提醒各发一次，不会一起补发。重启时，停机期间到期的提醒最多补发一次。

<a id="accounts"></a>
### 账号

默认关闭。开启后，所有人都在同一个地址用用户名和密码登录 Dashboard：每个人只看得到自己的 Agent 及其聊天、记忆、技能和设置，看不到别人的。已有单点登录的公司请改用[单点登录](#multi-user-mode-behind-an-sso-proxy)：离职者的公司账号停用后即失去访问权限，双重验证也由该系统负责。一个网关只使用其中一种：两者同时开启时它不会启动。

```sh
havn login on ada                    # 在网关的主机上；或在 Dashboard 的设置页面
havn user invite bob                 # 或在它的“账号”页面
```

两条命令都会打印一个链接，只能用一次，24 小时内有效，对方通过它自己设置密码（至少 12 个字符）。没有人可以自行注册，也没有人能看到或设置别人的密码。忘记密码的人可以再要一个链接：在**账号**页面生成，或运行 `havn login link bob`；运维者自己进不去时也用这个办法。`havn login off` 会关闭登录，让所有人退出登录，并保留账号。以上操作都立即生效，无需重启。

**谁能做什么。** 网关的第一个用户，也就是原有 Agent 的所有者，是它的*运维者*：他们可以在 Dashboard 上更改属于整个网关的内容（模型、媒体、提供给每个 Agent 的技能和技能规则、记忆沉淀的默认值、保护密钥、浏览工作区、机器人的策略），创建团队，并添加账号。`havn user operator bob` 可以再指定一位运维者，加上 `--remove` 则收回。其他人的权限与[使用 `trust_header`](#multi-user-mode-behind-an-sso-proxy) 时的成员相同：受其角色策略约束，Agent 的设置只能收窄它；属于网关的页面只能查看。本文中凡是说启用 `trust_header` 时只能在 config.toml 中更改的内容，Dashboard 也会拒绝运维者以外的所有人更改。任何人都不能读取别人的聊天、记忆、文件或密钥，Dashboard 也不为运维者提供这样的途径；但能给别人生成链接的人自己也能使用该链接，因此运维者必须是值得信任的人。链接被使用会留下痕迹：本人原来的密码会失效，审计日志中也有记录。把大家加入[团队](#policy)，就能让他们共用凭据并遵守同一套策略；团队管理员按登录用的用户名添加他们。

**有人离开时**，在“账号”页面或用 `havn user disable bob` 停用其账号：对方会立即退出登录，无法再登录，其 Agent 会停止且不再启动，其定时任务和 webhook 在此期间也不会执行任何操作。不会删除任何内容，`havn user enable bob` 可以重新启用；其 Agent 会在下次使用时启动。

**在它前面**仍需要一个带证书的代理，因为密码不能以明文经过网络，办公室的网络也不例外；网关自己拒绝监听回环以外的地址。只转发 `dashboard_listen`：`listen` 是命令行、Agent 和渠道适配器使用的端口，不要求登录，因此任何能在网关主机上使用 shell 的人都可以做任何事。把公开地址加入 config.toml 的 `allowed_origins`，加在 `havn setup` 写好的那一行里（同一个键只能出现一次），并让代理传递 `Host` 请求头：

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

密码以 Argon2id 哈希的形式保存在网关的数据库中。浏览器在 cookie 中持有一个随机令牌（`HttpOnly`、`SameSite=Lax`，经 https 时为 `Secure`），数据库只保存它的哈希；30 天未使用、本人让它退出（**你的账号**页面会列出已登录的浏览器），或本人在另一个浏览器上修改了密码时，它就会退出登录。同一个用户名输错五次密码后，之后每次尝试都要等待，最长 30 秒；本人以前登录过的浏览器除外（由另一个 cookie `havn_browser` 识别），因此一直猜密码的人无法把别人挡在自己的浏览器之外。在这种情况下，新的浏览器可以用链接登录。登录、失败的登录、链接和各项更改都记录在审计日志中（`login.*`、`user.*`），在主机上进行的也会记录，并标注 `on_host`；用不存在的用户名进行的尝试记录在网关的日志中。[备份](#backup-and-restore)包含账号及其密码的哈希，但不包含任何浏览器的登录状态和链接。

<a id="multi-user-mode-behind-an-sso-proxy"></a>
### 在 SSO 代理之后运行多用户模式

网关从一个请求头 `trust_header.header`（默认 `X-User-ID`）读取用户身份，且只接受来自 `allowed_proxies` 对端的连接上的该头。它按以下顺序将该值解析为 havn 用户：

1. 当 `match_user_id` 开启且该值是规范形式（小写、带连字符）的内部用户 id 时：对应该用户。`match_user_id` 对 `X-User-ID` 默认开启，对其他请求头默认关闭。只有在用户无法在身份提供方自行选择名称时，才应为其他请求头开启它，否则用户可能把别人的内部 id 用作自己的名称。
2. 外部 id 与该值相等的用户。匹配是精确且区分大小写的：`Alice@example.com` 和 `alice@example.com` 是不同的身份，因此请严格按代理发出的值配置。外部 id 为可见 ASCII 字符（允许中间有空格），不含逗号，且不能是 UUID。

其他情况一律返回 403；用户不会被自动创建。请求中该头出现多次时会被拒绝。请求头名称不能是 HTTP 已在使用的名称（`Host`、`Cookie`、`Authorization`、`Connection` 等）。

使用代理将发送的值来创建用户：

```sh
havn user add --external-id alice@example.com --display-name "Alice"   # 自动生成内部 id
havn user add 0190a3c4-... --display-name "Bob"                         # 仅内部 id（X-User-ID 部署）
havn user list                                                          # id、名称、外部 id
havn user set-external-id <existing-id> ops@example.com                 # 例如单用户引导时创建的用户
havn user set-external-id <existing-id> --clear
```

将 SSO 代理指向 `dashboard_listen`。其 `/api` 与 `listen` 提供相同的 API，并遵循同样的规则：只从 `allowed_proxies` 对端读取身份头，因此代理与网关在同一主机时，`allowed_proxies = ["127.0.0.1/32"]` 即可覆盖。UI、`/api` 和 `/ws` 都要经过 SSO 代理路由，不要留未认证的路径：代理跳过的路径会把客户端发送的任何请求头原样放行。Web 聊天的 WebSocket 只接受来自页面自身源（其 scheme 和 `Host`）或 `allowed_origins` 中所列源的连接，因此请让代理转发 `Host` 头（oauth2-proxy 默认如此，nginx 需 `proxy_set_header Host $host`），或在其中列出 Dashboard 的公开源。

<a id="oauth2-proxy"></a>
#### oauth2-proxy

oauth2-proxy（当前的 v7 版本）位于 Dashboard 之前，全部部署在同一主机上，oauth2-proxy 之前再放一个终止 TLS 的代理。`--pass-user-headers`（默认开启）使 oauth2-proxy 在转发到上游的每个请求（包括 WebSocket 升级请求）中替换 `X-Forwarded-User` 和 `X-Forwarded-Email`：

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

`X-Forwarded-User` 携带 OIDC 的 `sub` claim。许多提供方（Keycloak、Authentik）在此使用 UUID，而 UUID 不能作为外部 id，因此请以邮箱作为用户标识。若 oauth2-proxy 作为 nginx 的 `auth_request` 端点运行，而不是位于 Dashboard 之前，请使用 `--set-xauthrequest` 启动它，并像下一个示例那样将其 `X-Auth-Request-Email` 响应头复制到转发的请求中。

<a id="nginx-auth_request-with-authelia"></a>
#### nginx `auth_request` 配合 Authelia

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
havn user add --external-id alice --display-name "Alice"   # Authelia 用户名
```

同样的做法也适用于其他任何会把某个请求头替换为已认证用户名的代理。使用 Cloudflare Access 时，设置 `header = "Cf-Access-Authenticated-User-Email"`，并把 `allowed_proxies` 设为 `cloudflared` 发起连接的地址。havn 不校验 `Cf-Access-Jwt-Assertion` 令牌，因此源站必须只能经由 `cloudflared` 访问；此外，Access 的 bypass 策略会转发未经任何认证的请求。

<a id="channel-adapters"></a>
## 渠道适配器

Havn 在 `/api/v1/channel` 提供一套稳定的 HTTP + WebSocket 协议，供外部适配器守护进程接入。适配器运行在 havn 的信任边界之外，负责在聊天平台与 havn 的传输格式之间进行转换。

| 适配器 | 仓库 | 状态 |
|---------|-----------|--------|
| Telegram | [havn-channel-telegram](https://github.com/amplimit/havn-channel-telegram) | 可用 |
| Lark / Feishu | [havn-channel-lark](https://github.com/amplimit/havn-channel-lark) | 可用 |
| Discord | [havn-channel-discord](https://github.com/amplimit/havn-channel-discord) | 可用（需网关 0.2.11 或更高版本） |
| Slack | — | 计划中 |

自 v0.2.13 起，`sudo havn update` 会在更新网关之后更新本机上的适配器，每个适配器各自更新到其最新发布版本（见“升级”）。

Lark / Feishu 适配器通过 Lark 的长连接（无需公网 URL）或 HTTP Webhook（`im.message.receive_v1`）接收 Lark 的事件。它回复私聊，以及群和群中的话题（thread）：在群中提及机器人、回复它的某条消息或发送命令，都算是向它发话，每个话题是一个独立的对话（见“群聊”）。配置方法、群聊所需的权限及其支持的消息类型见其 README。

Discord 适配器会回复私信和服务器频道中的消息：在频道中提及机器人，或回复它的某条消息，会开启一个帖子（thread），即一个独立的对话；可以整个服务器放行，也可以逐个频道放行（见“群聊”）。机器人的配置方法见其 README。

Agent 只能通过 `[[bindings]]` 绑定给它的渠道账号发送消息。若账号设置为 `dm_policy = "allowlist"`（默认值），它只能给 `allow_from` 中的发送者或凭邀请码（见下文）放行的人发消息；若设置为 `dm_policy = "open"`，它可以给机器人在该平台上能触达的任何人发消息，因此 `open` 只应用于本就面向公众的机器人。在 `dm_policy = "allowlist"` 下，只有当某个群可以使用该机器人时（见“群聊”），它才能给这个群发消息；在 `open` 下，则可以发给机器人能触达的任何聊天，包括群。

**放行与连接。** 这是两件不同的事，所有者自己的账号需要的是后者：

- *放行*（`allow_from`、邀请码，或 `open` 账号上的任何人）：机器人会回复该发送者。无论对方是谁，Havn 都把他们视为 Agent 所有者以外的人。
- *连接*（关联到某个 Havn 账号；见“连接聊天账号”）：机器人以该 Havn 用户的身份回复他们；如果他们是 Agent 的所有者，则以所有者身份回复。

如果所有者自己的聊天应用账号只是被放行，那么在那里他会被当作别人：Agent 的 shell、文件和记忆工具需要等待他批准，而他只能在 Web 聊天中批准（见“他人对话中的工具”）；他在那里说的任何话都不会改变 Agent 的记忆；管理命令（`/model` 等）需要列入 `admins`，即便如此，需要等待所有者批准的调用（shell、文件、记忆、MCP）也只能在 Web 聊天中批准；这些聊天也不会与他的其他聊天一起被搜索，也不会列在 Web 聊天中。因此，即使机器人已经会回复你自己的账号，也请在 Agent 的设置页面（**chat apps** > **connect**）连接它：打开显示的链接，或给机器人发送 `/start <code>`（单独发送代码只能连接机器人尚未回复的账号；对已在回复的账号，代码会被转交给 Agent）。账号仍保持原先的放行状态。**chat apps** 区域只列出已连接的账号。`havn access list` 显示通过 `allow_from` 或邀请放行的发送者，已连接的会在旁边标注 `linked="<name>"`（`open` 账号的发送者不会列出）。

在每个对话中，Agent 一次只回复一条消息。在它回复期间发来的消息会排队，在这次回复之后按顺序回复（最多排队 20 条；渠道用户会被告知消息已排队）。回复进行中时，Dashboard 聊天里有一个停止按钮；在渠道对话中，`/stop`（或 `/stop@botname`）可以停止回复：Agent 会结束正在进行的模型调用或工具调用，并终止正在运行的 shell 命令所启动的进程。保留下来的回复是模型已经写出的文本，后跟一个空行和 `(stopped)`；如果模型还没写出任何内容，则只有 `(stopped)`。这包括进行中的模型调用已经写出的内容：网关停止从提供商读取并保留这些内容，该调用的推理过程与回复的其他步骤放在一起（在 Dashboard 聊天中显示），而它已经指定的工具调用不会执行。在聊天应用中，这需要能边写边显示回复的适配器（从 v0.2.15 起，Telegram 和 Discord）：回复以一条消息（“Replying…”）出现，并随着文本到来而编辑（大约每秒一次，在应用限制机器人编辑次数的地方更少，例如 Telegram 群组），下方有一个 **Stop** 按钮，作用与 `/stop` 相同，能使用它的人也相同；完整的回复取代它，按钮随之消失。超过一条消息长度的回复在下一条中继续；模型在工具调用之前写出的文本单独保留为一条消息，回复在其下方继续。如果模型调用的文本当前没有展示给任何人（没有打开标签页的 Dashboard 聊天、适配器不能边写边显示回复的聊天应用，或在 v0.2.15 之前启动的 Agent），则不会被中途截断：它会执行完毕，其文本被丢弃，与 v0.2.13 之前的网关或 Agent 的行为相同。排队的消息会在之后得到回复。

每个用户可以与一个 Agent 进行多个聊天。Dashboard 聊天会在对话旁按最近时间顺序列出这些聊天：“new chat”会开启一个新聊天；聊天可以重命名或删除：删除时会一并删除其中的消息和在其中发送的文件（用户上传到 Agent 收件箱的文件，连同其文本、转写、为显示而生成的副本以及扫描件的页面图片，除非删除时其他聊天的某条消息引用了它们或它们所属的文件，包括 Agent 已收到、尚未记录的消息；以及 Agent 发送的文件；不会通过链接删除任何文件），但不会删除 Agent 保存到记忆中或写入其工作区其他位置的内容。**export** 会把当前屏幕上的聊天导出为 Markdown，或导出为 JSON（包含每条消息及其携带的文件名），导出内容来自屏幕上显示的分支，最多为最新的 500 条消息。在渠道对话中，`/new`（或 `/new@botname`）会开启一个新聊天，之前的聊天会被保留。每个聊天有各自的历史、队列、停止按钮和“approve for this conversation”批准记录；Agent 在某个聊天中安排的任务会在该聊天中报告，结果也保存在该聊天的历史中；在渠道中发送 `/stop` 会停止该发送者任一聊天中正在进行的回复。删除聊天会停止其回复并丢弃其排队的消息；Agent 的记忆由所有聊天共享。`conversation_search` 查找包含查询中任一词语的过去消息，与搜索记忆的方式相同：少于三个字母的拉丁字母单词或数字须是完整的词（“IP”不会匹配“ship”），不带空格书写的一串中文或片假名还会按其中每两个相邻字符查找（“我12月那次出差去了哪里”能找到含“出差”的消息）；包含的词越多、词越少见的越靠前（“the”、“where”或“在”这类词会被略去；查询只由这类词组成时，消息须包含全部词语），也查找标题包含全部词语的聊天：对 Agent 的所有者，范围是他发过消息的所有聊天（Dashboard，以及关联到他的聊天应用账号）；对其他人，仅限其本人的聊天；在群中，仅限该对话的聊天（若帖子是独立对话，则为该帖子自己的聊天），所有者也是如此。Agent 保存的每条事实要么是私有的，要么是公开的。关于其所有者的私有事实（他是谁、喜欢什么、在做什么）会出现在所有者在任何渠道上的每个私聊中，但绝不会出现在群聊中；在其他地方，Agent 只能通过 `memory_search` 获取它们，而该工具需要等待所有者审核，除非所有者已允许（见“他人对话中的工具”）。公开事实是任何能与机器人对话的人都可以知道的信息（名字、称呼方式、语言、公开的工作），它们会出现在每个聊天的提示词中，包括他人的聊天和群聊，`SOUL.md` 也是如此——即 Agent 设置页面在“bootstrap files”下编辑的文件（定时任务和 Webhook 只有 `SOUL.md`）：最多 100 条，最近使用的排在前面，每条截断为 2,000 个字符，在 4,000 个字符的总量内能放多少放多少（放不下的一条会被略过，后面的仍然会给出），且它们不会过期。Agent 保存的一切都是私有的。在所有者自己的私聊中，Agent 可以建议将某条事实设为公开（`suggest_public`）；只有所有者能在 Dashboard 上把事实设为公开：在保存该事实的那条回复下方，或在记忆页面（可按私有、建议公开和公开筛选）。Agent 只是重复一遍的事实保持原有可见性；Agent 对公开事实的修改会使其退回私有、建议公开的状态，直到所有者批准新文本；Agent 遗忘的事实不再显示。所有者无论朝哪个方向切换，都会以 `memory.visibility` 记入审计日志；而在事实公开期间别人读到的内容无法收回。以上规则针对的是 Agent 的记忆工具：它的文件工具和 shell 命令可以修改它自己的文件（包括 `SOUL.md`），并且除非 Agent 在启用 Landlock 的命名空间 spawner 下运行，还能修改其数据库（数据库位于工作区之外，Landlock 使工具无法访问它），因此在包含不可信内容的聊天中，文件和 shell 访问权限才是真正的边界。重新设为私有的事实，其完整的生命周期从那时起重新计算。`USER.md` 已不再读取：升级时，非空的 `USER.md` 会变成一条公开的 `identity` 事实（键为 `USER.md`），文件被重命名为 `USER.md.bak`（该名称已被占用时为 `USER.md.bak.1` 等）；如果读取或保存失败（会记录日志），则不会再次尝试，文件保持为 `USER.md` 且不被读取；Agent 的文件工具在任何聊天中仍可读取该文件，因此如果其中的内容不应留在工作区，请删除它。所有者在已关联的聊天应用账号上（群聊之外）发送的消息，会像 Dashboard 中的消息一样被记住。聊天功能出现之前的历史记录，成为了各个对话的第一个聊天。

在 Dashboard 聊天中，可以编辑消息，也可以重新生成回复。两者都会开启一个分支：该点之后的消息仍保存在它们自己的分支上，消息下方的 `‹ 2/3 ›` 用于在不同版本之间切换，Agent 只能看到屏幕上显示的分支。在渠道对话中，`/retry`（或 `/retry@botname`）会重新回复最后一条消息。分支不会撤销工具已经做过的事：已发送的消息和已保存的记忆都会保留。对于文件，则会询问所有者。

在 Dashboard 聊天中编辑消息或重新生成回复时，如果被替换的回复改动过工作区中的文件（无论用的是哪个工具），页面会列出这些文件，由所有者选择全部或部分恢复，或者保留。只被这些回复改动过的文件默认勾选。以下文件默认不勾选，因为无法判断是谁改动的：此后或在其中两个回复之间又被改动过的文件；在有其他工作同时进行时被改动的文件（另一个使用了工具的轮次、整理器、正在等待的审批）；`SOUL.md`、`HEARTBEAT.md` 和 `skills/` 中的文件，因为 Dashboard 也会写入它们；以及修改时间早于回复的文件，它可能是从不受跟踪的文件夹移到这里的，或是带着旧日期解压出来的。如果某个文件是唯一还保留着另一个不恢复的文件的内容、或并非由这些回复写入的内容的文件，它也不会默认勾选，例如你修改过的草稿被后来的回复改了名。若其中一些回复早于所保留的记录，页面会说明，且不勾选任何文件。所选文件要么全部恢复，要么都不恢复：只要有一个在列出之后被改动过，或无法写入，就什么都不恢复，页面会重新询问。恢复了什么会记录在聊天中，30 天内可以在那里撤销。为此，运行时会在使用了可能写入的工具的轮次前后，把工作区文件最后一次见到的内容保存在 Agent 的数据库中，Agent 的工具无法触及：单个文件最大 5 MB，合计（压缩后）100 MB；它们此前的内容再占同样的额度，最旧的先被遗忘。超出限制的文件会被列出，但无法恢复。不跟踪的有：超过 20,000 个文件的工作区；链接；名称不是 UTF-8 的文件；文件夹的权限，以及空文件夹；`.git`、`.havn`、`.cache`、`node_modules`、`venv`、`.venv`、`__pycache__` 和带有 `CACHEDIR.TAG` 标记的文件夹；Agent 的 inbox、`.archive/` 和 `.curator/`；工作区之外的文件；命令留在后台的进程在其回复之后所做的事（除非那时有另一个轮次在运行）；以及聊天应用中的 `/retry` 和 `/undo`，它们会保留文件。回复改动了什么会保留 30 天。在此之前，已删除文件（例如 `.env`）的内容仍在 Agent 的数据库中，即使其聊天已被删除；在数据库文件尚未覆盖的部分中也是如此；在备份中则与备份保留得一样久。

<a id="chat-titles"></a>
### 聊天标题

每个新聊天由模型根据其第一条消息命名，命名过程与 Agent 回复同时进行（渠道中也是如此）；在此之前，或者命名失败时，聊天以其第一条消息的开头命名；手动重命名过的聊天保留其名称。写标题的模型是 config.toml 中的 `[llm] title_model`，可以在 Dashboard 的模型页面设置，或用 `havn model title <provider:model>` 设置（小而便宜的模型就够用）；未设置时，由各 Agent 自己的模型来写。角色的策略可以指定另一个模型（`"chat_titles": {"model": "..."}`），或关闭标题功能（`"chat_titles": {"enabled": false}`；在多用户模式下，Agent 无法重新开启它；拥有多个角色的用户，只要其中任一角色开启即可使用），Agent 的设置页面也可以为该 Agent 关闭此功能。只包含文件的消息，以文件名作为其聊天的标题。更改在 Agent 下次启动时生效；如果期间标题模型被移除，则改用 Agent 自己的模型。

<a id="tools-in-other-peoples-conversations"></a>
### 他人对话中的工具

Agent 的记忆、工作区和机器都属于其所有者。在与其他人的对话中（所有者在聊天应用账号上放行的人，或 `open` 账号上的任何人），近期事件不会放入提示词，而能触及这些内容的工具需要等待所有者：

| 工具 | 何时询问所有者 |
|---|---|
| `shell`、`process`、`file_write`、`file_edit`、`view_image`、`transcribe`、`watch_video`、`generate_image`、`skill_manage`、`send_file`、`set_timezone`、MCP 工具 | 调用运行**之前**，展示其完整输入 |
| `memory_search`、`file_read`、`file_find`、`file_search` | 运行**之后**，展示它返回的全部内容（与模型将得到的内容完全一致；总计超过 4000 个字符时，其余部分在两边都会被略去，且两边都会被告知） |

对方会被告知 Agent 正在征询其所有者。所有者会在 Web 聊天中看到是谁提出的请求、对方写了什么以及具体的调用；如果所有者关联了该聊天应用的账号，还会在他与同一机器人的私聊中看到，并可在那里作答：

- **allow once** / **use**：仅此一次，执行该调用，或让模型得到它返回的内容；读取类工具、`transcribe`、`watch_video` 或子 Agent 返回的内容不会保存在回复的步骤中，因此那里之后的轮次不会拥有这些内容；
- **always allow there**：对读取类工具，此后在该对话中直接回答，不再询问；对执行或修改类工具，只有完全相同的那个调用如此（在群中总是允许 `shell` 会让群里的任何人都能运行任何命令）；
- **deny**，或 10 分钟内未作答：模型会被告知不允许，且不得透露它本会得到什么；该回复中对该工具的后续调用会被直接拒绝，不再询问。

所有者可以补充哪些内容不能说（在 Web 聊天的输入框中，或在自己的聊天中发送 `/approve <id> not my address`），模型会与结果一起收到这条说明；若选择 always allow，它会作为规则保留，在那里之后的每一轮都提供给模型（在群中所有者自己的轮次里，只随结果一起提供）。Agent 的设置页面（“tools in other people's conversations”）列出了所有总是允许的项及其规则，可编辑或撤销。所有者还可以在那里允许某个读取类工具（`memory_search`、`file_read`、`file_find`、`file_search`）在与该 Agent 的所有对话中使用，并附上哪些内容不能说的规则：此后它在所有对话中都无需询问即可回答，因此在所有地方允许 `file_read`，就意味着任何能触达该 Agent 的人都能在所有者不过目的情况下读取它的文件。对话自身针对该工具的条目保留其规则；当该规则未涉及某方面时，则提供适用于所有对话的规则。该条目与其他条目一样可以列出、编辑和撤销，并以 `agent.tool_access.allowed` 记入审计日志。执行或修改类工具永远不能在所有地方允许。只有所有者能作决定，对话中的其他人永远不能；每个对话同一时间只有一个问题在等待，一个回复中的多个调用会依次询问。规则中的 `ask`（见“策略”）仍会对每个此类调用进行询问，无论是否总是允许。审计日志记录的是曾经询问过以及所作的决定，而不是调用本身、其返回内容或附加说明。在他人对话中创建的定时任务没有可询问的人，这些工具在那里会被拒绝；所有者在群聊之外的轮次、心跳、所有者的定时任务，以及所有者的其他 Agent 来问的问题（见“子 Agent 与询问其他 Agent”），照常使用这些工具（所有者在群中的轮次，见“群聊”下的“谁是谁”）。

<a id="language"></a>
### 语言

Agent 的设置页面可以设置 Havn 为它编写内容所用的语言：English（默认）或中文（`config.language`，取值 `"en"` 或 `"zh"`），由 Agent 的所有者设置。Agent 所写的内容在其下次启动时改变；网关自己回复的内容（它处理的命令、批准通知、失败提示）立即改变。涵盖范围包括：Havn 添加的系统提示词部分（平台描述、对话的对象和场合、已保存的事实、近期事件、摘要、时间、主动保存）、聊天命令的回复（`/help`、`/status`、`/whoami`、`/model`、`/think`、`/new`、`/compact`、`/undo`、`/usage`、`/approve` 等）、批准和排队通知、失败提示（回复失败、消息或文件未送达 Agent、定时任务失败）、提供给它的技能的标题，以及记忆工具的拒绝信息。工具名称和描述保持英文，因为模型对英文的遵循效果最好；所有者的 `SOUL.md` 和记忆保持其原本书写的语言；发送者配对之前收到的文本在 `channel_texts` 中按账号设置。无论哪种设置，Agent 都会用对方的语言回答。在中文中，Agent 的 owner 称为“所有者”。

<a id="subagents-and-asking-other-agents"></a>
### 子 Agent 与询问其他 Agent

Agent 可以把任务交给子 Agent（`subagent_spawn`）：子 Agent 以同一个 Agent 的身份运行，在一个回复中请求的多个子 Agent 会同时运行。对于每个子 Agent，Agent 会在其策略允许的模型（`allowed_models`）中选择一个模型，选择其思考程度（与 `/think` 的取值方式相同，在该模型支持的范围内；默认情况下，如果使用聊天的模型则沿用聊天的选择，否则使用模型自身的默认值），以及它能否看到目前为止的对话（`context: fork`，即最近 10 条消息，为默认值），还是只带着任务从零开始（`isolated`）。子 Agent 显示在启动它的那条回复的步骤中，附带它运行时使用的模型和思考设置以及它自己的步骤，而不会作为单独的聊天出现。子 Agent 可以使用 Agent 的工具，但不包括 `subagent_spawn`、`agent_query`、`set_timezone` 和 `schedule`（以及 `context_toolsets.subagent.disabled` 中列出的名称），每个子 Agent 最多运行 `tool_rounds.subagent` 轮；一个 Agent 中最多同时运行 8 个子 Agent。如果子 Agent 的模型不可用，它会自行回退，而不会使用回复的模型。

Agent 还可以按名字去问所有者的另一个 Agent（`agent_query`）：“问问 test1 关于供应商查到了什么”。被问的 Agent 没在运行时会被启动，以一条消息的形式收到问题，用自己的记忆、文件、工具和模型作答；发问方的一个聊天与它只有一个对话，所以第二个问题会接着第一个问。被问的 Agent 可以再往下问，最多经过四个 Agent，且从不去问一个正在等待的 Agent。一个答复最多等大约九分钟；超时后被问的 Agent 继续做已经开始的事，下次被问时再答，还没来得及处理的问题会被撤回。停止发问的那个回复，也会停止被问的 Agent。问了什么、答了什么，显示在发问回复的步骤里，也以只读方式显示在被问 Agent 的聊天里。

被问的 Agent 像为所有者做事一样去做，规则要求的审批照样需要：审批出现在它自己在 Dashboard 中的聊天里；审批等了 20 秒仍无人处理时，发问方会说明正在等所有者审批。不过，另一个 Agent 的话不是所有者的话。它们不会改动被问 Agent 的记忆，不会让它搜索所有者的聊天，也不能借此设定任务、更改设置或技能；文件工具不会替它们写那些决定 Agent 行为的文件（`SOUL.md`、`HEARTBEAT.md`、`USER.md`、`skills/`、`.havn/`）；不发送文件，命令留下的进程会被结束。问题或答复中的 URL，只有写下它的一方有权读取时，另一个 Agent 才能读取。这样，一个 Agent 被人诱导的内容不会延续到另一个 Agent 里；但这不是一道墙。`shell` 可以写工作区里的任何文件，命令也可以脱离会话在后台继续运行（`setsid`），所以在要紧的地方，让它等待审批，对这类请求关闭它（`context_toolsets` 中的 `agent_query`，对它启动的子 Agent 同样有效），或者干脆不让这个 Agent 参与。

只有所有者自己的轮次、心跳和所有者的定时任务会去问其他 Agent：别人的对话、群聊或 webhook 调用都不会。

两者都在 Agent 的设置页面（“working with other agents”）中，对应策略中的 `permissions.can_spawn_subagents` 和 `permissions.can_query_other_agents`。在单用户网关上，以及对网关的运维者，两者默认开启，除非 Agent 的策略将其关闭；对其他所有人，两者都遵循所有者的角色，所有者角色关闭的功能 Agent 无法开启。关闭了 `can_query_other_agents` 的 Agent 既不发问也不被问：对会读取别人所写内容的 Agent，或掌握着其他 Agent 不该拿到的东西的 Agent，请关闭它。开启任一功能在 Agent 下次启动时生效；关闭询问其他 Agent 则立即停止。

<a id="asking-other-people"></a>
#### 询问其他人

每个账号都带一个**主 Agent**，同一团队的人通过各自的主 Agent 互相联系（issue #463）：“问小李要 11 月的数据”。其他人都不能问，团队外的人会被当作不存在；在此之前就有 Agent 的账号，通过其最早的 Agent 联系，所有者可以在 Agent 设置页面另指定一个。

小李的主 Agent 在这次请求专属的对话中，根据自己的记忆和文件准备答复。它会被告知是谁在问、对方不是它的所有者；它不搜索小李的聊天，也不读网页；执行或修改类操作要等小李批准，和任何不属于小李的对话一样；上文对另一个 Agent 的话的限制同样适用。随后小李在**请求**页面看到谁在问、问什么以及答复，并在关联到该 Agent 的聊天软件中收到通知：把答复原样或修改后发出；发出，并且此后对这个人直接发出；或者不发。发出去的就是输入框里的内容。“直接发出”小李可以在同一页面收回；在那之前，小李的 Agent 在记忆和文件里找到的东西可能在小李没看过的情况下发给那个人，其中也包括从小李的聊天中保存下来的内容和小李发给它的文件。

发问的人如果在两分钟内得到答复，就在同一个回复里拿到；否则答复会以一条消息出现在发问的聊天里，用引用标明是对方的话；定时任务的答复在请求页面。被拒绝时，他们只会知道没有答复，和没能准备出答复时一样。未结束的请求可以在自己的请求页面撤回；同一时间对同一个人最多有五个未结束的请求。一个问题会接着同一聊天中之前问过且*已发出*的内容。是谁在问由网关说明，而不是由 Agent 说。Agent 准备答复花的用量，算在最初发问的人头上，而不是准备答复的一方（见下文）。只有某人自己的轮次会去问人，群聊、别人的或另一个 Agent 的轮次都不会，但准备答复的 Agent 除外，它可以转问别人（见下文）。双方都能看到问了什么、发出了什么，重启后也在；审计日志只记发生了什么，不记内容。运维者在**账号**页面看到每个账号有哪些 Agent、是否在运行、哪个是主 Agent，并通过团队决定谁能问谁：双方的 Agent 都需要 `can_query_other_agents`，此后新建团队的角色默认开启，角色或 Agent 设置可以关闭。发出答复时会再次检查双方是否仍能联系。没在运行的 Agent 会被启动来准备答复，就像收到一条消息一样。

**团队之外**（issue #459）。运维者可以把一个团队设为对所有人开放，在团队页面或用 `havn team open <id>`（`--off` 关闭）：此后所有人都能联系这个团队的人，就像财务或 IT 一样，他们也会答复任何来问的人。**连线**是两个人之间、团队之外的例外：单向或双向，写明原因，默认 30 天，可另行指定，在**账号**页面（`POST /people/lines`）或用 `havn user line add bob cyd --reason "the audit" [--both] [--days 90]`（还有 `list`、`remove`）。删除连线后按团队的规则来；连线到期自动失效，有人离开时，其连线一并失效；到期前三天，运维者会在聊天软件中收到提醒。账号页面为每个人列出 TA 能联系谁、谁能联系 TA，以及原因（团队，或连线及其原因）。设置了“按名单联系”（见上文）的人，仍然只有名单上的人能联系。审计日志记 `team.opened`、`user.line.added` 和 `user.line.removed`。

**主管与团队结构**（issue #459）。团队可以有一位主管，必须是团队里的人，在账号页面（`PUT /teams/{id}/lead`）或用 `havn team lead <id> <name>` 指定（`--none` 表示没有主管）。一个团队的主管如果也在另一个团队里，这个团队就在那个团队之下；所以账号页面直接根据现有的成员关系把团队画成一棵树（`GET /people/tree`），显示每个团队的主管、成员以及是否对所有人开放；主管离开团队或被停用后，就不再是主管。一条有效连线两端的人中，有人加入或离开了团队，这条连线就会在账号页面标为**待复核**，期间照常有效：运维者可以原样保留（`POST /people/lines/{id}/keep`、`havn user line keep <id>`），或者删除。审计日志记 `team.lead_set` 和 `user.line.kept`。

**随答复发送文件**（issue #459）。准备答复时，小李的 Agent 可以用 `send_file` 附上工作区里的文件，最多五个。小李在请求页面和答复一起看到这些文件，可以下载，也可以去掉其中任何一个再发出；带文件的答复总是等小李确认，即使小李对这个人的答复设为直接发出。发出后，每个文件都会复制到发问 Agent 的收件箱，并告诉它放在哪里，发问的人可以在请求页面下载；发件箱已不再保留的文件（30 天后）显示为已失效，不会发出。审计日志记 `person.file_attached`、`person.file_dropped`，以及 `person.answered` 中的文件。

**转问**（issue #459）。准备答复时，小李的 Agent 可以去问小李能问的人，像小李本人一样用 `agent_query`。它要问的内容会等小李决定：原样发出、修改后发出或不发，在请求页面上处理（小李也会在聊天软件中收到通知）：一个 Agent 写给别人的话，要经它的所有者过目才发出。被问的人会看到是谁在问、最终是替谁问（“小李，替 Ada 问”），并像任何被问的人一样决定给什么。每个所有者把问题发出，请求就继续往下转问（Ada 问小李，小李的 Agent 问小陈，小陈的 Agent 问小王，依此类推），但一条链里不重复问同一个人，也不问最初发问的人；正在汇总答复的 Agent 不再问任何人。转问出去的问题会等待答复，最多一天，然后连同谁给了什么、或谁没给以及原因，一起交给小李的 Agent，汇总成小李的答复，并说明每部分出自哪里、还缺什么。包含别人提供的内容、或替更上游的人问的答复，总是等所有者确认，即使所有者对那个人的答复设为直接发出。一个请求无论以何种方式结束，它下面还没结束的转问都会被撤回；网关重启会结束正在准备的答复，以及为它发出的转问。

**谁付钱**（issue #477）。一条链上的模型调用花的用量，包括准备答复、往下转问和汇总答复，每一步都算在最初发问的人头上：计入他发问所用 Agent 的预算（`budget.max_tokens_per_day`），以及他在所用 key 上的个人上限，而不是准备答复的一方。这份预算当天用完后，链上的 Agent 停下来，用已有的内容答复，并写明最初发问人的额度已用完；下面还没结束的转问会被撤回。付给模型服务商的仍然是干活的 Agent 所用的 key（它所有者的或它团队的），那把 key 自己的上限照常生效。只有在网关等着某个 Agent 回答某个请求的那一轮里，它的花费才这样记。用量页上单独列出：发问的人看到自己的请求在别人 Agent 那里花了多少，按请求列出，看不到被转问给了谁（也计入他的总数）；准备答复的人看到自己的 Agent 替别人干的活，不计入自己的用量、额度和 Agent 的 `/usage`；运维者看到所有人的。

<a id="questions-with-buttons"></a>
### 带按钮的问题

Agent 可以用 `ask_choice` 工具让正在对话的人在 2 到 10 个选项中作选择（问题最多 300 个字符，每个选项最多 100 个字符）。消息会列出带编号的选项。在能够显示的地方，单选问题为每个选项提供一个按钮，多选问题则显示为投票：在 Web 聊天中是按钮和复选框，在 Telegram 中是按钮和原生投票，在 Discord 中是按钮和可多选的菜单。在其他地方，对方回复编号即可。点击按钮或投票会发送 `/choose <question> <numbers>`，网关会将其转换为该用户发给 Agent 的下一条消息，发送到提出问题的那个聊天中，格式为 `[Chosen with a button, for "<question>": "<option>"]` 或 `[Chosen in the poll "<question>": "<option>", ...]`。一个问题只能回答一次（以答案送达 Agent 为准），只能在其所属的对话中回答，有效期为 24 小时，每个对话最多有 20 个问题在等待（超出时最早的被移除）；之后再点击会提示已回答或已过期。在聊天应用中，答案会发送到当前正在使用的聊天，它可能比问题所在的聊天更新；答案中会写明对应的问题。问题保存在网关的内存中，因此重启后会丢失。在 Web 聊天中，只要提问的聊天显示在屏幕上，问题就会显示在其中，直到页面重新加载；在未显示的聊天中提出的问题需要通过打字回答。按钮和投票只能由网关产生：Agent 在自己的消息上附加的按钮和投票会被丢弃。

<a id="voice-messages"></a>
### 语音消息

当设置了 `[transcription]` 时，送达 Agent 收件箱的语音消息和音频文件（Ogg/Opus、MP3、M4A、WAV、WebM、FLAC；最大 20 MB），无论来自聊天应用还是在 Web 聊天中上传，都会由网关转写。转写保存在文件旁边（`<file>.txt`），Agent 会连同文件一起收到它，并标注为用户提供的音频的转写；如果没有设置 `[transcription]`，或转写失败，Agent 会收到文件和一行说明未转写的文字。转写永远不会被当作命令：命令必须打字输入。此配置节无需重启即可生效。

设置了 `[transcription]` 时，Agent 还会获得一个由网关代为运行的 `transcribe` 工具：Agent 指定其工作区中的一个音频文件（录音、工具下载的音频，或从视频中截取的音频），得到其转写，标注为机器生成，生成方式和计量方式都与上文相同。网关自己读取该文件，最大 20 MB，必须是不经过任何链接即可到达的普通文件，并按扩展名、否则按文件开头的字节判断其类型。Agent 可以通过这种方式发送自己的任意文件，因此其工作区中的任何内容都可能到达转写提供方；不是音频的文件不会得到有用的结果。使用端点时，MP4 或 WebM 视频按原样发送（OpenAI 的端点会接收两者的声音）；使用模型时遇到视频（WebM 视频也包括在内），以及无论使用哪种方式遇到其他任何视频（`.mov`、`.mkv`、`.avi` 等），Agent 都会被告知先提取声音。音频时长没有单独的限制：一次调用（包括等待时间）超过 80 秒就会被放弃，并告诉 Agent 把音频切成几段；超过 20,000 个字符的转写会被截断，Agent 会被告知。在所有 Agent 之间，除发来的语音消息外，最多同时进行两次调用，同一用户的各 Agent 一次只进行一次；文件在轮到该调用时才读取。同一用户的各 Agent 合计每分钟最多调用 10 次，每次调用都以 `audio.transcribe` 连同路径记入审计日志。策略权限 `can_transcribe`（Agent 设置页面上的 "transcribe audio"）可移除该工具，在多用户模式下角色也可以禁止它。未设置它的策略（包括在它出现之前写的策略）沿用 `can_fetch_web` 的值，而后者默认开启：被禁止读取网页的角色或 Agent，在设置 `can_transcribe` 之前同样被禁止转写。针对 `file_read`（或 `file_*`）的规则也适用于它，在某个上下文中禁用 `file_read` 也会禁用它。在他人的对话中，它在运行前等待所有者，展示路径，且其返回的内容不会保留给那里之后的轮次（见“他人对话中的工具”）；在所有者自己的聊天、定时任务和心跳中，它与 Agent 的其他工具一样运行。未设置 `[transcription]` 时不提供该工具，在该配置节被删除后发起的调用会得到网关不转写音频的说明；在添加该配置节之前启动的 Agent，会在下次启动时获得该工具。

转写的用量计入 Agent 的每日 token 预算，发给它的语音消息也是如此：模型的 token 使用 Agent 所有者的凭据，端点的用量使用运维者的密钥。端点调用在发送前按声音可能的时长预订用量，宁可估长（WAV 按其采样率、声道数和采样大小计算，其他文件按其格式的低码率由文件大小估算，Ogg 和 WebM 按每秒 1.5 KB），每秒声音计 10 个 token，另加每秒 5 个 token 用于文本，预算不足时拒绝调用。之后按端点报告的用量结算（token，或按每秒 10 个 token 计的秒数），否则保持该估算值；已发送但失败或超时的调用也保持估算值，因为端点可能已经完成了处理，只有未能发送的调用不计入。它在用量页面上显示在提供方 `transcription` 和该端点的模型之下。

```toml
[transcription]
kind        = "endpoint"                   # 兼容 OpenAI 的 /audio/transcriptions 接口
base_url    = "https://api.openai.com/v1"  # 默认值；也可以是 Groq、本地 whisper.cpp 服务器等
model       = "gpt-4o-mini-transcribe"     # 默认值
api_key_env = "OPENAI_API_KEY"             # 默认值：存放密钥的环境变量，位于网关的环境中（/etc/havn/havn.env）

# 或者：使用 [[llm.models]] 中一个接受音频的模型来转写，使用 Agent
# 所有者的凭据，并受 Agent 的策略和预算约束
# kind  = "model"
# model = "openrouter:google/gemini-3.8-flash"
```

端点的密钥从环境变量读取，绝不从 config.toml 读取；当该变量未设置或为空时（本地服务器），不发送密钥。使用 `kind = "model"` 时，请选择接受音频的 OpenRouter 或 Gemini 模型（Anthropic 模型不接受音频，OpenAI 自己的 API 只接受 WAV 和 MP3，而 Telegram 语音消息是 Ogg/Opus）；该模型必须已列出并允许该 Agent 使用，其 token 计入 Agent 的预算。对发来的文件的转写耗时超过 90 秒会被放弃；最多同时进行四个转写。

<a id="videos"></a>
### 视频

设置了 `[video]` 时，Agent 会获得一个由网关代为运行的 `watch_video` 工具：Agent 指定其工作区中的一个视频，并就它提一个问题，网关把视频和问题放在一个请求中发给 `[video]` 的模型；该模型被要求依据视频所展示和所说的内容作答，时间以 MM:SS 表示，看不出来时如实说明。Agent 得到的回答标注为机器生成。Agent 自己的模型不必接受视频，因此使用任何模型的 Agent 都可以提问。网关读取文件的方式与 `transcribe` 相同（必须是不经过任何链接即可到达的普通文件，最大 `max_mb`，默认 20 MB，最多 30：发送视频期间，网关会在内存中持有其 base64 约三份，20 MB 的视频约占 80 MB 内存），接受 MP4、MOV、WebM 和 MPEG，按扩展名、否则按文件开头的字节判断；其他视频（`.mkv`、`.avi`、MPEG 传输流等）会被拒绝，并告诉 Agent 先转换格式；音频文件会被拒绝，并告诉它去转写；其他任何文件（图片、内容是 TypeScript 的 `.ts` 文件）则被告知不是视频。Agent 可以用 `start` 和 `end`（秒数、MM:SS 或 HH:MM:SS）指定视频的一部分：网关不剪辑视频，因此发送并计费的是整个视频，只是模型会被要求只看那一部分。一次调用（包括等待时间）超过 80 秒就会被放弃，超过 20,000 个字符的回答会被截断，Agent 会被告知。在所有 Agent 之间一次只运行一个调用，其余的在这 80 秒内排队等候；同一用户的各 Agent 合计每分钟最多调用 10 次。每次读取了文件的调用都以 `video.watch` 记入审计日志，附带路径和所问的片段，但不包括问题本身。模型的 token 计入 Agent 的每日 token 预算，使用 Agent 所有者的凭据：调用在发送前按视频时长预订用量，计法与聊天中发送的视频相同（见模型部分），之后按提供方报告的用量结算；已发送后才被放弃的调用，其输入保持预订，因为提供方可能已经读取了视频。策略权限 `can_watch_video`（Agent 设置页面上的 "watch videos"）可移除该工具，在多用户模式下角色也可以禁止它；未设置它的策略沿用 `can_transcribe` 的值，若后者也未设置，则沿用 `can_fetch_web` 的值。针对 `file_read`（或 `file_*`）的规则也适用于它，在某个上下文中禁用 `file_read` 也会禁用它；在他人的对话中，它在运行前等待所有者，且其返回的内容不会保留给那里之后的轮次，与 `transcribe` 相同。未设置 `[video]` 时不提供该工具；在添加该配置节之前启动的 Agent，会在下次启动时获得该工具。

```toml
[video]
kind   = "model"
model  = "openrouter:google/gemini-3.8-flash"  # [[llm.models]] 中一个接受视频的模型
max_mb = 20                                    # 默认值：发送的视频最大多少 MB，最多 30
```

请选择接受视频的 OpenRouter 或 Gemini 模型：OpenRouter 的模型以 `video_url` data URL 的形式收到视频，Gemini 的模型以内联数据收到，而 Gemini 的 API 每个请求最多接受 20 MB 内联数据（含 base64 编码），因此 `gemini:` 模型最多收到约 15 MB 的视频，更大的会被拒绝（经由 OpenRouter 访问同一模型则可用满 `max_mb`）；其他提供方的模型会被拒绝。超出 1 到 30 范围的 `max_mb` 会被限制在该范围内，并在读取配置时给出警告。该模型必须已列出并允许该 Agent 使用。此配置节无需重启即可生效。

<a id="pictures"></a>
### 图片

设置了 `[images]` 时，Agent 会获得一个由网关代为运行的 `generate_image` 工具：Agent 描述一张图片，还可以指定工作区中的一张图片加以修改（PNG、JPEG 或 WebP，最大 15 MB，读取方式与 `transcribe` 读取文件相同），以及形状和名称；网关让 `[images]` 的模型生成图片，放入工作区的 `images/`，并发送到 Agent 正在回复的对话中（在定时任务中只保存）。Agent 不持有任何密钥，它自己的模型也不必会生成图片。

```toml
[images]
model   = "openrouter:google/gemini-nano-banana-3"  # provider:model
per_day = 20                                        # 默认值：一个 Agent 每天（UTC）生成的图片数
```

提供方可以是 `openrouter`、`openai` 或 `gemini`，使用 Agent 所有者的凭据；也可以是 `api = "openai"` 且提供 `/images/generations` 的 `[llm.endpoints]` 服务器，例如 LocalAI、SGLang 或 vLLM-Omni；要修改图片，它还须支持以 `image[]` 携带图片的 `/images/edits`，并非所有服务器都支持。该模型不回复聊天，因此不必列在 `[[llm.models]]` 中；策略的 `allowed_models` 若列出了模型，则也须列出它。图片按张计价，token 预算难以反映，因此一个 Agent 每天最多生成 `per_day` 张，同一用户的各 Agent 一次只生成一张，用量页面也会单独计数。提供方报告的一张图片所用的 token 计入 Agent 的每日 token 预算和凭据的上限。提供方因内容、请求或凭据而拒绝的，不计为一张图片；因其他原因没有得到的（超过 280 秒、代理放弃等待、应答中没有图片）则计入，因为可能已经产生费用。每张图片都以 `image.generated` 记入审计日志，附带其路径，但不包括描述。策略权限 `can_generate_images`（Agent 设置页面上的 "make pictures"）可移除该工具，在多用户模式下角色也可以禁止它；未设置它的策略沿用 `can_transcribe` 的值，若后者也未设置，则沿用 `can_fetch_web` 的值。针对 `file_read` 的规则适用于它所修改的图片；在他人的对话中，它在运行前等待所有者。图片凭该工具自己的许可发送到对话中，即使那里禁用了 `send_file`；停止回复不会停止正在生成的图片。此配置节无需重启即可生效；在添加它之前启动的 Agent，会在下次启动时获得该工具。

Dashboard 的**媒体**页面显示 `[images]`、`[transcription]` 和 `[video]`，把它们写入 config.toml（文件的其余部分保持不变），可以移除其中一个，也可以用你的凭据各试一次（转写服务则使用网关的密钥）：一张小图片、一秒钟的提示音、两秒钟的红色视频。它不会写入以 `HAVN_` 开头的 `api_key_env`，那些变量属于网关自己。启用 `trust_header` 时它只显示这些配置，且不显示转写服务的地址和变量名，因为它们属于运维者。其背后的接口是 `GET /settings/media`、`PUT /settings/media/{images|transcription|video}` 加上 `{"version": ..., "set": {...} | null}`（审计为 `settings.media.changed`），以及 `POST /settings/media/{...}/check` 加上 `{"version": ...}`。

<a id="chat-commands"></a>
### 聊天命令

只包含命令的消息由网关或 Agent 回复，永远不会到达模型，在渠道对话和 Dashboard 聊天中都是如此（在 Dashboard 中输入 `/` 会列出所有命令）。`/name@botname` 的形式同样有效；未知命令，或带了它不接受的参数的命令，会收到一条简短的回复加以说明。

| 命令 | 作用 |
|---------|------|
| `/new`（`/reset`、`/clear`） | 开启新聊天；之前的聊天会保留 |
| `/stop` | 停止正在生成的回复 |
| `/retry` | 重新回复最后一条消息 |
| `/undo` | 撤回最后一条消息及其回复；它们仍作为一个版本保存 |
| `/status` | 显示 Agent、该聊天的模型和思考设置、聊天标题和长度、等待中的回复 |
| `/model [name\|number\|default]` | 列出 Agent 可用的模型，或为此聊天单独设置模型；`/new` 会恢复为 Agent 的模型 |
| `/think [off\|on\|level\|tokens\|default]` | 显示或设置此聊天模型的思考程度，范围以其 `thinking` 提供的为准 |
| `/agent_model [name\|number\|default]` | 设置 Agent 的模型，与其设置页面的作用相同，适用于所有未单独设置模型的聊天 |
| `/usage [days]` | 按模型统计 Agent 的模型调用次数和 token（默认 30 天） |
| `/approve [always] [id]`、`/deny [id]` | 答复此对话中等待批准的步骤：指定请求 id 的那一个，否则为等待最久的那一个 |
| `/allow <sender>`、`/allow group <id>` | Agent 的所有者在与机器人的已连接私聊中，放行被机器人拒绝的某人或某个群（见[谁能触达机器人](#who-can-reach-a-bot)） |
| `/disconnect` | 在聊天应用中，解除此账号与 Havn 账号的关联（见[连接聊天账号](#connecting-a-chat-account)） |
| `/whoami` | 网关认为你是谁，以及你能否使用管理命令 |
| `/help`（`/commands`） | 列出所有命令 |

`/model`、`/think`、`/agent_model`、`/usage`、`/approve` 和 `/deny` 会消耗 Agent 所有者的凭据或放行某个步骤，因此只有管理员可以使用：在 Dashboard 中是 Agent 的所有者；在渠道中，是已将该聊天账号连接到自己 Havn 账号的 Agent 所有者（见[连接聊天账号](#connecting-a-chat-account)），以及账号 `admins` 中列出的发送者（默认没有）：

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
allow_from = ["tg:123456789", "tg:987654321"]
admins = ["tg:123456789"]
```

在其适配器能显示按钮的聊天应用中（Telegram、Discord），当该聊天中的人有权决定时，提示某个步骤等待批准的消息会带有 **Approve**、**Approve for this chat** 和 **Deny** 按钮：点击会针对该请求发送 `/approve <id>`、`/approve always <id>` 或 `/deny <id>`，效果与手动输入相同，检查也相同；点击其中一个按钮后，机器人会移除消息上的按钮。如果请求在此期间已被决定（在 Web 聊天中，或通过另一次点击），会回复说明它已被决定。不支持按钮的适配器只显示文字，其中说明了如何用命令作答。

知道命令列表的 Telegram 适配器会在连接时将其设置为机器人的命令菜单（`setMyCommands`），这样在 Telegram 中输入 `/` 就会显示这些命令。Discord 适配器会将它们设置为机器人的斜杠命令，对于名称之后需要参数的命令，会带有一个 `text` 选项。

<a id="invite-codes"></a>
### 邀请码

运维者无需把每个团队成员都加入 `allow_from` 再重启网关，而可以为 `allowlist` 账号发放一次性邀请码：

```sh
havn invite create --channel telegram --account acme-bot           # 24 小时后过期
havn invite create --channel telegram --account acme-bot --expires 2h
```

该命令只会打印一次邀请码，例如 `7K3M-QX9P-2HWD-RT4B`。请通过你信任的渠道把它发给对方（你发放邀请码的方式本身就是对对方身份的担保）。对方在私聊中把邀请码发给机器人，或打开 `https://t.me/<bot>?start=<code>`（它会发送 `/start <code>`）；大小写、短横线和空格均不影响。随后网关会把对方的发送者 id 加入该账号的允许列表，将邀请码标记为已使用，记录一条 `channel_access.granted` 审计条目，并回复一条简短的欢迎语。邀请码本身不会传给 Agent。对方之后的消息会像 `allow_from` 中的任何人一样到达 Agent。

- 每个邀请码只能使用一次，只对创建它时指定的渠道和账号有效，并在 `--expires` 之后过期（默认 24h，最长 30d）。havn 只保存其 SHA-256 哈希。
- 错误、已使用、已过期或已撤销的邀请码得到的回复都相同（“That pairing code is not valid or has expired.”），因此发送者无法分辨是哪种情况。每个发送者在每个账号上每 15 分钟有 5 次尝试机会；超出后，任何邀请码（包括有效的）都会得到“Too many tries”的回复，直到这 15 分钟结束。失败的尝试会记录日志。
- 在 `dm_policy = "open"` 的账号上，所有人本来就已被放行，因此邀请码会作为普通消息传给 Agent。
- 邀请码只是放行发送者，并不会把他们连接到 Havn 账号。对于运维者或 Agent 所有者自己的聊天应用账号，请改用 **chat apps** > **connect**（见“连接聊天账号”）；如果账号已被放行，也请同样执行连接。

尚未配对的发送者会收到回复，但其消息永远不会到达 Agent：`/start` 会收到一条要求提供配对码的欢迎语，`/help` 会说明如何配对，其他任何消息则收到“Not paired yet. Send your pairing code, or /help.”。每条消息都会得到回复，但每个发送者每分钟最多 3 条（每个账号同时最多针对 10,000 个发送者），因此陌生人无法让机器人发送更多消息。命令不区分大小写，带不带 `@botname` 均可识别。这些文本可以按账号设置，以便机器人使用其他语言；省略或留空的文本保持默认值，更改无需重启即可生效：

```toml
[channel_texts.telegram.acme-bot]
welcome      = "你好！使用前请先配对：发送你拿到的配对码。"
unpaired     = "还没有配对。请发送配对码，或发送 /help。"
invalid_code = "配对码无效或已过期。"
help         = "这个机器人只回复已配对的人。请发送管理员给你的配对码。"
paired       = "配对成功，现在可以聊天了。"
too_many_tries = "尝试次数太多，请几分钟后再发送配对码。"
```

每条文本最多截取 2000 个字符；对于配置中未声明的账号的文本，网关会发出警告。

Agent 的所有者也可以在其设置页面完成同样的操作（见[谁能触达机器人](#who-can-reach-a-bot)）。运维者使用与 `havn user` 相同的直接操作数据库的命令来管理邀请和已放行的发送者（无需重启网关）：

```sh
havn invite list [--channel telegram] [--account acme-bot]   # 每个邀请的状态；邀请码不会再次显示
havn invite revoke <invite-id>                               # 撤销一个未使用的邀请
havn access list [--channel telegram] [--account acme-bot]   # allow_from 条目和受邀发送者
havn access revoke --channel telegram --account acme-bot tg:123456789
havn access revoke --all --account acme-bot [--channel telegram]   # 该账号的所有受邀发送者
```

`access revoke` 从该发送者的下一条消息起生效，Agent 也无法再给对方发消息。`allow_from` 中的条目只能在配置文件中删除；如果被移除的发送者仍列在那里，`access revoke` 会发出警告。

受邀发送者按账号保存，不受配置编辑的影响。如果某个账号被删除或改为 `open`，其授权不再生效但会保留，当该账号恢复为 `allowlist` 时重新生效。网关会在启动时对此类授权发出警告，`access list` 也会标注它们；可用 `havn access revoke --all` 清除。

<a id="group-chats"></a>
### 群聊

机器人可以在其平台的群中使用（Telegram 的群组和超级群组，不包括广播频道；Discord 服务器的频道及其帖子；Lark 的群及其话题），按账号设置：

```toml
[[channels.telegram.accounts]]
id = "acme-bot"
group_policy = "allowlist"           # "off"（默认）、"allowlist" 或 "open"
allow_groups = ["tg:-1001234567890"] # 配合 "allowlist" 使用
```

- `off`：不使用群消息。向机器人发话的群会被告知机器人暂未在群中启用，该群会作为被拒绝的群列给所有者看，所有者也会在其已连接的私聊中被告知该机器人的群功能已关闭以及在哪里开启（没有按钮，因为此时放行该群不会产生任何效果）。
- `allowlist`：`allow_groups` 中的群，以及 Agent 所有者放行的群（见“谁能触达机器人”），可以使用它。未被放行的群向机器人发话时，会被告知尚未放行，该群会作为被拒绝的群列给所有者看，所有者也会在其已连接的私聊中收到通知，并附带 **Allow the group** 按钮（`/allow group <id>`）。在这类群中未向机器人发话的消息不会被保留。
- `open`：机器人被加入的所有群。当账号为 `open` 时，Agent 可以向它曾被使用过的群发送消息。

被放行的群让其成员可以在该群中使用机器人，且仅限于该群：这并不会让他们获准进行私聊。

**每个群一个对话。** 群中所有人共享一个对话，该对话有自己的聊天（`/new` 会为所有人开启一个新聊天；`/retry` 只在私聊中有效，因为最后一条消息可能是别人发的）。回复会以回复所答消息的形式发到群里。Agent 收到的每条消息都会注明作者：平台显示的名称（加引号）和其发送者 id；如果是 Agent 所有者的已连接账号，还会注明“your owner”。成员写的看起来像这些标签的行会被加上引号。

**服务器与帖子。** 如果某个平台的群属于一个更大的群体（Discord：服务器中的频道），平台会说明这一点，并且可以整个服务器放行：所有者收到的频道被拒通知会提供 **Allow the whole server** 和 **Allow this channel**，`allow_groups` 和 `/allow group` 也都接受这两种 id。只要频道本身或其所在服务器被放行，该频道就可以使用机器人；放行服务器即放行其全部内容，包括之后创建的频道，对其中所有人有效。频道中的帖子是一个独立的对话，有自己的聊天，回复会发到帖子中；对未放行频道的答复会发到频道中，除非该帖子此前已被放行。Agent 只能向它见过、且本身或其服务器可以使用机器人的频道和帖子发送消息；服务器本身不是可以发送消息的目标（网关会拒绝它知道的服务器，适配器会拒绝任何服务器）。Agent 会被告知消息所在的服务器、频道和帖子。

**何时回复。** Agent 会回复向机器人发话的消息：提及它的消息（`@acme_bot`）、回复它的某条消息，或者是命令。其他消息不会被回复。网关会为每个群保留其中最近的 30 条（每条 500 个字符，仅保存在内存中），并在下一条向 Agent 发话的消息中一并提供给它，作为自上次向它发话以来的对话内容。

**Telegram 的隐私模式。** 它默认开启，并在机器人被加入某个群时就为该群固定下来。开启期间，Telegram 在群中只会把以下内容交给机器人：服务消息（成员加入和离开、置顶、新标题）、发给它的命令（`/help@acme_bot`，或者在它是最后一个在群里发言的机器人时的 `/help`）、对它的消息以及对发给它的消息的回复，以及通过它发送的消息：不是回复的提及永远不会到达它。可以通过 BotFather 关闭隐私模式（`/setprivacy`，Disable），然后把机器人从每个群中移除再重新加入，因为只有这样才能让更改对该群生效；已放行的群仍保持放行。作为群管理员的机器人无论如何都能看到所有消息。在适配器能够得知的情况下，它会针对每个群说明机器人能否看到其中的所有消息：依据机器人被加入时的模式、它是否为该群管理员，或者某条只有这类机器人才能收到的消息。如果无法得知，或者网关不知道（例如重启后，直到该群再次发言），群的欢迎语会请成员回复机器人或给它发送命令（如 `/help@acme_bot`），并且只在确知提及能到达机器人时才提到提及的方式。如果确知提及无法到达，放行该群的所有者会被告知如何关闭隐私模式，Agent 的设置页面也会在已放行的群中标注该群（`allow_groups` 中的群除外，它们只以 id 列出）。

**哪些消息能到达机器人。** 适配器可以说明，在群中哪些发给机器人的消息能到达它：提及它的消息、对它某条消息的回复，或者命令。没有读取全部群消息权限的 Lark 机器人，只能收到提及它的消息。此时群的欢迎语只会提到这些方式，放行该群的所有者会被告知只有这些消息能到达机器人，并被告知其适配器的 README 说明了如何让它看到所有消息。适配器没有说明时（Telegram 和 Discord 适配器都不说明），相关文字与上文相同。

**谁是谁。** 一条消息是否来自所有者是逐条判断的。Agent 在群中说的话整个群都能看到，其他成员的发言也会进入所有者的轮次，因此所有者在群里的已连接账号不会被当作在私聊中对待。所有者的轮次不会得到记忆中私有的任何内容：没有私有事实，没有近期事件，也不会提示主动保存他说的话（但有它掌握的公开事实，每个聊天都是如此）；所有者要求 Agent 保存的内容会被保存为私有，且不会建议将其公开，不过 Agent 只是重复一遍的事实仍保持原有可见性。“他人对话中的工具”下表中列出的工具会像对群里任何人一样等待所有者的批准，询问会发到他与同一机器人的私聊和 Web 聊天中，并且请求会注明是他在群里提出的，在那里选择总是允许即对群里所有人允许（对于执行类工具，仅限那个完全相同的调用）；所有者要求 Agent 保存或遗忘的内容则无需询问直接执行。读取类工具和子 Agent 返回的内容不会保存在回复的步骤中供之后的轮次使用，群的摘要也永远不会把事实保存到记忆中。其他所有人都是所有者以外的人（见“他人对话中的工具”）：他们的调用需要等待所有者，询问会发到所有者与同一机器人的私聊和 Web 聊天中，绝不会发到群里；群会被告知 Agent 正在征询其所有者，所有者会看到该成员写了什么。“Always allow there”对该群生效。在群里，`/approve` 和 `/deny` 需要提供步骤的 id，因此所有者只能决定自己看到过的步骤。群的聊天不属于所有者本人：它们不会与所有者的聊天一起被搜索，在那里安排的任务也不属于所有者。

<a id="who-can-reach-a-bot"></a>
### 谁能触达机器人

Agent 的设置页面无需 CLI 即可管理其机器人（**who can reach the bot**，仅所有者可用；`GET /agents/{id}/channel-access`）。对于绑定到该 Agent 的每个账号，它可以设置谁能在私聊中给它发消息（`dm_policy`：已放行的人，或任何人），以及在群中的规则（`group_policy`：关闭、已放行的群，或它被加入的任何群）。更改会写入 config.toml 中该账号的 `[[channels.<channel>.accounts]]` 表，保留文件的其余部分（包括注释），并立即生效，无需重启（`PUT .../channel-access/policy`，以 `channel_account.policy.changed` 记入审计日志，并附带原值）。写入的内容必须能被加载：如果 config.toml 以其他方式（内联表）定义该账号，或者存在网关无法加载的手动编辑，则文件保持原样、不做任何更改，页面会说明原因。将机器人向任何人开放之前会先确认。启用 `trust_header` 时，这些设置只能通过 config.toml 修改。开启群功能后，所有者会再次收到关闭期间被拒绝的群的通知；群功能关闭时无法放行群。该页面列出：

- `allow_from` 中的发送者（只能在 config.toml 中修改）；
- 通过邀请码或连接码、或由所有者放行的发送者，以及每个人是否已连接到 Havn 账号（所有者自己的账号会被标注）。**remove** 会从其下一条消息起收回其访问权限（`DELETE .../channel-access/senders`）；所有者自己的已连接账号在连接期间始终保持放行。
- 为它创建的邀请码。**make an invite code**（1 小时到 30 天）只显示一次邀请码，在已知机器人用户名时还会附带一个 `t.me` 链接；未使用的邀请码可以撤销。连接码属于各自用户本人，不会列出。
- 可以使用它的群：`allow_groups` 中的群、所有者放行的群（**remove**），以及在 `open` 下它曾被使用过的群（群功能为 `off` 时不使用任何群，但已放行的群会保留，待开启后使用）。整个放行的服务器会标注为服务器，被放行的频道会注明其所属服务器；服务器中的频道按其适配器最近一次报告的名称显示，无论之后是否改过名，也无论它和它的服务器谁先被放行；
- 它最近拒绝的发送者和群，群以其标题显示，服务器中的频道会附带其服务器，**let in the whole server** 会放行该服务器及其中的所有频道：显示是谁、大约多少次（按得到回复的次数计，每分钟最多 3 次）、最后一次的时间，以及最后所说内容的开头，其中看起来像配对码的部分会被略去。**let in** 放行他们（`POST .../channel-access/senders`），**dismiss** 则将其遗忘。每个账号保留最近发言的 100 个，保留 30 天。通过其他方式已放行的人（`allow_from`、邀请码、所有者的已连接账号）发送无效代码时不会被列出。

也可以按 id 放行发送者。

当被机器人拒绝的人发来消息，且 Agent 的所有者已在该渠道上连接了自己的账号时，所有者会在其与同一机器人的私聊中收到通知（Telegram 只有在所有者已启动该机器人时才会送达）：以纯文本显示是谁发了什么，并附带一个 **Allow** 按钮，点击会发送 `/allow <sender>`。每个发送者每天只通知一次，每个账号每小时最多通知 5 个发送者。同一页面上的设置可以关闭此功能（`config.notify_unpaired = false`）。只有 Agent 的所有者可以使用 `/allow`；它会把发送者放行到所有者发送该命令的那个机器人。它只放行该机器人见过、拒绝过或放行过的 id：群或服务器的 id 作为群放行，带不带 `group` 一词均可；发送者的 id 作为发送者放行（对发送者 id 使用 `/allow group` 会被拒绝）。对于它没见过的 id，会回复说明，且不放行任何人；被拒绝者在最后一次发言后保留 30 天（每个机器人最近的 100 个），因此对于较早的通知，请让对方再给机器人发一次消息。

被放行的发送者会被告知现在可以对话了。放行、移除以及创建或撤销代码分别以 `channel_access.granted`（附带 `"by": "owner"`）、`channel_access.revoked`、`channel_invite.created` 和 `channel_invite.revoked` 记入审计日志。

<a id="connecting-a-chat-account"></a>
### 连接聊天账号

Havn 用户可以自行把自己的 Telegram 账号（或其他聊天应用的账号）连接到自己的 Havn 账号，无需运维者参与。Agent 的所有者应当连接自己用来与其机器人对话的账号：在此之前，机器人会把该账号当作别人来回复（见“放行与连接”）。在 Agent 的设置页面上，**chat apps** > **connect** 会为该 Agent 绑定的每个渠道账号生成一个配对码；配对码只能使用一次，有效期 10 分钟。用户把它发给机器人，或打开旁边显示的链接（它会发送 `/start <code>`）。随后网关会像处理邀请一样放行该发送者，把该发送者关联到生成配对码的 Havn 用户，并回复“Connected to Havn account <name>.”。

- 拥有该 Agent 的已关联发送者无需列入 `admins` 即可使用管理命令（`/model`、`/approve` 等）；`admins` 保留给没有 Havn 账号的人使用。
- 已关联的发送者无需另一个配对码，即可给同一用户所有 Agent 的机器人发消息。
- 一个发送者只属于一个用户，一个用户在每个渠道上只有一个发送者：再次关联会替换之前的关联，之前的发送者会失去该用户的配对码所赋予的权限。为已关联到其他用户的发送者生成的配对码会被拒绝（“already connected to another Havn account”）：用户需先给机器人发送 `/disconnect`，无论关联到谁，都会解除该关联（运维者可用 `havn access unlink --channel telegram tg:123` 达到同样效果）。已经能给机器人发消息的发送者，同样通过该链接（`/start <code>`）进行关联；以这种方式发送的普通邀请码会留给其对应的人。
- 关联可以在任一 Agent 设置页面的 **chat apps** 下列出和删除（`GET` 和 `DELETE /me/channel-links`）。断开连接会收回该用户的配对码赋予该发送者的访问权限；通过其他方式获得的放行（`allow_from`、邀请码）保持不变。
- 绑定到多个 Agent（`[[bindings]]`）的账号会把消息发给第一个 Agent；只有该 Agent 的所有者能为其生成配对码。
- 关联是按渠道进行的，因此适配器的发送者 id 必须在该渠道的每个账号上都对应同一个人，Telegram 的用户 id 就是如此。在 Lark 上，发送者是其 `union_id`，它在同一租户的所有自建应用中都对应同一个人（早先的 Lark 适配器给的是按应用区分的 `open_id`）。每条消息都会注明其发送者之前使用的 id，网关会为该账号记下它（以 `channel_sender.alias_noted` 记入审计日志），并保留旧 id 名下已有的内容：旧 id 的放行对新 id 同样有效，反之亦然（Agent 可以给其中任一个发消息），因此旧 id 的聊天、定时任务和正在发送中的回复仍能到达这个人；`allow_from` 或 `admins` 中的旧 id 仍然匹配，网关日志会提示把它替换掉。只有关联会转移到新 id，因为一个用户在每个渠道上只有一个发送者；而且只有当消息所经由的账号认识这个旧 id 时（放行过或拒绝过它，或它在那里用过配对码）才会转移：一个账号无法夺取另一个账号的发送者的关联。每个账号为每个发送者最多保留 4 个旧 id，即最新的几个以及关联被转移的那个。这里信任的是该账号的适配器：令牌泄露的适配器可以把这样的 id 声明为它选定的某个 id 的旧 id，后者随即在该渠道的每个账号上都成为那个人（见[安全模型](#security-model)）。如果新 id 已有关联，则保留它，删除旧 id 的关联。两种情况都以 `channel_link.moved` 记入审计日志，若有关联被删除，还会附带双方的用户。关联转移后，旧 id 的聊天会与新 id 的聊天一起列在 **in chat apps** 下。0.2.17 之前的网关不接受新 id，适配器会给它发送旧 id。回退：重新给出旧 id 的适配器会在原处找到它们的放行和聊天，但已转移的关联在新 id 名下，因此需要重新连接；0.2.17 之前的网关无法打开本版本迁移过的数据库，因此回退到这样的网关意味着要使用更新前所做的备份（`havn restore`），其中没有新 id，而继续给出新 id 的适配器（Lark 适配器一旦有网关接受过新 id 就会如此）会带着网关不认识的发送者连上它：其 README 说明了如何重新给出旧 id。`havn access list` 显示每个发送者关联到了谁。生成配对码、关联和解除关联分别以 `channel_link.code_created`、`channel_link.created` 和 `channel_link.removed` 记入审计日志。
- 用 `havn invite create` 创建的邀请码照常有效：它们放行发送者，但不把发送者关联到任何人。

**Web 聊天中的聊天应用聊天。** 连接之后，用户在该聊天应用中与某个 Agent 的聊天也会列在该 Agent 的 Web 聊天中，位于 **in chat apps** 下，并标注所属应用（`GET /agents/{id}/channel-chats`）；只列出用户本人的聊天，绝不包括其他人与该 Agent 的聊天。这类聊天以只读方式打开：显示其消息，以及 `/retry` 和 `/undo` 留下的版本，可以像在 Web 聊天中一样切换。消息输入框的位置会显示一行说明，指出该聊天存在于应用中并在那里继续，旁边有 **continue on the web**（`POST /agents/{id}/chats/{chat}/move`）。该操作会永久迁移聊天：它成为用户的 Web 聊天之一；如果它是应用当前的聊天，应用的下一条消息会开启一个新聊天；在其中创建的定时任务此后会投递到 Web 聊天；机器人会在应用中说明该聊天已迁移。当聊天中有回复正在进行或等待时，迁移会被拒绝；迁移与应用的消息按顺序处理，因此迁移之后不会有消息落入该聊天。机器人会注明之前已迁移的聊天，以免被误认为当前聊天。迁移以 `chat.moved_to_web` 记入审计日志。Agent 发送的文件只在用户本人的聊天（Web 聊天或已关联的聊天）中列出和下载，不包括它在聊天应用中发给其他人的文件。

生成链接需要账号上配置了机器人的用户名；否则页面只显示配对码：

```toml
[[channels.telegram.accounts]]
id           = "acme-bot"
bot_username = "acme_bot"    # Telegram 机器人的用户名，用于 https://t.me/acme_bot?start=<code>
```

关联成功后的回复可以像其他文本一样设置，用 `{name}` 表示账号名称：在 `[channel_texts.<channel>.<account>]` 下设置 `linked = "已连接到 Havn 账号 {name}。"`。

<a id="capability-packs"></a>
## 能力包

某些 Agent 工作负载需要 havn 未内置于核心的能力（浏览器、代码解释器、厂商 CLI）。Havn 提供通用原语——bind mount、tmpfs mount、seccomp 放行——由外部能力包将它们组合起来。能力包位于独立的仓库中，安装在 `/opt/havn/<pack>/` 下。`havn update` 会列出它们但不会更新它们：请运行能力包较新版本的 `setup.sh`（见“升级”）。

| 能力包 | 仓库 | 描述 |
|------|-----------|-------------|
| Browser | [havn-pack-browser](https://github.com/amplimit/havn-pack-browser) | Playwright CLI + Chromium，用于网页浏览 |
| Video | [havn-pack-video](https://github.com/amplimit/havn-pack-video) | `/watch` 技能（claude-video）+ ffmpeg：视频的帧、缩略图拼图和字幕，提取声音供 `transcribe` 转写，以及截取片段 |
| Semantic | [havn-pack-semantic](https://github.com/amplimit/havn-pack-semantic) | `search_files` 和 `search_chats`：按含义和词语搜索工作区的文本文件和所有者过去的聊天，支持任何语言（multilingual-e5-small，在 CPU 上运行；需要 Havn 0.3.3 或更高版本） |

<a id="contributing"></a>
## 贡献

欢迎提交 Pull Request。在你的 Pull Request 合并之前，请签署[贡献者许可协议](../CLA.md)，只需签署一次，方法是在 Pull Request 中评论：

    I have read the CLA and I sign it.

Pull Request 上的 `cla` 检查会显示其发起者、提交作者和共同作者（按其 GitHub noreply 地址）是否都已签署；提交的作者邮箱必须关联到某个 GitHub 账号才算数。它无法从 GitHub 判断的情况（没有关联账号的作者、其他共同作者、以所有者或机器人名义、但并非由该账号以提交者身份签名的提交，例如所有者的 "Update branch" 合并）会被列出，由所有者手动核对。属于 AI 助手的共同作者（以 `noreply@anthropic.com` 地址识别的 Claude，以及 GitHub 标记为机器人的账号，例如 Copilot）无需签署：它们产出的内容属于提交者本人贡献的一部分，由提交者依协议对其负责；其他助手交由所有者判断。签署记录保存在 `cla-signatures` 分支上，并注明所签协议的版本。该协议让 Havn 的版权持有者除 AGPL 外，也能以其他条款提供它；你保留对自己贡献的版权。

<a id="license"></a>
## 许可证

Copyright 2025-2026 Steven Chen, carrying on business as Amplimit

基于 GNU Affero 通用公共许可证第 3 版授权，且仅限该版本（`AGPL-3.0-only`）。详情见 [LICENSE](../LICENSE)。Havn 0.2.17 及更早的发布版采用 Apache License 2.0，并将保持不变。

简而言之（以许可证原文为准）：按发布时的原样运行 Havn，对你没有任何要求。如果你修改了它并让他人通过网络使用，AGPL 要求你向这些人提供你修改后版本的源代码（第 13 节）。传递（convey）Havn，无论是否修改，都适用第 4 至 6 节：一并传递许可证和各项声明，随任何二进制文件提供源代码（或获取源代码的途径），对于修改后的版本，还要附上说明它已被修改及修改时间的声明。

Dashboard 的侧边栏和聊天中 `/help` 的回复会链接到 Havn 的源代码：即构建时所用的 `HAVN_SOURCE_URL`，未设置时为仓库中其版本对应的标签（`Cargo.toml` 和 `apps/dashboard/package.json` 中的 `repository`），也就是某个发布版的源代码。构建修改过的 Havn 时，要在 `cargo build` 和 Dashboard 的 `npm run build` 的环境中都把 `HAVN_SOURCE_URL` 设为它所运行的源代码。

上文的渠道适配器和能力包是独立的程序，它们通过 Havn 的渠道协议与之通信，或作为工具运行，并采用各自的许可证（Apache-2.0）。

每个发布版 tarball 都附带 `LICENSE` 和 `THIRD-PARTY-NOTICES.txt`：其中包括构建其二进制文件所用的 Rust crate 的许可证（以及其中部分 crate 打包的文件和数据，例如 hayro 的 PDF 字体、CMap、字形名称和字体度量），与之静态链接的组件的许可证（Rust 标准库，以及按 zig 的构建方式得到的 musl libc 和 LLVM 的 libunwind），以及 `havn-gateway` 内嵌的 Dashboard 所用 npm 包的许可证，连同 Next.js 内置（vendor）的那些包和随之发布的 Tailwind CSS。发布构建使用 [cargo-about](https://github.com/EmbarkStudios/cargo-about) 和 `contrib/notices/` 生成这些声明；当某个依赖采用 `deny.toml` 不允许的许可证，或 `contrib/notices/about.toml` 中的列表与之不一致时，构建失败。`install.sh` 会把这两个文件放到 `/usr/local/share/doc/havn`（与二进制文件所在的前缀相邻）；`havn update` 只替换二进制文件。

