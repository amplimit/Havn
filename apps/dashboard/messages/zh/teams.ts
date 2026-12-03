import type { Dictionary } from "@/messages";

const teams = {
  title: "团队",
  intro:
    "把用户编成团队，共享 Agent、共享凭据，并共用一份审计日志。在多用户部署中，团队由运维者用 <code>havn team add</code> 创建；此表单只在单用户模式下可用。",
  newName: "新团队名称",
  newNamePlaceholder: "例如 engineering",
  creating: "创建中…",
  create: "创建团队",
  emptyTitle: "还没有团队",
  emptyBody: "请运维者把你加入某个团队，或者让你的 Agent 保持个人使用——havn 在单用户模式下一直都能正常工作。",
  admin: "管理员",
  created: "创建于 {date}",
} as const satisfies Dictionary["teams"];

export default teams;
