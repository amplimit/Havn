# 一台服务器服务多个客户

[English](../en/multi-tenant.md) | **简体中文**

要用一台服务器服务多个客户（租户），就给每个租户一个非特权的 [LXD](https://canonical.com/lxd) 系统容器，在里面各装一个独立的 Havn 网关。这样每个租户都有自己的网关、Agent、凭据、用户和数据。内核以及主机的 CPU、内存、磁盘和网络仍然是共享的。

测试过的内容（Havn v0.1.3、LXD 6.10、Ubuntu 24.04）：[创建租户](#create-a-tenant)里的容器选项，在容器里按 README 安装、systemd 服务、Dashboard 和完整的验收探测，两个租户之间的隔离，以及接在 `lxdbr0` 上的网卡的端口隔离。那次测试里，租户通过 macvlan 网卡上网，`lxdbr0` 网卡用的是静态地址，所以[准备主机](#prepare-the-host)里 `lxdbr0` 的 DHCP、NAT 和防火墙步骤没有实际用到，[进一步加固](#further-hardening-not-tested-with-havn)里的内容也都没有测试。

<a id="why-not-something-else"></a>
## 为什么不用别的方式

- **直接在主机上跑多个网关**：不支持。所有网关用同一个 cgroup 根 `/sys/fs/cgroup/havn` 和同一条 `HAVN-AGENT-EGRESS` 防火墙链，所以主机上已经有一个隔离 Agent 的网关在运行时，另一个隔离 Agent 的网关会拒绝启动。
- **Docker**：在普通容器里，Havn 无法创建 Agent 沙箱。加 `--privileged` 可以，但这会把主机的设备和全部内核能力交给容器，于是逃出一个租户的 Agent 沙箱就等于拿下整台服务器。Docker 还会隐藏 securityfs，`havn doctor` 无法确认 Landlock。
- **非特权 LXD 容器**：容器里的 root 在主机上只是一个普通 uid；开启 `security.nesting` 后，Havn 可以在容器里建自己的沙箱。即使有 Agent 逃出了 Havn 的沙箱，也仍然被限制在它所属租户的容器里。

<a id="prepare-the-host"></a>
## 准备主机

用一台只跑租户容器的服务器。同一台主机上的其他服务，尤其是 Docker，会干扰容器网络，也会扩大一个被攻破的租户能触及的范围。

```bash
sudo snap install lxd --channel=6/stable
sudo lxd init --minimal
```

`lxd init --minimal` 会创建网桥 `lxdbr0`，它给容器分配地址，并把容器的流量 NAT 到互联网。

租户容器里的 root 不受 Havn 的 Agent 出站规则约束。它能通过 `lxdbr0` 地址访问主机自己的服务（sshd、LXD 的 DNS 和 DHCP、任何代理监听端口），也能访问云服务商的元数据地址，以及主机能路由到的任何内网。全新安装的 Ubuntu 上 UFW 默认没开，即便如此也要运行主机防火墙：像 LXD [防火墙指南](https://canonical.com/lxd/docs/latest/howto/network_bridge_firewalld/)里那套限制性的 UFW 规则一样，只允许客户机访问主机的 DHCP 和 DNS，并屏蔽其他租户不该访问的一切。

<a id="create-a-tenant"></a>
## 创建租户

把 `acme` 换成租户的名字：

```bash
lxc init ubuntu:24.04 acme -c security.nesting=true -c security.idmap.isolated=true -c security.idmap.size=1000000
lxc config device add acme eth0 nic network=lxdbr0 name=eth0 security.port_isolation=true
lxc start acme
```

- `security.nesting=true` 放宽容器对在新 namespace 里挂载 `/proc` 和 `/sys` 的限制，Havn 的 Agent 沙箱需要这样做。
- `security.idmap.isolated=true` 给这个租户一段自己的主机 uid。不开的话，所有容器都映射到同一段主机 uid，逃出一个容器的进程就会拥有其他容器的文件。
- `security.idmap.size=1000000` 把这段范围从 65536 个 id 扩大到一百万个。每个 Agent 以自己的 uid 运行，取自容器映射的 65535 以上那部分 id 的上半段；只有 65536 个 id 的容器里，Agent 无法启动。LXD 默认分配的十亿个主机 id 大约够一千个这样的租户。没带这个选项创建的租户，可以用 `lxc config set acme security.idmap.size=1000000` 加上并重启，重启时 LXD 会把容器的文件迁移到新的范围。网关会把 Agent 用的范围以 `havn-agents` 的名义记进容器的 `/etc/subuid` 和 `/etc/subgid`，所以 `useradd` 不会把 Agent 正在用的从属 id 分给容器里的用户。
- `security.port_isolation=true` 阻止这个容器和网桥上其他隔离容器之间的直接通信。它只拦截两个隔离端口之间的流量，所以**每个**租户都要设：没设的租户仍然能访问其他所有租户，也能被它们访问。

然后进入容器的 shell（`lxc exec acme -- bash`），像在独立服务器上一样按[快速开始](install.md#quick-start)和[在 systemd 下运行](install.md#run-under-systemd)操作，使用这个租户自己的口令（`HAVN_AGE_KEY`）和 LLM 凭据。`havn setup` 可能会报告嵌套 user namespace 检查失败；这只影响工作负载需要嵌套 user namespace 的能力包，比如基于 Chromium 的浏览器包，它们还需要在网关配置里加 `[seccomp] allow_extra = ["user_namespaces"]`。

网关和 Dashboard 都监听容器内的 127.0.0.1，所以默认情况下从容器外都访问不到。

<a id="check-a-tenant"></a>
## 检查租户

```bash
lxc exec acme -- havn doctor                      # no failures, Landlock enabled
lxc exec acme -- cat /proc/self/uid_map           # a host range no other tenant has
bridge -d link show master lxdbr0 | grep -c 'isolated on'   # one per running tenant
```

通过 `lxc exec` 运行时，`havn doctor` 还会提示那个 shell 里没有设置 `HAVN_AGE_KEY`；systemd 服务会从 `/etc/havn/havn.env` 读取它。

<a id="remove-a-tenant"></a>
## 删除租户

```bash
lxc delete --force acme
```

这会删除容器，连同其中的网关数据库、凭据和 Agent 工作区。

<a id="further-hardening-not-tested-with-havn"></a>
## 进一步加固（未用 Havn 测试）

- **资源限制。** 不设限制的话，一个租户的 Agent 可能耗尽主机的内存、CPU 或磁盘，影响所有租户。按租户的 Agent 规模设置容器限制，比如 `lxc config set acme limits.memory=4GiB limits.cpu=2 limits.processes=2000`。`lxd init --minimal` 创建的 `dir` 存储池无法限制磁盘用量；要限制，就用 zfs 或 btrfs 存储池，并给根磁盘设置 `size`。
- **地址伪造。** 端口隔离挡不住一个租户里的 root 向主机冒充另一个租户的 IP 或 MAC 地址。给网卡加上 `security.ipv4_filtering=true security.ipv6_filtering=true`，这同时会开启 MAC 过滤。
- **经主机转发的流量。** 租户可以经主机的 `lxdbr0` 地址把数据包发给另一个租户，端口隔离管不到这一点。在主机防火墙里丢弃从 `lxdbr0` 转发回 `lxdbr0` 的流量。
- **默认隔离。** 把这些选项设在默认 profile 上（`lxc profile set default security.nesting=true security.idmap.isolated=true security.idmap.size=1000000` 和 `lxc profile device set default eth0 security.port_isolation=true`），可以避免漏设选项的租户处于敞开状态。用上面那行 `lxc config device add ... eth0` 创建的租户有自己的 `eth0`，会覆盖 profile 里的设置，所以那一行本身也要带上这个选项。
- **Dashboard 访问。** 除非租户开启了[账号](accounts.md#accounts)，否则 Dashboard 不要求登录。要让租户能访问它，添加一个只监听主机回环地址的代理设备，比如 `lxc config device add acme dash proxy listen=tcp:127.0.0.1:3101 connect=tcp:127.0.0.1:3000`，再让主机上一个带身份认证的反向代理指向这个端口（代理必须发送什么，见[账号文档](accounts.md#multi-user-mode-behind-an-sso-proxy)）。代理设备是从容器内的 127.0.0.1 连接网关的 Dashboard 的，所以容器里的 `trust_header.allowed_proxies` 应为 `["127.0.0.1/32"]`，而不是主机上反向代理的地址。同样的原因，绝不要监听 `0.0.0.0` 或 `lxdbr0` 地址：任何能访问那个端口的人都会被当成受信任的代理。
