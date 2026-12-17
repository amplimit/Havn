# 安全白皮书

[English](../en/whitepaper.md) | **简体中文**

本文写给决定 Havn 能否存放公司数据的人。它只写 Havn 现在做到了什么，不写计划，也写明它管不到哪里。细节见[安全模型](security.md)及其链接的页面。

## Havn 是什么

Havn 在公司自己的服务器上，为公司里的人运行 AI Agent。每个人有自己的 Agent，在 Web 版 Dashboard 或聊天软件里和它对话；Agent 可以使用工具：在沙箱里运行命令、读写自己工作区里的文件、搜索网页、使用 MCP 服务器。一个进程，也就是网关，保管数据库、模型 key 和所有人的账号，并在同一台机器上把每个 Agent 作为隔离的进程启动。

## 数据在哪里，什么会离开服务器

Havn 保存的一切都在服务器上：网关的数据库（账号、团队、策略、加密后的 key、审计日志），每个 Agent 各一个数据库（它的聊天和记忆），以及每个 Agent 的工作区文件。不会有任何东西发给我们；Havn 没有遥测。

会离开服务器的，只有下面这些，而且只在你允许的范围内：

- **模型调用**会发给你配置的服务商，带上它需要的对话内容。如果用的是你自己网络里的模型服务器，就完全不出去。见[模型](models.md)。
- **网页搜索的查询词**会发给搜索后端，**Agent 读取的网页**会从对应网站抓取。两者都可以按角色关闭（`can_search_web`、`can_fetch_web`）。
- **Agent 自己的网络访问**可以关闭、限定在你允许的域名，或者开放到公网，按 Agent 设置，且不超出其角色。
- **聊天软件**（Telegram、飞书、Discord）经由你运行的适配器，传递使用它们的人的消息。
- 网关每天向 GitHub 查询一次是否有新版本；设置 `update_check = false` 可以关闭。

## 谁能进来

- **登录。** Dashboard 要求每个人登录：要么用 Havn 自带的账号，要么通过代理接你们的单点登录，二者不能同时开启。账号密码至少 12 个字符，以 Argon2id 哈希保存；没有人能自行注册，也没有人能看到或设置别人的密码；连续输错密码会被放慢。使用单点登录时，Havn 只接受你列出的代理地址发来的用户请求头。见[账号与多用户模式](accounts.md)。
- **网络。** 网关只监听本机回环地址。Dashboard 经带证书的反向代理对外；网关的 API 不要求登录，只留在本机。浏览器连接会按来源白名单检查。
- **主机。** 在服务器上有 root 权限的人可以做任何事，包括读取数据库。请把服务器的 shell 权限当作 Havn 全部数据的访问权限来对待。

## 谁能看到什么

