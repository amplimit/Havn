import type { Dictionary } from "@/messages";

const agentWorkspace = {
  back: "返回聊天",
  title: "工作区",
  folder: "文件夹",
  root: "工作区",
  browsingOff: "这个 Agent 的工作区浏览已关闭；可在它的设置中开启。",
  empty: "这个文件夹是空的。",
  truncated: "这个文件夹中的条目比这里列出的更多。",
  files: {
    label: "文件",
    name: "名称",
    size: "大小",
    modified: "修改时间",
    linkTitle: "链接：只显示，从不跟随",
    linkTarget: "→ {target}（链接，不跟随）",
    download: "下载",
    downloadLabel: "下载 {name}",
  },
  preview: {
    label: "预览",
    tooLarge: "太大，无法在这里显示",
    notText: "不是文本",
    notShown: "此处不显示（{why}）；请下载查看。",
  },
} as const satisfies Dictionary["agentWorkspace"];

export default agentWorkspace;
