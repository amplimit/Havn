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
  restore: {
    title: "要还原文件吗？",
    body: "将被替换的回复改过工作区里的这些文件。还原之后可以在这里撤销；已发出的消息和工作区以外的改动不会撤回。",
    added: "新增",
    changed: "修改",
    deleted: "删除",
    notKept: "无法还原：文件太大，或工作区内容太多，没有保存下来。",
    blocked: "无法还原：原来的位置被别的东西占用。",
    moved: "它比这条回复更早，可能是从没有跟踪的文件夹移过来的。",
    uncertain: "当时还有别的任务在运行，可能是它改的。",
    between: "在这些回复之间，别处也改过它。",
    since: "在这些回复之后又改过。",
    cancel: "取消",
    keep: "保留现状",
    restore: "还原 {count} 个",
    restored: "已还原 {count} 个文件：{files}",
    undo: "撤销",
    undoing: "撤销中…",
    undone: "{count} 个文件已恢复到还原之前的样子。",
    skipped: "以下文件没有撤销，因为之后又有变化或无法写入：{files}",
    undoRest: "撤销其余文件",
    refused: "没有还原任何文件，因为这些文件期间又有变化或无法写入：{files}。请重新选择。",
    more: "另有 {count} 个文件也改过，这里没有列出，会保持现状。",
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