- **每个人的 Agent 只属于自己。** 他们的聊天、记忆、文件和密钥只有自己能看到。管理网关的运维者在 Dashboard 上没有任何办法读取这些内容，团队管理员也没有。
- **角色决定 Agent 能做什么**：能用哪些工具、网络、模型，每天能用多少 token。Agent 自己的设置只能在所有者角色的范围内收紧。见[策略](policy.md)。
- **别人和 Agent 对话时**（在群里，或通过机器人），只能得到所有者允许的内容：读取所有者文件或记忆的工具会先问所有者，每次都问，或按所有者的设置处理。关于所有者的事实默认是私有的，除非所有者把它设为公开。见[对话](chats.md#tools-in-other-peoples-conversations)和[记忆](memory.md)。
- **人与人通过 Agent 互相询问时**：被问的人能看到自己的 Agent 准备好的答复，并决定发不发。Agent 替所有者往下转问时，每个问题都要所有者发出。只有在同一团队、或经运维者打通的人之间才能互相联系。见[询问其他人](people.md)。

## Agent 之间如何隔离

每个 Agent 都是一个独立的进程，由 Linux 内核约束：

- **Namespace**：有自己的进程、挂载、网络和用户 id。它以一个专属的主机用户 id 运行，绝不是 root，也没有任何 capability。
- **Landlock**：只能读写自己的工作区和为它挂载的内容；主机上只能只读地看到已安装的程序，以及这些程序需要的少数配置目录。在不支持 Landlock 的内核上，Agent 不会启动。
- **seccomp**：Agent 用不到的系统调用，以及创建 user namespace，都会被拒绝。
- **cgroup**：按角色限制每个 Agent 的内存、CPU 和进程数。
- **网络**：发往服务器本身、其他 Agent、私有地址和链路本地地址（包括云元数据地址）的流量，会在其他任何防火墙规则之前被丢弃。经由出站代理时，Agent 只能访问允许的域名，遇到新域名会先问所有者。

工具运行的每条命令都有自己嵌套的沙箱，因此读不到 Agent 的 MCP 服务器的内存和环境变量。见[安全模型](security.md)。

## Key 与密钥

- **模型 key** 用 [age](https://age-encryption.org/) 以 `HAVN_AGE_KEY` 加密保存，只在网关内存中解密。Agent 永远看不到它们：所有模型调用都由网关代为发出。
- **工具用的密钥**（比如 GitHub token、MCP 服务器需要的 API key）由 Agent 的所有者设置，同样加密保存；工具输出里出现的密钥值，在模型或任何人看到之前都会被替换掉。密钥还可以设为受保护：它根本不进入 Agent，而是由出站代理在发往对应主机的请求里填进去。见[工具密钥](secrets.md)。
- **备份**里不包含 `HAVN_AGE_KEY`；请把它和备份分开保存。

## 费用与滥用

Token 上限由网关在调用发出之前执行：按 key、按共用 key 的每个人、按角色给每个 Agent 的每日额度。并行调用也不会超支。人与人通过 Agent 互相询问时，Agent 的花费算在最初发问的人头上。见[用量](dashboard.md#usage)。

## 审计日志

网关会记录谁在什么时候做了什么：登录与登录失败，账号、团队、角色、策略、key 和密钥的变更，审批，人与人之间的请求，等等。它记录的是发生了什么，不是聊天内容。每个人能看到自己的记录；角色允许时，团队管理员能看到本团队的记录。

## 它防不住什么

- **模型被说动。** Agent 读到的网页或收到的消息，可能在其工具和网络允许的范围内把它带偏。Havn 限制了这种情况能触及的范围（角色、网络、审批、不让密钥进入 Agent）；工具调用钩子只是护栏，不是安全边界。
- **共享的内核。** Agent 共用服务器的内核，内核漏洞可能让某个 Agent 逃出沙箱。请保持内核更新。服务不同的客户时，给每个客户单独的容器或服务器，见[一台服务器服务多个客户](multi-tenant.md)。
- **服务器的 root 权限，以及泄露的适配器 token。** root 可以做任何事；聊天适配器的 token 可以冒充它的任何发送者。请像保护服务器本身一样保护这两样。
- **经由搜索和网页读取流出的内容**，在这两项被允许的情况下（见上文）。

## 漏洞

请通过仓库 **Security** 标签页上 GitHub 的私下漏洞报告功能报告漏洞，不要发公开 issue。修复后的漏洞会以 GitHub 安全公告的形式发布，写明受影响的版本和修复方式：

| 公告 | 严重程度 | 发布日期 | 内容 |
|---|---|---|---|
| [GHSA-wg63-9rg2-2m9p](https://github.com/amplimit/Havn/security/advisories/GHSA-wg63-9rg2-2m9p) | 严重 | 2026-12-14 | 以 Claude Code 作为模型时，消息里的 `@路径` 会让它读取服务器上的文件 |
| [GHSA-9r9q-v7xw-qgg5](https://github.com/amplimit/Havn/security/advisories/GHSA-9r9q-v7xw-qgg5) | 高 | 2026-12-14 | 多用户模式下，成员的 wake-check 脚本可以冒充其他用户 |
| [GHSA-7ccv-xq4g-jw77](https://github.com/amplimit/Havn/security/advisories/GHSA-7ccv-xq4g-jw77) | 中 | 2026-12-08 | Agent 的工具可以读写它自己的数据库 |
| [GHSA-592p-qqw4-x8x5](https://github.com/amplimit/Havn/security/advisories/GHSA-592p-qqw4-x8x5) | 中 | 2026-11-14 | Agent 的 root 映射为主机 root；工具能读取 MCP 服务器的环境变量；Agent 能创建 user namespace |
| [GHSA-4h75-6j5h-9cph](https://github.com/amplimit/Havn/security/advisories/GHSA-4h75-6j5h-9cph) | 高 | 2026-11-13 | Agent 能读取主机 `/etc/ssl/private` 下的私钥 |
| [GHSA-jqfh-74wx-4f3r](https://github.com/amplimit/Havn/security/advisories/GHSA-jqfh-74wx-4f3r) | 高 | 2026-11-12 | seccomp 过滤和 Landlock 只作用于运行时的一个线程 |
| [GHSA-667f-8w9q-mg88](https://github.com/amplimit/Havn/security/advisories/GHSA-667f-8w9q-mg88) | 低 | 2026-11-12 | seccomp 漏掉了新的挂载 API；沙箱设置失败被忽略 |
| [GHSA-35vh-jwvq-p5v6](https://github.com/amplimit/Havn/security/advisories/GHSA-35vh-jwvq-p5v6) | 中 | 2026-11-12 | 一个已连接的 Agent 可以抢答另一个 Agent 待处理的请求 |

发布包由 GitHub Actions 从打了 tag 的源码构建，每个归档都附有 SHA-256 校验值；安装脚本和 `havn update` 都会校验。
