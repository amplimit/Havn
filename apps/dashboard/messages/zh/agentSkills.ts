import type { Dictionary } from "@/messages";

const agentSkills = {
  back: "← 返回聊天",
  title: "技能与整理器日志",
  intro: "Agent 可用的技能，以及整理器合并或归档过哪些技能的历史。",
  loading: "加载中…",
  pinStopped: "请先启动 Agent 再更改置顶：skills_index 只允许单一写入者。",
  neverStarted: {
    title: "Agent 从未启动过",
    body: "Agent 首次运行时会为技能建立索引。启动 Agent 后再回来查看。",
  },
  remove: {
    label: "移除",
    labelOf: "移除 {name}",
    title: "移除这个技能吗？",
    body: "skills/{dir}/ 会移到工作区的 .archive/。从下一条消息起，Agent 不再使用它。",
    action: "移除",
  },
  problems: {
    heading: "未启用 <muted>（{count}）</muted>",
    body: "这些目录里的技能没有启用。按所说的修好，或者管理员的规则放行之后，从下一条消息起生效。",
  },
  active: {
    heading: "活跃技能 <muted>（{count}）</muted>",
    empty: "没有安装任何技能。",
    used: "已使用 {count} 次",
    lastUsed: "最近：{date}",
    pin: "置顶",
    unpin: "取消置顶",
    pinTitle: "标记为关键技能：整理器会跳过它。",
    unpinTitle: "让整理器重新考虑这个技能。",
  },
  archived: {
    heading: "已归档（审计） <muted>（{count}）</muted>",
    body: "整理器已停用的技能。文件已移到<code>.archive/</code>；记录仍然保留，以便查看这条轨迹。",
  },
  curator: {
    heading: "整理器日志 <muted>（{count}）</muted>",
    empty: "整理器还没有为这个 Agent 运行过。它每 7 天运行一次，前提是 Agent 已空闲至少 2 小时。",
    size: "{size} 字节",
  },
  sources: {
    bundled: "管理员提供",
    bundledTitle: "管理员给所有 Agent 的技能，Agent 只能读取",
    workspace: "工作区",
    workspaceTitle: "安装在这个工作区中",
  },
  pinned: "已置顶",
  pinnedTitle: "已置顶：整理器不会归档或合并这个技能",
} as const satisfies Dictionary["agentSkills"];

export default agentSkills;
