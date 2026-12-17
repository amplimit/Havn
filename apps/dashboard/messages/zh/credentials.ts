import type { Dictionary } from "@/messages";

const credentials = {
  title: "凭据",
  intro:
    "LLM 提供商的 API 密钥（可选设置每日 token 上限）和网页搜索 API 密钥。网关用它们发起每一次模型调用和搜索；Agent 永远看不到这些 API 密钥。",
  yours:
    "这里的 API 密钥属于你：只有你的 Agent 会使用。要共享 API 密钥，请团队管理员在<link>团队</link>下该团队的凭据页面中添加；之后每位成员的个人 Agent 以及该团队的 Agent 都可以使用它。",
  encryptedTitle:
    "以 age 加密的密文存储。网关的环境中需要有它的加密密钥（LANTING_AGE_KEY），才能在使用时解密；仅窃取数据库文件，没有该加密密钥也毫无用处。",
  encrypted: "API 密钥用网关的加密密钥（LANTING_AGE_KEY）以 age 静态加密存储",
  add: {
    title: "添加 API 密钥",
    provider: "提供商",
    groupEndpoints: "[llm.endpoints]（如果它要求 API 密钥）",
    groupSearch: "网页搜索",
    apiKey: "API 密钥",
    searchPlaceholder: "搜索服务的 API 密钥",
    priority: "优先级",
    cap: "每日 token 上限（留空表示不限）",
    capHint: "用完后，网关会按优先级改用下一个凭据。",
    capInvalid: "每日 token 上限必须是大于 0 的整数，或留空表示不限",
    saving: "保存中…",
    submit: "添加凭据",
  },
  configured: "已配置（{count}）",
  empty: "还没有凭据。请在上方添加一个，Agent 才能调用模型。",
  item: {
    priority: "优先级 {priority, number}",
    webSearch: "网页搜索",
    cap: "上限 {cap, number} token/天",
    unlimited: "不限",
    disabled: "已停用",
    usdCap: "这个 API 密钥设有每日美元上限，但网关不会执行它；请删除后改用 token 上限重新添加",
    delete: "删除",
  },
  confirmDelete: {
    title: "删除这个凭据？",
    body: "使用它的调用会按优先级改用下一个凭据。",
    action: "删除",
  },
  search: {
    openrouter:
      "网页搜索：你的 Agent 通过你的 OpenRouter API 密钥搜索（Exa，每次搜索约 $0.007）。在下方添加的 Brave、Tavily 或 Exa 网页搜索 API 密钥会优先使用。",
    backend: "网页搜索：你的 Agent 使用 {backend} 搜索。",
    off: "网页搜索已在网关配置中关闭（[search] provider）。",
    notSetUp:
      "网页搜索尚未设置：你的 Agent 没有 web_search 工具。请在下方添加 Brave、Tavily 或 Exa 的 API 密钥（都有免费额度），或添加 OpenRouter API 密钥。在你添加之前已启动的 Agent 会在下次启动时获得该工具。",
    notSetUpAuto:
      "网页搜索尚未设置：你的 Agent 没有 web_search 工具。请在下方添加 Brave、Tavily 或 Exa 的 API 密钥（都有免费额度）、添加 OpenRouter API 密钥，或请运维者设置 [search] searxng_url。在你添加之前已启动的 Agent 会在下次启动时获得该工具。",
  },
} as const satisfies Dictionary["credentials"];

export default credentials;
