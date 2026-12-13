import type { Dictionary } from "@/messages";

const widgets = {
  confirm: {
    typeToConfirm: "输入 <code>{name}</code> 以确认。",
    cancel: "取消",
  },
  setup: {
    title: "开始使用",
    intro: "开始第一次聊天前有三步。已完成的步骤会打勾。",
    introOptional: "开始第一次聊天前有三步，另有一步可选。已完成的步骤会打勾。",
    done: "（已完成）",
    toDo: "（待完成）",
    key: {
      title: "添加 LLM 提供商 API 密钥",
      action: "添加 API 密钥",
      body: "你添加的 API 密钥归你所有。如需共享，由团队管理员把它添加到团队的凭据中；之后成员的个人 Agent 和团队的 Agent 都可以使用。",
      noneForDefault: "你的 Agent 可用的 API 密钥中，没有 <strong>{provider}</strong> 的，而它是默认模型 {model} 的提供商。",
    },
    model: {
      title: "列出模型",
      action: "添加模型",
      editable:
        "Agent 使用以 <code>provider:model</code> 形式列出的模型，例如 <code>openrouter:deepseek/deepseek-v4.1-flash-1017</code>。",
      operator: "模型由运维者在网关的 config.toml 中列出。",
    },
    agent: {
      title: "创建 Agent",
      action: "新建 Agent",
      body: "每个 Agent 都有自己的工作区，并可在这里聊天。",
    },
    search: {
      title: "可选：让 Agent 搜索网页",
      action: "添加搜索 API 密钥",
      backend: "Agent 通过 {backend} 搜索。",
      none: "把 Brave、Tavily 或 Exa 的 API 密钥添加为网页搜索 API 密钥；如果只有 OpenRouter API 密钥和 <code>openrouter:</code> 模型，Agent 会通过 OpenRouter 搜索。",
    },
  },
  sheet: {
    close: "关闭",
    done: "完成",
  },
  markdown: {
    copy: "复制",
    copied: "已复制",
    copyCode: "复制代码",
    noPage: "还没有这个名称的页面",
    footnotes: "脚注",
    backToReference: "返回引用 {reference}",
    backToReferenceAgain: "返回引用 {reference}-{again}",
  },
  skeleton: {
    loading: "加载中…",
  },
} as const satisfies Dictionary["widgets"];

export default widgets;
