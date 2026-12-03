import type { Dictionary } from "@/messages";

const errors = {
  signedOut: "你还没有登录；请刷新页面重新登录",
  forbidden: "你没有权限执行此操作",
  unreachable: "无法连接网关",
  failed: "请求失败（{status}）",
} as const satisfies Dictionary["errors"];

export default errors;
