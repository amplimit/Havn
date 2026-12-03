import type { Dictionary } from "@/messages";

const home = {
  title: "你的 Agent",
  intro: "选择一个 Agent 与它聊天。每个 Agent 都有自己的记忆、文件和技能；它的设置决定它能做什么。",
  newAgent: "新建 Agent",
  noAgents: "还没有 Agent",
  settings: "设置",
  chat: "聊天",
  status: {
    live: "在线",
    starting: "启动中…",
    error: "出错",
    created: "已创建",
    paused: "已暂停",
    stopped: "已停止",
  },
} as const satisfies Dictionary["home"];

export default home;
