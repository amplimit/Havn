import type { Dictionary } from "@/messages";

const usage = {
  title: "用量",
  window: "时间范围（UTC 日）：",
  windows: {
    week: "7 天",
    month: "30 天",
    quarter: "90 天",
    year: "1 年",
  },
  whose: "谁的用量",
  mine: "我的",
  everyone: "所有人",
  loading: "加载中…",
  cost: "费用",
  tokens: "token",
  calls: "调用",
  millions: "{value}M",
  thousands: "{value}k",
  callCount: "{count, number} 次调用",
  unpricedMark: "其中部分来自未设价格的模型",
  unpriced:
    "{tokens} 个 token 来自未设价格的模型，未计入费用：在网关 config.toml 的 <code>[[llm.models]]</code> 中为模型设置 <code>price</code>（每百万 token 的美元价格）。费用按当前设定的价格计算。",
  unsettled:
    "{count, number} 次调用仍在进行，或未从提供商获得用量，按为其预留的量（即上限）计算。",
  searches: "{count, number} 次搜索经由搜索后端完成，未计入此处。",
  images: "向图片模型要了 {count, number} 张图片（包括没收到、但可能已收费的），由提供商按张计费，未计入此处。",
  noCalls: "这段时间内没有模型调用。",
  byDay: "按天",
  byAgent: "按 Agent",
  byModel: "按模型",
  byUser: "按用户",
  paidTitle: "发出的请求在别人那里的花费",
  paidIntro: "别人的 Agent 为答复这些请求（包括往下转问）花的用量，按请求列出，算在发问的人头上，上面的总数也已包含。",
  forOthersTitle: "替别人的请求干活（不计入这里）",
  forOthersIntro: "这些 Agent 为答复别人的请求花的用量，算在最初发问的人头上，不计入这里的用量和额度。",
  betweenTitle: "人与人之间的请求",
  betweenIntro: "Agent 为答复别人的请求花的用量，算在最初发问的人头上。",
  onBehalfBy: "{worker} · {agent}",
  onBehalfFor: "替 {payer}",
  aRequest: "一个请求",
  othersAgents: "（别人的 Agent，为发出的请求）",
} as const satisfies Dictionary["usage"];

export default usage;
