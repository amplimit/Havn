# 安全白皮书

[English](../en/whitepaper.md) | **简体中文**

本文写给决定兰亭能否存放公司数据的人。它只写兰亭现在做到了什么，不写计划，也写明它管不到哪里。细节见[安全模型](security.md)及其链接的页面。

## 兰亭是什么

兰亭在公司自己的服务器上，为公司里的人运行 AI Agent。每个人有自己的 Agent，在 Web 版 Dashboard 或聊天软件里和它对话；Agent 可以使用工具：在沙箱里运行命令、读写自己工作区里的文件、搜索网页、使用 MCP 服务器。一个进程，也就是网关，保管数据库、模型 key 和所有人的账号，并在同一台机器上把每个 Agent 作为隔离的进程启动。

## 数据在哪里，什么会离开服务器

兰亭保存的一切都在服务器上：网关的数据库（账号、团队、策略、加密后的 key、审计日志），每个 Agent 各一个数据库（它的聊天和记忆），以及每个 Agent 的工作区文件。兰亭不会向开发者发送任何东西，没有遥测。

会离开服务器的是下面这些，都在你允许的范围内：

- **模型调用**会发给你配置的服务商，带上它需要的对话内容；要生成的图片、要转写的语音，也会发给为它们配置的服务商。如果用的是你自己网络里的模型服务器，这些都不会出去。见[模型](models.md)。
- **网页搜索的查询词**会发给搜索后端，**Agent 读取的网页**会从对应网站抓取，`User-Agent` 里带有兰亭及其版本号。两者都可以按角色关闭（`can_search_web`、`can_fetch_web`）。
- **Agent 自己的网络访问**可以关闭、限定在你允许的域名，或者开放到公网，按 Agent 设置，且不超出其角色。
- **远程 MCP 服务器**：Agent 通过自己的网络访问它们，它们的 OAuth 请求由网关直接发出。**从地址安装的技能**由网关下载。
- **聊天软件**（Telegram、飞书、Discord）经由你运行的适配器，传递使用它们的人的消息。
- **新版本**：网关每天向 GitHub 查询一次是否有新版本（设置 `update_check = false` 可以关闭），`lanting update` 会下载新版本。

## 谁能进来

- **登录默认关闭，要你自己开启。** 关闭时，Dashboard 只响应发往服务器本机和你列出的来源的请求，而任何能打开它的人都能做任何事。开启后，每个人都要登录：要么用兰亭自带的账号，要么通过代理接你们的单点登录，二者不能同时开启。账号密码至少 12 个字符，以 Argon2id 哈希保存；没有人能自行注册，也没有人能看到或设置别人的密码；连续输错密码会被放慢。使用单点登录时，兰亭只接受你列出的代理地址发来的用户请求头。见[账号与多用户模式](accounts.md)。
- **网络。** 不用单点登录时，网关只监听本机回环地址；用单点登录时，它可以在你的代理后面监听其他地址。Dashboard 经带证书的反向代理对外。Webhook（`/hooks/<id>`）只接受带有该 Webhook 自己密钥的请求（直接带上密钥或用它签名）。浏览器连接会按来源白名单检查。
- **服务器本身。** 网关在服务器上的 API 不要求登录，并以运维者身份处理请求，所以任何能在服务器上执行命令的人，不只是 root，都能通过网关做任何事；root 还能直接读取数据库。只把服务器的 shell 权限交给你愿意交出兰亭全部数据的人。

## 谁能看到什么

