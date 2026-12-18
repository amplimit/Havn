<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/lockup-zh-on-dark.svg">
    <img src="assets/lockup-zh-color.svg" alt="兰亭" height="56">
  </picture>
</h1>

[![Release](https://img.shields.io/github/v/release/amplimit/lanting?sort=semver)](https://github.com/amplimit/lanting/releases/latest)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](../LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100%2B-orange.svg?logo=rust)](../rust-toolchain.toml)
[![Platform](https://img.shields.io/badge/platform-linux-lightgrey.svg?logo=linux&logoColor=white)](zh/index.md#key-features)
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/amplimit/lanting)

[English](../README.md) | **简体中文**

兰亭（Lanting）在 0.3.8 及之前的版本中名为 Havn。

> 本文是 [README.md](../README.md) 的简体中文翻译，如有出入以英文版为准。

用于运行自主 AI Agent 的开放基础设施。单一二进制、单一 SQLite 文件、Linux 原生进程隔离。

兰亭是一个自托管服务器，运行一个网关和每个用户各自的 Agent。身份认证、网络暴露、加密密钥以及外部聊天平台集成，都由运维者自己的技术栈提供。兰亭专注于别人做得不够好的部分：内核级 Agent 隔离、类型化记忆、技能整理、凭据代理，以及易用的单一二进制部署。

## 核心特性

- **Linux 原生进程隔离** — 每个 Agent 使用 namespace + Landlock LSM + seccomp-bpf + cgroup v2。无需 Docker 守护进程，无需为每个用户准备虚拟机，开销几乎为零。
- **单一网关，多个 Agent** — 一个进程负责消息路由、渠道适配器、凭据解析、LLM 代理以及每个 Agent 的生命周期。
- **由网关代理的 LLM 调用** — Agent 进程永远看不到 API 密钥。
- **带审计记录的类型化记忆** — 事实按类别（identity / preference / project / event）分类，每条可为私有或公开，按召回新鲜度老化，并通过 supersedes 链保留完整历史。
- **技能整理** — Agent 从成功的工作流中创建技能；空闲时触发的整理器会合并技能库并使其老化。
- **渠道适配器协议** — 为外部适配器守护进程（Telegram、Lark、Discord 等）提供稳定的 HTTP + WebSocket API，核心中不含任何平台专用代码。
- **策略即数据** — 角色、配额和约束都是 JSON，在构建注册表时以及每次工具调度时强制执行。
- **单一二进制，单一目录** — 一个 `lanting` CLI、一个 SQLite 网关数据库、每个 Agent 一个 SQLite。不需要 Postgres，不需要 Redis。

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

然后进行配置并启动。Agent 隔离（namespaces + cgroup v2）要求网关以 root 运行，可以在 root shell 中运行，也可以通过 [systemd unit](zh/install.md#run-under-systemd) 运行；否则网关会拒绝启动，而不是在无隔离的情况下运行 Agent。`lanting doctor` 会报告缺少什么（cgroup slice、网络工具、Landlock）。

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

<a id="documentation"></a>
## 文档

也可以在 [amplimit.github.io/lanting/zh](https://amplimit.github.io/lanting/zh/) 阅读，支持搜索。

- [概览](zh/index.md)：兰亭是什么、怎样构成、适合谁。
- [在公司部署兰亭](zh/deploy.md)：给 IT 的最短路径：一台服务器、登录、人员与团队、备份、升级。
- [安装与升级](zh/install.md)：环境要求、安装、systemd、升级、备份与恢复、从源码构建。
- [配置](zh/configuration.md)：配置文件、哪些修改即时生效、网页搜索与网页读取。
- [模型](zh/models.md)：Agent 可用的模型、价格、思考、端点、本地模型、Claude Code。
- [账号与多用户模式](zh/accounts.md)：账号登录、团队与角色，或放在单点登录代理后面。
- [安全模型](zh/security.md)：Agent 如何隔离，哪些内容会离开主机。
- [安全白皮书](zh/whitepaper.md)：写给决定兰亭能否存放公司数据的人：它保护什么、谁能看到什么、管不到哪里。
- [策略与工具钩子](zh/policy.md)：Agent 能做什么，按角色和按 Agent 设置，以及工具调用钩子。
- [工具密钥](zh/secrets.md)：Agent 的工具使用但看不到的密钥。
- [MCP 服务器](zh/mcp.md)：本地与远程 MCP 服务器及其设置页。
- [技能](zh/skills.md)：Agent 编写和使用的技能，以及如何整理。
- [记忆](zh/memory.md)：主题页，以及记忆如何沉淀。
- [心跳、定时任务与 Webhook](zh/automation.md)：Agent 主动行动：心跳、定时任务、时区、Webhook。
- [Dashboard](zh/dashboard.md)：Web 控制台、用量、指标，以及浏览工作区。
- [对话](zh/chats.md)：对话如何运作：多个聊天、编辑与分支、标题、语言、带按钮的问题、他人对话中的工具。
- [语音、视频与图片](zh/media.md)：聊天中的语音消息、视频和图片。
- [聊天渠道](zh/channels.md)：Telegram、飞书和 Discord 适配器，聊天命令、邀请码、群聊、谁能联系机器人。
- [子 Agent 与询问其他 Agent](zh/subagents.md)：子 Agent，以及 Agent 询问所有者的其他 Agent。
- [询问其他人](zh/people.md)：人通过各自的 Agent 互相联系，以及谁付钱。
- [任务与通知](zh/tasks.md)：把事情交给同团队的人、提醒与通知。
- [能力包](zh/packs.md)：核心之外的补充：浏览器、语义搜索、视频。
- [一台服务器服务多个客户](zh/multi-tenant.md)：每个租户一个 LXD 容器，各自运行独立的网关。

<a id="contributing"></a>
## 贡献

欢迎提交 Pull Request。在你的 Pull Request 合并之前，请签署[贡献者许可协议](../CLA.md)，只需签署一次，方法是在 Pull Request 中评论：

    I have read the CLA and I sign it.

Pull Request 上的 `cla` 检查会显示其发起者、提交作者和共同作者（按其 GitHub noreply 地址）是否都已签署；提交的作者邮箱必须关联到某个 GitHub 账号才算数。它无法从 GitHub 判断的情况（没有关联账号的作者、其他共同作者、以所有者或机器人名义、但并非由该账号以提交者身份签名的提交，例如所有者的 "Update branch" 合并）会被列出，由所有者手动核对。属于 AI 助手的共同作者（以 `noreply@anthropic.com` 地址识别的 Claude，以及 GitHub 标记为机器人的账号，例如 Copilot）无需签署：它们产出的内容属于提交者本人贡献的一部分，由提交者依协议对其负责；其他助手交由所有者判断。签署记录保存在 `cla-signatures` 分支上，并注明所签协议的版本。该协议让兰亭的版权持有者除 AGPL 外，也能以其他条款提供它；你保留对自己贡献的版权。

<a id="license"></a>
## 许可证

Copyright 2025-2026 Steven Chen, carrying on business as Amplimit

基于 GNU Affero 通用公共许可证第 3 版授权，且仅限该版本（`AGPL-3.0-only`）。详情见 [LICENSE](../LICENSE)。兰亭 0.2.17 及更早的发布版采用 Apache License 2.0，并将保持不变。

简而言之（以许可证原文为准）：按发布时的原样运行兰亭，对你没有任何要求。如果你修改了它并让他人通过网络使用，AGPL 要求你向这些人提供你修改后版本的源代码（第 13 节）。传递（convey）兰亭，无论是否修改，都适用第 4 至 6 节：一并传递许可证和各项声明，随任何二进制文件提供源代码（或获取源代码的途径），对于修改后的版本，还要附上说明它已被修改及修改时间的声明。

Dashboard 的侧边栏和聊天中 `/help` 的回复会链接到兰亭的源代码：即构建时所用的 `LANTING_SOURCE_URL`，未设置时为仓库中其版本对应的标签（`Cargo.toml` 和 `apps/dashboard/package.json` 中的 `repository`），也就是某个发布版的源代码。构建修改过的兰亭时，要在 `cargo build` 和 Dashboard 的 `npm run build` 的环境中都把 `LANTING_SOURCE_URL` 设为它所运行的源代码。

上文的渠道适配器和能力包是独立的程序，它们通过兰亭的渠道协议与之通信，或作为工具运行，并采用各自的许可证（Apache-2.0）。

每个发布版 tarball 都附带 `LICENSE` 和 `THIRD-PARTY-NOTICES.txt`：其中包括构建其二进制文件所用的 Rust crate 的许可证（以及其中部分 crate 打包的文件和数据，例如 hayro 的 PDF 字体、CMap、字形名称和字体度量），与之静态链接的组件的许可证（Rust 标准库，以及按 zig 的构建方式得到的 musl libc 和 LLVM 的 libunwind），以及 `lanting-gateway` 内嵌的 Dashboard 所用 npm 包的许可证，连同 Next.js 内置（vendor）的那些包和随之发布的 Tailwind CSS。发布构建使用 [cargo-about](https://github.com/EmbarkStudios/cargo-about) 和 `contrib/notices/` 生成这些声明；当某个依赖采用 `deny.toml` 不允许的许可证，或 `contrib/notices/about.toml` 中的列表与之不一致时，构建失败。`install.sh` 会把这两个文件放到 `/usr/local/share/doc/lanting`（与二进制文件所在的前缀相邻）；`lanting update` 只替换二进制文件。
