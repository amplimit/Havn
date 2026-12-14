// The dashboard's Chinese words for /skills.
import type { Dictionary } from "@/messages";

const skills = {
  title: "技能",
  intro: "管理员给所有 Agent 的技能，以及哪些技能允许使用的规则。改动从每个 Agent 的下一条消息起生效。",
  readOnly: "只有网关的运维者可以更改这些；启用 trust_header 时，在主机上修改，位置是 {dir}。",
  closed: "以其他用户身份运行的 Agent 读不了 {path}，其中的技能对它们不起作用；如果读不到规则，它们自己的技能也不会启用。请在主机上对它执行 chmod -R a+rX。",
  given: {
    heading: "给所有 Agent 的技能 <muted>（{count}）</muted>",
    body: "Agent 只能读取，不能改动。Agent 自己有同名技能时，以这里的为准。",
    empty: "还没有。",
    remove: "移除",
    removeOf: "移除 {name}",
    removeTitle: "从所有 Agent 移除这个技能吗？",
    removeBody: "skills/{dir}/ 会移到旁边的 .archive/。从下一条消息起，所有 Agent 都不再使用它。",
  },
  rules: {
    heading: "技能规则",
    body: "安装技能时会检查，Agent 每次查看自己的技能时也会检查。所以手工拷进工作区的、Agent 自己写的同样受限。",
    limits: "哈希取自 SKILL.md，只能认出一模一样的文件，改一个字就不同。能读文件的 Agent 仍然读得到被拦下的文件，只是不会把它当技能用。",
    broken: "规则文件读不了，修好之前所有 Agent 都不使用自己的技能。请在 {dir} 修正：{problem}",
    onlyAllowed: "只允许名单内的技能",
    onlyAllowedBody: "Agent 只能用给所有 Agent 的技能和下面允许的技能。Agent 自己写的技能也会停用，除非把它的哈希加进白名单。",
    onlyAllowedTitle: "只允许 Agent 使用名单内的技能吗？",
    onlyAllowedAction: "只允许名单内的",
    blocked: "黑名单",
    allowed: "白名单",
    allowedUnused: "打开“只允许名单内的技能”后才起作用。",
    none: "没有。",
    add: "添加",
    kind: "按",
    kinds: {
      sha256: "SHA-256 哈希",
      name: "名称",
      source: "来源",
    },
    placeholders: {
      sha256: "64 位字母和数字，每个技能旁边都有显示",
      name: "技能的名称",
      source: "例如 github.com/owner",
    },
    value: "要拦下或允许的内容",
    reason: "原因（Agent 读得到）",
    takeOff: "移出",
    takeOffOf: "把 {value} 移出名单",
  },
  conflict: "规则在你打开页面之后改过，现在显示的是最新的。",
} as const satisfies Dictionary["skills"];

export default skills;
