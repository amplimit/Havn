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
  install: {
    heading: "安装技能",
    choose: "选择文件",
    drop: "或把文件拖到这里：.md、.zip 或 .tar.gz",
    address: "技能的地址",
    addressPlaceholder: "https://github.com/owner/repository/tree/main/skill",
    look: "查看",
    looking: "读取中…",
    hint: "可以是 GitHub、GitLab、Gitea 或 Forgejo 上的公开仓库、其中的某个目录，或者上述文件的链接。你看过之后才会安装。",
    oneFile: "一次只能选一个文件；多个技能请打包成一个 .zip。",
    tooLarge: "文件不能超过 {size} MB。",
    done: "已安装，从下一条消息起可用：{names}",
    titleOne: "安装这个技能吗？",
    title: "其中有 {count} 个技能",
    warning: "技能的内容会放进 Agent 的提示词，Agent 可能照着做，也可能运行其中的脚本。只安装你信任的技能。",
    leftOut: "有 {count} 个链接或特殊文件不会安装。",
    unnamed: "（没有名称）",
    unseen: "其中有 {count, plural, other {#}} 个看不见的字符，下面写成 '<U+202E>' 这样的形式。Agent 读得到它们，可能藏有你看不见的指令。",
    incomplete: "它的 SKILL.md 缺少名称或说明。Agent 靠这两项找到技能。",
    name: "名称",
    description: "它有什么用，什么时候用",
    replaces: "会取代 skills/{dir}/，原来的移到 .archive/。",
    installed: "已安装",
    text: "SKILL.md",
    files: "另外 {count, plural, other {#}} 个文件",
    executable: "可执行",
    cancel: "取消",
    close: "关闭",
    install: "安装 {count} 个",
    installing: "安装中…",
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
