# 概览

[English](../en/index.md) | **简体中文**

用于运行自主 AI Agent 的开放基础设施。单一二进制、单一 SQLite 文件、Linux 原生进程隔离。

兰亭是一个自托管服务器，运行一个网关和每个用户各自的 Agent。身份认证、网络暴露、加密密钥以及外部聊天平台集成，都由运维者自己的技术栈提供。兰亭专注于别人做得不够好的部分：内核级 Agent 隔离、类型化记忆、技能整理、凭据代理，以及易用的单一二进制部署。

<a id="key-features"></a>
## 核心特性

- **Linux 原生进程隔离** — 每个 Agent 使用 namespace + Landlock LSM + seccomp-bpf + cgroup v2。无需 Docker 守护进程，无需为每个用户准备虚拟机，开销几乎为零。
- **单一网关，多个 Agent** — 一个进程负责消息路由、渠道适配器、凭据解析、LLM 代理以及每个 Agent 的生命周期。
- **由网关代理的 LLM 调用** — Agent 进程永远看不到 API 密钥。
- **带审计记录的类型化记忆** — 事实按类别（identity / preference / project / event）分类，每条可为私有或公开，按召回新鲜度老化，并通过 supersedes 链保留完整历史。
- **技能整理** — Agent 从成功的工作流中创建技能；空闲时触发的整理器会合并技能库并使其老化。
- **渠道适配器协议** — 为外部适配器守护进程（Telegram、Lark、Discord 等）提供稳定的 HTTP + WebSocket API，核心中不含任何平台专用代码。
- **策略即数据** — 角色、配额和约束都是 JSON，在构建注册表时以及每次工具调度时强制执行。
- **单一二进制，单一目录** — 一个 `lanting` CLI、一个 SQLite 网关数据库、每个 Agent 一个 SQLite。不需要 Postgres，不需要 Redis。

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

<a id="project-structure"></a>
## 项目结构

```
crates/
  lanting-core/       共享类型：ID、消息、策略、错误
  lanting-proto/      线路协议（Agent↔网关 + 渠道适配器）
  lanting-db/         SQLite 连接池、迁移、仓储
  lanting-gateway/    网关服务：路由、认证、LLM 代理、cron
  lanting-runtime/    Agent 运行时：LLM 循环、工具、记忆、整理器
  lanting-spawner/    Agent 启动器：命名空间、cgroup、Landlock、seccomp
  lanting-init/       用于 Agent 命名空间初始化的 PID-1 垫片
  lanting-cli/        CLI：初始化，Agent/凭据/用户/团队管理
apps/
  dashboard/       Next.js Dashboard + WebChat
```

<a id="design-philosophy"></a>
## 设计理念

兰亭是**基础设施，而不是 SaaS**。判断标准：这件事是否需要内核原语、LLM 代理或每个 Agent 独立的 SQLite？如果需要，由兰亭来做；如果不需要，由运维者自行接入。

| 关注点 | 由谁负责 |
|---------|----------------|
| 用户认证 | 运维者的反向代理（Authelia、Keycloak、Cloudflare Access、Tailscale 等）；没有时使用兰亭自己的[账号](accounts.md#accounts) |
| TLS 终止 | 反向代理 |
| 向 Slack/Telegram 的出站投递 | 外部渠道适配器守护进程 |
| 美元成本 | 用量页面，按各模型配置的价格计算；开票不在兰亭的功能范围内 |
| 技能共享 | GitHub / git clone |

<a id="target-deployment"></a>
## 目标部署场景

- **个人**：一台小 VPS，网关与 Agent 部署在一起，通过 CLI 或 Dashboard 管理。
- **团队或组织**：全体用户共用一台服务器，支持单点登录或内置账号、带主管的团队层级，以及按团队配置的角色、模型 key 和预算。服务器容量取决于在用的 Agent 数量：Agent 首次使用后持续运行，并受其角色的内存、CPU 和进程数限制。见[在公司部署兰亭](deploy.md)。
- **单台服务器承载多个客户**：每个客户一个非特权 LXD 容器，各自运行独立的网关；参见 [一台服务器服务多个客户](multi-tenant.md)
- **暂不支持**：网关运行于单台服务器，使用单个 SQLite 数据库，不支持跨服务器的集群与故障切换。单台服务器容量不足时，可为各部门或客户分别部署服务器。
