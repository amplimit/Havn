import type { Dictionary } from "@/messages";

const agentsNew = {
  title: "新建 Agent",
  intro:
    "选择名称和模型。Agent 会自动获得自己的工作区、三个初始文件（SOUL / USER / HEARTBEAT）以及一个 Web 聊天渠道绑定。",
  name: {
    label: "Agent 名称",
    hint: "在你的账号内必须唯一。建议使用小写字母和连字符。",
  },
  team: {
    label: "团队",
    none: "无（个人 Agent）",
    limitReached: "{name}（已达 Agent 数量上限）",
    hint: "个人 Agent 可以使用你的 API 密钥以及你所在所有团队的 API 密钥。团队 Agent 使用你的和该团队的 API 密钥，以你在该团队中的角色运行，并计入你的角色在该团队的 Agent 数量上限。",
  },
  model: {
    label: "模型",
    gatewayDefault: "网关默认",
    gatewayDefaultNamed: "网关默认（{model}）",
    labelled: "{label}（{id}）",
    noModels: "网关还没有列出任何模型，因此 Agent 无法聊天。请先<link>添加一个</link>。",
    noKeyTeam:
      "没有 <strong>{provider}</strong> 的 API 密钥能供这个 Agent 使用，因此它暂时无法聊天。<link>添加你自己的 API 密钥</link>，或请团队管理员在团队的凭据中添加一个。",
    noKeyPersonal:
      "没有 <strong>{provider}</strong> 的 API 密钥能供这个 Agent 使用，因此它暂时无法聊天。<link>添加你自己的 API 密钥</link>，或请团队管理员为你所在的某个团队添加一个。",
  },
  cancel: "取消",
  creating: "创建中…",
  create: "创建 Agent",
} as const satisfies Dictionary["agentsNew"];

export default agentsNew;
