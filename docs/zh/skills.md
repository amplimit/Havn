# 技能
<a id="skills"></a>

[English](../en/skills.md) | **简体中文**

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
- **在 Dashboard 中安装技能**（Agent 的**技能**页面，供其所有者使用，需开启 `permissions.can_install_skills`）：拖入或选择一个文件，或填写一个地址。文件可以是 `.md`（当作 `SKILL.md`）、`.zip` 或 `.tar.gz`，最大 25 MB。地址必须是公网的 https 地址，可以指向这样的文件，也可以是 GitHub、GitLab、Gitea 或 Forgejo 上的仓库或其中的文件夹，按其网页地址填写（`https://github.com/<owner>/<repository>/tree/<branch>/<folder>`；名称中带 `/` 的分支无法与文件夹区分）。网关下载托管方为它生成的归档，不使用 git，且只从公网地址下载。安装前会先展示其中的内容：每个 `SKILL.md` 的纯文本，以及它的文件列表；然后安装勾选的那些，内容与展示的一致，从下一条消息起生效。没有名称或描述的技能可以在那里补上。同名的技能只有在勾选后才会被替换，旧的会移到工作区的 `.archive/` 中；在那里删除的技能也是如此。兰亭没有技能商店。** 只安装你信任的技能：**技能的文本会进入 Agent 的提示词，Agent 也可能运行它的脚本，在其沙箱中，带着它的网络访问和密钥。
- **手动安装技能**：将技能目录复制到工作区的 `skills/` 中（默认为网关所属用户的 `~/.local/share/lanting/agents/<agent-id>/workspace/skills/`，位于 `workspace_root` 下），将其属主设为工作区的属主（`chown -R --reference=<workspace> <workspace>/skills/<name>`），它从下一条消息起生效。删除该目录即停用该技能；其使用次数和置顶状态会保留，待它回来时恢复，在同一目录中改名时也是如此。
- **提供给每个 Agent 的技能。** 网关的运维者把 `shared-skills/skills/` 中的技能提供给每个 Agent；该目录位于网关数据库所在的目录中（默认为 `~/.local/share/lanting/`）。可以在 Dashboard 的**技能**页面（在侧边栏中）按上述方式安装，也可以手动放入，且须所有人可读（`chmod -R a+rX`）。请修改 `shared-skills/` 中的内容，不要更换该目录本身：正在运行的 Agent 沿用启动时的那一个。每个 Agent 对该目录都只有读权限：既不会修改这些技能，也不会归档它们。若 Agent 自己也有同名的技能，则使用提供给每个 Agent 的那一个，Agent 的页面会说明这一点。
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
