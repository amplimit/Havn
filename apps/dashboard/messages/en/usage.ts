// The dashboard's English words for app/usage/page.tsx: the keys every language has.
const usage = {
  title: "usage",
  window: "window (UTC days):",
  windows: {
    week: "7d",
    month: "30d",
    quarter: "90d",
    year: "1y",
  },
  whose: "whose usage",
  mine: "mine",
  everyone: "everyone",
  loading: "loading…",
  cost: "cost",
  tokens: "tokens",
  calls: "calls",
  millions: "{value}M",
  thousands: "{value}k",
  callCount: "{count, plural, one {# call} other {# calls}}",
  unpricedMark: "some of it is of a model without a price",
  unpriced:
    "{tokens} tokens are of models without a price, and not in the cost: give a model a <code>price</code> in <code>[[llm.models]]</code> in the gateway's config.toml (dollars per million tokens). Costs use the prices set now.",
  unsettled:
    "{count, plural, one {# call is still running or got no usage from the provider, and counts at what was reserved for it, the most.} other {# calls are still running or got no usage from the provider, and count at what was reserved for them, the most.}}",
  searches:
    "{count, plural, one {# search} other {# searches}} through a search backend, not counted here.",
  images:
    "{count, plural, one {# picture} other {# pictures}} asked of an image model, those that may be paid for though none came included; priced each by the provider and not counted here.",
  noCalls: "No model calls in this window.",
  byDay: "by day",
  byAgent: "by agent",
  byModel: "by model",
  byUser: "by user",
  paidTitle: "requests asked, in others' agents",
  paidIntro: "What others' agents spent answering these requests, asked on further too, by request: it is counted on the one who asked, in the totals above too.",
  forOthersTitle: "for others' requests, not counted here",
  forOthersIntro: "What these agents spent answering others: it is counted on the one who asked first, not in this use or budget.",
  betweenTitle: "between people",
  betweenIntro: "What agents spent answering others' requests, counted on the one who asked first.",
  onBehalfBy: "{worker} · {agent}",
  onBehalfFor: "for {payer}",
  aRequest: "a request",
  othersAgents: "(others' agents, for requests asked)",
} as const;

export default usage;
