import type { Dictionary } from "@/messages";

const settings = {
  title: "网关设置",
  intro: "整个网关的设置。除登录外，都保存在它的 config.toml 中。",
  setInConfig: "只有网关的运维者可以更改此项；启用 trust_header 时，在 config.toml 中设置。",
  tasks: {
    title: "任务",
    body: "大家可以在「任务」页面把事情交给同一团队的人，对方回复之前会在聊天软件里一直被提醒。关闭后页面隐藏、不再提醒，已有的内容保留。写入 <code>[tasks] enabled</code>。",
    toggle: "允许大家互相交代任务",
  },
  browse: {
    title: "浏览工作区",
    body: "开启时，每个 Agent 的所有者都可以在 Dashboard 中以只读方式浏览它的工作区，除非所有者为该 Agent 关闭此功能。关闭时，任何 Agent 的工作区都无法浏览。写入 <code>[workspace] browse</code>。",
    toggle: "允许所有者浏览其 Agent 的工作区",
  },
  protect: {
    title: "受保护的密钥",
    body: "开启时，每个 Agent 对它的每个密钥只持有占位符，永远不持有值。出站代理只在发往该密钥所绑定主机的 HTTPS 请求中填入值，因此密钥只能经由代理、并且只在那里生效；任何所有者都不能为某个 Agent 关闭它。关闭时，由每个所有者为自己的 Agent 决定。Agent 在下次启动时生效。写入 <code>[secrets] protect</code>。",
    unavailable: "这个网关上没有运行出站代理，或者出站代理没有 CA：受保护的密钥在这里无法到达任何主机。",
    toggle: "保护每个 Agent 的密钥",
  },
  dreaming: {
    title: "记忆沉淀",
    body: "对于所有者没有在 Agent 设置页面上另行设置的 Agent：每个 Agent 多久把它保存的关于所有者的内容与所有者本人的聊天核对一次，以及开始前要等待多久没有新消息。一次沉淀使用 Agent 的模型运行，且只在所有者自上一次沉淀以来发过消息时才运行。写入 <code>[dreaming]</code>。",
    howOften: "频率",
    idle: "无新消息多久后（分钟）",
    idleInvalid: "等待时长须为整数分钟。",
    never: "从不",
    everyDay: "每天",
    everyThreeDays: "每 3 天",
    everyWeek: "每周",
    everyHours: "每 {hours, number} 小时",
    saving: "保存中…",
    save: "保存",
    saved: "已保存",
  },
} as const satisfies Dictionary["settings"];

export default settings;