- **每个人的 Agent 只属于自己。** 他们的聊天、记忆、文件和密钥，只能经由 Agent 的所有者读取和修改；Dashboard 上没有任何页面把这些内容展示给运维者或团队管理员，密钥和 key 的值也从不向任何人显示。
- **运维者和团队管理员都必须是可信的人。** 使用账号时，运维者可以给任何人生成登录链接并自己使用：这样运维者就能看到这个人看到的一切（这个人会被登出，审计日志里有记录）。团队管理员设置本团队的角色策略，其中包括让工具调用等待审批的钩子，以及在成员 Agent 里运行的 MCP 服务器；他们还能读本团队的审计日志，其中有这类调用的输入（见下文）。
- **角色决定 Agent 能做什么**：能用哪些工具、网络、模型，每天能用多少 token。Agent 自己的设置只能在所有者角色的范围内收紧，但可以额外允许更多域名；使用账号时，运维者自己的 Agent 不受角色约束。见[策略](policy.md)。
- **别人和 Agent 对话时**（在群里，或通过机器人），只能得到所有者允许的内容：读取所有者文件或记忆的工具会先问所有者，每次都问，或按所有者的设置处理。关于所有者的事实默认是私有的，除非所有者把它设为公开。见[对话](chats.md#tools-in-other-peoples-conversations)和[记忆](memory.md)。
- **人与人通过 Agent 互相询问时**：被问的人能看到自己的 Agent 准备好的答复，并决定发不发，除非被问的人对提问人选了直接发送。Agent 替所有者往下转问时，每个问题都要所有者发出。只有在同一团队、或经运维者打通的人之间才能互相联系；团队里有哪些人由团队管理员决定。见[询问其他人](people.md)。

## Agent 之间如何隔离

每个 Agent 都是一个独立的进程，由 Linux 内核约束：

- **Namespace**：有自己的进程、挂载、网络和用户 id。它以一个专属的主机用户 id 运行，在主机上不是 root，也没有任何 capability。
- **Landlock**：只能读写自己的工作区和为它挂载的内容；主机上只能只读地看到已安装的程序，以及这些程序需要的少数配置目录。在不支持 Landlock 的内核上，Agent 不会启动，除非运维者设置了 `LANTING_ALLOW_NO_LANDLOCK=1`。
- **seccomp**：危险的系统调用会被拒绝：挂载、内核模块、跟踪或读取其他进程、bpf、perf、修改系统时间，以及创建 user namespace。
- **cgroup**：按角色限制每个 Agent 的内存、CPU 和进程数。磁盘空间不受限制。
- **网络**：发往服务器本身、其他 Agent、私有地址和链路本地地址（包括云元数据地址）的流量，在防火墙 mangle 表的最前面就被丢弃，任何其他规则都无法放行；只有运维者列出的 DNS 服务器和内网地址，以及本机上出站代理的端口例外。经由出站代理时，Agent 只能访问允许的域名，遇到新域名会先问所有者。

工具运行的每条命令都有自己嵌套的沙箱，因此读不到 Agent 的 MCP 服务器的内存和环境变量。见[安全模型](security.md)。

## Key 与密钥

- **模型 key** 用 [age](https://age-encryption.org/) 以 `LANTING_AGE_KEY` 加密保存，只在网关内存中解密。Agent 永远看不到它们：所有模型调用都由网关代为发出。
- **工具用的密钥**（比如 GitHub token、MCP 服务器需要的 API key）由 Agent 的所有者设置，同样加密保存。工具输出里出现的密钥原值，在模型或任何人看到之前会被替换掉；经过其他编码的副本不会被替换。密钥可以设为受保护（默认关闭），这样它根本不进入 Agent，而是由出站代理在发往对应主机的请求里填进去。见[工具密钥](secrets.md)。
- **备份**里不包含 `LANTING_AGE_KEY`，所以其中的 key 和密钥仍是加密的。聊天、记忆和工作区在备份里是原样保存的：请像保管服务器一样保管备份。

## 费用与滥用

Token 上限由网关在调用发出之前执行：按 key、按共用 key 的每个人、按角色给每个 Agent 的每日额度（角色设为 `warn_only` 时只记日志，不拦截）。并行调用也不会超支。人与人通过 Agent 互相询问时，Agent 的花费算在最初发问的人头上。见[用量](dashboard.md#usage)。

## 审计日志

网关会记录谁在什么时候做了什么：登录与登录失败，账号、团队、角色、策略、key 和密钥的变更，审批，人与人之间的请求，等等。它记录的是动作，不是聊天消息，也从不记录 key 和密钥的值；但有些条目带有动作涉及的内容：搜索词、读取的地址、文件名、等待审批的工具调用的输入。每个人能看到自己的记录；角色允许时，团队管理员能看到本团队的记录。

## 它防不住什么

- **模型被说动。** Agent 读到的网页或收到的消息，可能在其工具和网络允许的范围内把它带偏；一个满是链接的网页，可以让跟着点链接的 Agent 把数据一点点带出去。兰亭限制了这种情况能触及的范围（角色、网络、审批、不让密钥进入 Agent）；工具调用钩子只是护栏，不是安全边界。
- **共用入口的域名。** 出站代理检查的是请求的主机名，不检查 TLS 隧道里实际传的内容：只放行那些你愿意放行其背后所有站点的域名。
- **同一个 Agent 的工具和 MCP 服务器之间。** 命令能看到该 Agent 的 MCP 服务器的命令行参数，以及它们共用的路径；MCP 服务器替 Agent 运行的代码，具有该服务器的权限。
- **共享的内核。** Agent 共用服务器的内核，内核漏洞可能让某个 Agent 逃出沙箱。请保持内核更新；服务不同的客户时，给每个客户单独的容器或服务器，见[一台服务器服务多个客户](multi-tenant.md)。
- **掌控服务器的人。** 任何能在服务器上执行命令的人、运维者和团队管理员（见上文），以及持有聊天适配器 token 的人，后者可以冒充该适配器的任何发送者。
- **关闭保护的设置。** 用于开发的 `LANTING_SPAWNER=subprocess` 会让 Agent 以网关身份运行，不做任何隔离；`LANTING_ALLOW_NO_LANDLOCK=1` 会让 Agent 在没有 Landlock 的情况下运行；内核的 Landlock 低于 ABI 3 时只能部分生效，日志里只有一行提示。这两个设置都不能用于生产。
- **以 Claude Code 作为模型。** 它以网关的用户身份在服务器上运行，不在 Agent 沙箱里，只是关掉了它自己的工具。
- **重新加载防火墙。** `firewall-cmd --reload` 之类的清空操作会删掉兰亭的网络规则；之后请重启网关。

## 漏洞

请通过仓库 **Security** 标签页上 GitHub 的私下漏洞报告功能报告漏洞，不要发公开 issue。修复后的漏洞会以 [GitHub 安全公告](https://github.com/amplimit/lanting/security/advisories)的形式发布。目前已发布的全部公告：

| 公告 | 严重程度 | 发布日期 | 受影响版本 | 修复版本 | 内容 |
|---|---|---|---|---|---|
| [GHSA-wg63-9rg2-2m9p](https://github.com/amplimit/lanting/security/advisories/GHSA-wg63-9rg2-2m9p) | 严重 | 2026-12-14 | 0.3.2 至 0.3.4 | 0.3.5 | 以 Claude Code 作为模型时，消息里的 `@路径` 会让它读取服务器上的文件 |
| [GHSA-9r9q-v7xw-qgg5](https://github.com/amplimit/lanting/security/advisories/GHSA-9r9q-v7xw-qgg5) | 高 | 2026-12-14 | 0.3.4 及以前 | 0.3.5 | 多用户模式下，成员的 wake-check 脚本可以冒充任何用户 |
| [GHSA-7ccv-xq4g-jw77](https://github.com/amplimit/lanting/security/advisories/GHSA-7ccv-xq4g-jw77) | 中 | 2026-12-08 | 0.3.2 及以前 | 0.3.3 | Agent 的工具可以读写它自己的数据库 |
| [GHSA-592p-qqw4-x8x5](https://github.com/amplimit/lanting/security/advisories/GHSA-592p-qqw4-x8x5) | 中 | 2026-11-14 | 0.1.6 及以前 | 0.1.7 | Agent 的 root 映射为主机 root；工具能读取 MCP 服务器的环境变量；Agent 能创建 user namespace |
| [GHSA-4h75-6j5h-9cph](https://github.com/amplimit/lanting/security/advisories/GHSA-4h75-6j5h-9cph) | 高 | 2026-11-13 | 0.1.5 及以前 | 0.1.6 | Agent 能读取主机 `/etc/ssl/private` 下的私钥 |
| [GHSA-fmhr-69cj-jrhf](https://github.com/amplimit/lanting/security/advisories/GHSA-fmhr-69cj-jrhf) | 严重 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 一个 Agent 可以接管另一个 Agent 与网关的会话 |
| [GHSA-9w9q-m8q6-qrvx](https://github.com/amplimit/lanting/security/advisories/GHSA-9w9q-m8q6-qrvx) | 严重 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 能访问 Dashboard 服务的人可以冒充任何用户 |
| [GHSA-c957-x7w5-7m36](https://github.com/amplimit/lanting/security/advisories/GHSA-c957-x7w5-7m36) | 严重 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 网关以 root 身份跟随 Agent 控制的路径 |
| [GHSA-hmm6-8qfq-6pq7](https://github.com/amplimit/lanting/security/advisories/GHSA-hmm6-8qfq-6pq7) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | Dashboard 默认在所有网卡上监听且不要求认证 |
| [GHSA-2q8w-ww43-c2mq](https://github.com/amplimit/lanting/security/advisories/GHSA-2q8w-ww43-c2mq) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 有网络的 Agent 能访问服务器上的服务和内网 |
| [GHSA-33pg-xjg2-fv45](https://github.com/amplimit/lanting/security/advisories/GHSA-33pg-xjg2-fv45) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 任何用户都能建团队并给自己任意策略 |
| [GHSA-j7c8-5j4m-qghv](https://github.com/amplimit/lanting/security/advisories/GHSA-j7c8-5j4m-qghv) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | Agent 能通过任意渠道账号发消息，并发进别人的聊天 |
| [GHSA-4m5r-xr42-pf55](https://github.com/amplimit/lanting/security/advisories/GHSA-4m5r-xr42-pf55) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 询问其他 Agent 的权限只在 Agent 内部检查，网关不检查 |
| [GHSA-jqfh-74wx-4f3r](https://github.com/amplimit/lanting/security/advisories/GHSA-jqfh-74wx-4f3r) | 高 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | seccomp 和 Landlock 只作用于运行时的一个线程 |
| [GHSA-35vh-jwvq-p5v6](https://github.com/amplimit/lanting/security/advisories/GHSA-35vh-jwvq-p5v6) | 中 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | 一个 Agent 可以抢答另一个 Agent 待处理的请求 |
| [GHSA-667f-8w9q-mg88](https://github.com/amplimit/lanting/security/advisories/GHSA-667f-8w9q-mg88) | 低 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | seccomp 漏掉了新的挂载 API；沙箱设置失败被忽略 |
| [GHSA-6f48-994w-6rc5](https://github.com/amplimit/lanting/security/advisories/GHSA-6f48-994w-6rc5) | 低 | 2026-11-12 | 0.1.1 及以前 | 0.1.2 | Agent 选择的模型名被原样放进服务商的 URL |
| [GHSA-grvv-h8hp-gp2h](https://github.com/amplimit/lanting/security/advisories/GHSA-grvv-h8hp-gp2h) | 严重 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | wake-check 脚本在服务器上不经沙箱运行 |
| [GHSA-p866-jx2x-62qf](https://github.com/amplimit/lanting/security/advisories/GHSA-p866-jx2x-62qf) | 高 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | Agent 继承了网关的环境变量，包括 `LANTING_AGE_KEY` |
| [GHSA-25qr-7j36-73h4](https://github.com/amplimit/lanting/security/advisories/GHSA-25qr-7j36-73h4) | 高 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | Agent 所有者可以绕过其角色的策略 |
| [GHSA-3fm3-vqpw-68r5](https://github.com/amplimit/lanting/security/advisories/GHSA-3fm3-vqpw-68r5) | 高 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | 任何用户都能修改运维者的 embedding key 发往何处 |
| [GHSA-7vpq-r87r-87h5](https://github.com/amplimit/lanting/security/advisories/GHSA-7vpq-r87r-87h5) | 高 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | 身份请求头被接受自任意地址 |
| [GHSA-59wp-jv6c-7xcj](https://github.com/amplimit/lanting/security/advisories/GHSA-59wp-jv6c-7xcj) | 中 | 2026-11-11 | 0.1.0 及以前 | 0.1.1 | Agent 运行时逃出了自己的 cgroup 限制 |

发布包由 GitHub Actions 构建，每个归档都附有 SHA-256 校验值，安装脚本和 `lanting update` 都会校验。校验值只能证明下载的文件是完整的；发布包没有签名。
