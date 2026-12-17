# 安装与升级

[English](../en/install.md) | **简体中文**

<a id="quick-start"></a>
## 快速开始

**环境要求：**

- **操作系统** — 仅支持 Linux，推荐 Ubuntu 24.04 LTS。Agent 隔离依赖内核特性（user namespaces、Landlock ≥ 5.13、seccomp、cgroup v2），macOS/Windows 上没有对应机制。
- **网络工具** — 网关主机上需要 `iptables`（nft 或 legacy 后端）、`ip`（iproute2）和 `nsenter`（util-linux），用于为 Agent 提供出站网络。缺少 `iptables` 或 `nsenter` 时网关仍可启动，但所有 Agent 都没有网络访问；缺少 `ip` 时网关拒绝启动（它要检查 Agent 地址池的主机路由）。`install.sh` 会在缺失时通过 apt 安装它们；`lanting doctor` 会检查它们。精简镜像和容器镜像（例如 Docker `ubuntu:24.04`）通常没有 `iptables` 和 `iproute2`。
- **Rust** — 1.100+，仅从源码构建时需要（另需 C 编译器和 libc 头文件，例如 `build-essential`）。安装脚本默认下载预构建的静态二进制，因此无需工具链。
- **Node.js** — 22.13+（仅 Dashboard 需要）

<a id="install-prebuilt--no-toolchain-no-compile"></a>
### 安装（预构建——无需工具链，无需编译）

```bash
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | bash
```

该脚本从 [Releases](https://github.com/amplimit/lanting/releases) 获取静态链接的 `lanting` 二进制（经 SHA-256 校验），创建 `lanting-wakecheck` 沙箱用户，并运行 `lanting setup`。用 `LANTING_VERSION=v0.1.1` 固定版本，或用 `LANTING_FROM_SOURCE=1` 强制从源码构建。

然后进行配置并启动。Agent 隔离（namespaces + cgroup v2）要求网关以 root 运行，可以在 root shell 中运行，也可以通过 [systemd unit](#run-under-systemd) 运行；否则网关会拒绝启动，而不是在无隔离的情况下运行 Agent。`lanting doctor` 会报告缺少什么（cgroup slice、网络工具、Landlock）。

```bash
sudo -i                      # 网关以 root 运行
lanting setup --non-interactive # 仅一次，若 install.sh 以其他用户身份运行了 setup

# 设置凭据和 Agent 密钥的加密密钥（任意自选的口令）
export LANTING_AGE_KEY="your-secret-passphrase"

# 启动网关并保持运行
lanting start

# 在另一个 shell 中：添加你的 LLM 凭据（静态加密存储）。
# `credential add` 会与正在运行的网关通信。
lanting credential add anthropic sk-ant-...

# Agent 可使用的模型，格式为 provider:model；第一个添加的即为
# 默认模型。使用 OpenRouter 密钥时：lanting model add openrouter:<vendor>/<model>
lanting model add anthropic:claude-sonnet-4-6
```

在无需隔离的开发机上，`LANTING_SPAWNER=subprocess lanting start` 会把 Agent 作为普通的无沙箱进程运行，此时网关无法分辨连接来自哪个 Agent；不要用它运行任何不可信的东西。

<a id="run-under-systemd"></a>
### 在 systemd 下运行

在运行 systemd 的主机上，`install.sh` 会在 `/usr/local/lib/systemd/system/lanting.service` 安装一个参考 unit（源文件：[contrib/systemd/lanting.service](../../contrib/systemd/lanting.service)，发布包中也有）。它默认不启用。它以 root 身份、`HOME=/root` 运行网关，因此使用 `/root` 下的配置和数据（install.sh 安装该 unit 时会为 root 运行 `lanting setup`），从 `/etc/lanting/lanting.env` 读取 `LANTING_AGE_KEY`，并在失败时重启：

```bash
sudo -i
HOME=/root lanting setup --non-interactive         # 仅一次；install.sh 已经做过
install -d -m 700 -o root -g root /etc/lanting
install -m 600 -o root -g root /dev/null /etc/lanting/lanting.env
$EDITOR /etc/lanting/lanting.env                      # 添加：LANTING_AGE_KEY='your-secret-passphrase'
systemctl enable --now lanting
journalctl -u lanting -f
```

每个数据库和 Agent socket 只运行一个网关，每台主机只运行一个隔离 Agent 的网关（使用 `LANTING_SPAWNER=subprocess` 时只适用前一条）。第二个网关（例如在 unit 运行时执行 `lanting start`）不会启动，而是报错退出，并给出正在运行的那个网关的 pid；锁文件为 `<db_path>.lock`、`<agent_socket_path>.lock` 和 `/run/lanting-gateway.lock`。v0.1.3 及更早版本的网关不持有这些锁，因此升级后，在启动任何其他网关之前先重启该 unit。

保持 `/etc/lanting/lanting.env` 的权限为 0600、属主为 root，并用编辑器写入密钥，而不要用 `echo`——后者会把它留在 shell 历史中。systemd 会按字面解析单引号内的值；值中不能包含 `'` 或 `\`。

Agent 的 cgroup 为 `/sys/fs/cgroup/lanting/agent-<id>`。网关自己创建这个顶层 cgroup 并把 Agent 移入其中，位于 unit 自身的 cgroup 之外，因此这不是 systemd 委派；`Delegate=yes` 只是让 cpu、memory 和 pids 控制器从根 cgroup 起一路保持启用。`lanting` 不是 unit 名，因此 systemd 不会干涉该 cgroup。旧版网关使用 `/sys/fs/cgroup/havn.slice`：启动时，网关会杀掉仍在其中运行的 Agent，删除它们的 cgroup，并删除 `havn.slice` 本身，除非 systemd 有一个活动的 `havn.slice` unit 或其中还有其他东西。本地修改请放在 drop-in 中（`systemctl edit lanting`），而不要编辑已安装的文件，重新安装会覆盖它。

<a id="upgrading"></a>
## 升级

兰亭在 0.3.8 及之前的版本中名为 Havn，本节提到的 0.4.0 之前的版本均指 Havn 的版本。`lanting update` 和 `install.sh` 只能安装兰亭的版本：已安装的 Havn 需要按 0.4.0 发布说明手动迁移到兰亭。

自 v0.2.9 起，`sudo lanting update` 可以升级以 systemd unit `lanting` 运行的网关（即 install.sh 的安装方式）。它读取该网关的 `LANTING_CONFIG` 和 `HOME`，以找到其配置、数据和 `listen` 地址。然后它会：为本机下载最新发布版（或 `--version v0.2.10`），并用发布版的校验和文件核对压缩包的 sha256（这只能说明下载完整，不能说明是谁制作的：两者来自同一个发布版，与 install.sh 相同）；解包其中的二进制；备份当前安装（备份到 `~/lanting-backup-before-<version>-<time>.tar.gz`，在 `sudo` 下即 root 的家目录；`--no-backup` 可跳过）；用新二进制逐一替换与当前 `lanting` 同目录的旧二进制（旧版保留为 `<name>.old`，网关最后替换）；重启 unit；然后等待网关以新版本身份应答，只要 systemd 仍让它运行就一直等待（大型数据库迁移需要一些时间），最长 10 分钟。若网关失败，或被 systemd 重启，则恢复其先前的二进制并重启；如果此时它已经迁移了数据库，请用 `lanting restore` 恢复备份。安装比当前网关更旧的发布版需要 `--allow-downgrade`，因为旧网关无法打开由新网关迁移过的数据库。以其他方式运行的网关（在 shell 中、在其他 unit 中）不会被触碰：先停止它，运行 `lanting update`（此时只会替换二进制），再启动它。`lanting update --check` 只列出有哪些更新的发布版，不安装任何东西。发布版中的 `lanting.service` 不会覆盖你的 unit。网关每天还会检查一次是否有新版本（通过 GitHub 的 API，在启动一分钟后），Dashboard 会在其版本号旁边向所有使用者显示；在 config.toml 中设置 `update_check = false` 可关闭此功能。

自 v0.2.13 起（指运行该命令的 `lanting`：从更早版本更新后，请再运行一次 `sudo lanting update`），`lanting update` 接着会更新本机上的渠道适配器，每个都从其自身仓库的最新发布版更新；`--only gateway` 只更新网关，与以前一样，而 `--version` 和 `--allow-downgrade` 只作用于网关。它首先读取 `/etc/lanting/components.toml`：如果该文件无法读取，或包含它不认识的键，则什么都不更新（使用 `--check` 时，表格会注明）。它处理文件中列出的适配器，以及通过 systemd unit 找到的适配器：位于 `/etc/systemd/system`、`/usr/local/lib/systemd/system` 或 `/lib/systemd/system` 中、其文件或某个 drop-in（`<unit>.d/*.conf`）指向 `lanting-channel-*` 二进制的 unit，随后会向 systemd 查询它实际运行什么（`systemctl show -p ExecStart`，因此 drop-in 也算数；别名即它所指向的 unit）。不会查看 `x@.service` 这类模板 unit：请在文件中列出它们的实例。找到的适配器只有当其二进制位于 `/usr/local/bin`（发布版的安装位置）时才会更新；位于其他位置的（从源码构建、通过软件包安装）显示为未托管，只有在文件中列出后才会更新。设置了 `RootDirectory=` 或 `RootImage=` 的 unit 也是如此，它在另一个根目录中运行其二进制：它所指的路径并不是本机上的那个二进制，而真正的二进制（该目录下的某个文件，或镜像中的文件）无法从 unit 可靠地判断。`RootDirectory=` 下的 unit，只有当文件把它列在某个适配器的 `units` 中、且该适配器的 `binary` 是本机所见的那个文件时才会更新；`RootImage=` 下的 unit 无法由 `lanting update` 更新（用 `skip = true` 列出它即可让它保持不动）。文件列在某个适配器下、带有自身根目录的 unit，只有当它运行的是该适配器的二进制（或上次更新前的副本，即 `<binary>.old`）时才会被重启；运行自己那份二进制的（v0.2.13 可能把它这样列了进去），无论在重启前还是重启后，或者没有运行、因而无法检查的，都会保持不动并显示在表格中，该适配器的其他 unit 照常更新。对于每个最新发布版比其当前版本（`<binary> --version` 的输出，否则为文件记录的版本）更新的适配器，它会下载 `<name>-<arch>-unknown-linux-musl.tar.gz`（`<name>` 为仓库名，压缩包中包含同名二进制），并用其 `.sha256` 校验；替换二进制，并沿用旧二进制的属主、权限和文件 capabilities（旧版保留为 `<binary>.old`）；检查新二进制报告的是否为该发布版；然后逐个重启其正在运行的 unit，每个一次（已停止的不会被启动），并观察它：它必须保持 active 且没有被 systemd 重启，其主进程必须运行刚替换的二进制（同一个文件，无论在它的根目录中显示为什么路径），并且如果它上次运行时记录过 `lanting WS connected` 且网关有应答，则必须在一分钟内再次记录该日志。不满足条件的适配器会恢复为先前的二进制并在其上重启它的 unit；网关和其他适配器保持不变，`lanting update` 报错退出并指出该适配器，对于列出的但 GitHub 上不存在的仓库也是如此。尚无发布版的仓库会被跳过。发布说明用 `Requires Lanting >= X.Y.Z` 写明所需的网关，但以下内容都会被读取：任何一行中 requires、needs、minimum 之类的词（`no longer requires` 除外）后面跟着兰亭，或 `Requires:` 行、`Requirements` 标题下提到兰亭的列表项。它所要求的是紧跟在 `Lanting` 后面的版本（中间可以有 `gateway`、`version`、`>=`、`at least` 之类），所有这类行中最高的版本就是该发布版能配合的最旧网关。需要比正在运行的网关、或 `--check` 将要安装的网关更新的发布版会被跳过；有这样一行、但兰亭后面没有可识别版本的（`0.3.0-beta` 这样的预发布版本无法识别），同样跳过；没有这样一行的说明意味着任何网关都可以。如果网关自身的更新失败，则不会触碰任何适配器。`--check` 会优先采用文件记录的版本，其次才询问二进制，并以 `nobody` 身份运行它。`/opt/lanting` 下的能力包（包含 `SKILL.md` 或 `setup.sh` 的目录、浏览器能力包的 `/opt/lanting/playwright-cli`，或视频能力包的 `/opt/lanting/ffmpeg`）会被列出但不会更新：能力包通过运行其新版 `setup.sh` 来更新，该脚本会安装系统软件包，且无法回滚。最后会显示一个表格，列出每个组件、其原版本、查看的发布版以及执行的操作（使用 `--check` 时，列出已安装版本和最新版本）。

`/etc/lanting/components.toml` 列出网关之外已安装的组件。当发现或安装的内容与文件不一致时，`lanting update` 会重写该文件，不保留注释，保持其权限（新文件为 0600，若 `/etc/lanting` 不存在则创建为 0700）。手动配置、以自身 unit 运行、二进制位于 `/usr/local/bin` 的适配器无需列出也能被找到。以下情况需要列出：二进制在其他位置、其 unit 以其他方式运行它（模板实例、exec 它的包装脚本、它自己的根目录），或其仓库不属于 amplimit；`skip = true` 会让某个适配器或能力包保持不动：

```toml
[[adapter]]
name    = "lanting-channel-telegram"
repo    = "amplimit/lanting-channel-telegram"
binary  = "/usr/local/bin/lanting-channel-telegram"
units   = ["lanting-channel-telegram.service"]
version = "0.2.11"

[[adapter]]
name   = "lanting-channel-lark"
repo   = "amplimit/lanting-channel-lark"
binary = "/opt/lark/lanting-channel-lark"
units  = ["lark.service"]
skip   = true

[[pack]]
name = "lanting-pack-browser"
repo = "amplimit/lanting-pack-browser"
path = "/opt/lanting/playwright-cli"
```

`repo` 是其发布版所在的位置，`units` 会在更新后重启，`version` 由 `lanting update` 维护。

手动升级，或 v0.2.8 及更早版本：

```bash
sudo -i
# 首先备份，使用生成这些数据的 lanting（见“备份与恢复”）；
# 备份失败则终止后续步骤
lanting backup -o ~/lanting-backup-$(date +%Y%m%d-%H%M%S).tar.gz &&
# 将二进制替换为目标发布版；此时正在运行的网关尚未受影响
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | LANTING_VERSION=<version> bash &&
systemctl restart lanting
```

正在停止的网关不再接收新消息，并给 Agent 最多 30 秒完成手头的工作。打开的聊天仍会收到这些回复，若某条回复被截断也会收到通知。v0.1.4 及更早版本的网关会立即停止其 Agent，因此从这些版本升级前的那次停止会丢弃进行中的工作；请选择空闲时段进行。原先在运行的 Agent 会随网关一起重新启动，Dashboard 会自动重连。

v0.2.0 及更早版本没有 `lanting backup`：此时请先停止网关并复制其数据（`systemctl stop lanting && cp -a ~/.local/share/lanting ~/lanting-backup-$(date +%Y%m%d-%H%M%S)`，如果 `db_path` 或 `workspace_root` 在其他位置也一并复制），然后再安装并启动。

新网关和 Agent 启动时会迁移各自的数据库，且无法回退，因此在新版本正常工作之前请保留备份。Dashboard 随网关一起提供，并随网关一起升级。v0.2.7 及更早版本中它作为独立的 Node 进程运行：从这些版本升级时，请在重启网关前停止并移除该进程；网关会在 `dashboard_listen`（默认 `127.0.0.1:3000`）上提供 Dashboard，将 `dashboard_listen` 设为旧进程使用的地址，即可保持隧道和代理配置不变。已打开的 Dashboard 标签页仍运行旧页面，并会在版本号旁提示：刷新即可。

<a id="backup-and-restore"></a>
## 备份与恢复

```bash
sudo -i
lanting backup                          # 在当前目录生成 lanting-backup-<time>.tar.gz；-o 指定文件名
systemctl stop lanting
lanting restore lanting-backup-<time>.tar.gz [--force]
systemctl start lanting
```

`lanting backup` 写出一个归档文件（权限 0600，写完之前使用临时文件名），其中包含：

- 网关数据库以及每个 Agent 数据库的一致性副本（SQLite `VACUUM INTO`），因此网关及其 Agent 可以继续运行；
- 每个 Agent 的目录：工作区、inbox、outbox 和 home，保留属主、权限和时间戳；
- 提供给每个 Agent 的技能和技能规则（`shared-skills/`）；
- `config.toml`。

工作区中的链接作为链接保存，从不跟随；64 MB 及以上的稀疏文件（含空洞）不纳入备份。复制期间持续变化或无法读取的 Agent 数据库会被排除在本次备份之外并给出警告（归档的 manifest 会列出它），其余部分照常备份；随后 `lanting backup` 以错误退出，以便定时器能反映出来。请将归档写到 `workspace_root` 之外。备份中不包含 `LANTING_AGE_KEY`：其中的凭据和 Agent 密钥保持加密，恢复它们需要同一个密钥，因此请将密钥与归档分开保管。工具以明文写入 Agent 工作区的内容（凭据助手或 `npm login` 保存的令牌、命令写入文件的值）和其他文件一样会进入归档。

`lanting restore` 在做任何更改之前会先完整读取归档。它要求网关已停止（并在运行期间持有网关的锁），并要求所用的兰亭认识备份中的数据库迁移，因此在升级前做的备份应使用其原版本恢复；网关启动时会迁移数据库。在已有安装的主机上，除非指定 `--force`，否则它会拒绝恢复；`--force` 会先把网关的数据库文件、`workspace_root` 和 `shared-skills/` 移到 `<path>.pre-restore-<time>`（若备份来自还没有 `shared-skills/` 的版本，则该目录留在原处）。已存在的 `config.toml` 会被保留，归档中的配置写在旁边，名为 `config.toml.restored`；在没有配置的主机上，归档中的配置直接就位，数据库和 Agent 恢复到其中指定的位置。

迁移到新主机：

```bash
sudo -i
curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | LANTING_SKIP_SETUP=1 bash
install -d -m 700 /etc/lanting && install -m 600 /dev/null /etc/lanting/lanting.env
sudoedit /etc/lanting/lanting.env          # LANTING_AGE_KEY='<旧主机的密钥>'
lanting restore lanting-backup-<time>.tar.gz
systemctl enable --now lanting
```

使用 systemd 每日备份，保留两周：

```ini
# /etc/systemd/system/lanting-backup.service
[Service]
Type=oneshot
# 网关 unit 查找其配置和数据的位置
Environment=HOME=/root
EnvironmentFile=-/etc/lanting/lanting.env
WorkingDirectory=/var/backups/lanting
ExecStart=/usr/local/bin/lanting backup
# 备份失败后同样执行，避免旧归档不断堆积
ExecStopPost=/usr/bin/find /var/backups/lanting -name 'lanting-backup-*.tar.gz' -mtime +14 -delete

# /etc/systemd/system/lanting-backup.timer
[Timer]
OnCalendar=daily
Persistent=true

[Install]
WantedBy=timers.target
```

先创建目录（`install -d -m 700 /var/backups/lanting`），然后运行 `systemctl enable --now lanting-backup.timer`。还要把归档复制到主机之外；与数据在同一块磁盘上的备份，无法在磁盘损坏后幸存。

<a id="build-from-source"></a>
## 从源码构建

```bash
cargo build --release
./target/release/lanting setup
# ……然后执行与上文相同的凭据 / 启动步骤。
```
