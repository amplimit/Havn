// The dashboard's English words for app/credentials/page.tsx: the keys every language has.
const credentials = {
  title: "credentials",
  intro:
    "LLM provider keys, with optional daily token caps, and web search keys. The gateway makes every model call and search with these; agents never see the keys.",
  yours:
    "Keys here are yours: only your agents use them. To share a key, a team admin adds it on the team's credentials page under <link>teams</link>; then every member's personal agents, and the team's agents, can use it.",
  encryptedTitle:
    "Stored as age-encrypted ciphertext. The gateway needs LANTING_AGE_KEY in its environment to decrypt at use time; a stolen DB file alone is useless without the key.",
  encrypted: "keys are encrypted at rest with age (LANTING_AGE_KEY)",
  add: {
    title: "add a key",
    provider: "provider",
    groupEndpoints: "[llm.endpoints], if it asks for a key",
    groupSearch: "web search",
    apiKey: "api key",
    searchPlaceholder: "search API key",
    priority: "priority",
    cap: "max tokens / day (blank = unlimited)",
    capHint: "when this is used up, the gateway falls through to the next credential by priority.",
    capInvalid: "max tokens / day must be a whole number above 0, or blank for unlimited",
    saving: "saving…",
    submit: "add credential",
  },
  configured: "configured ({count})",
  empty: "no credentials yet — add one above so agents can call models.",
  item: {
    priority: "priority {priority, number}",
    webSearch: "web search",
    cap: "cap {cap, number} tokens/day",
    unlimited: "unlimited",
    disabled: "disabled",
    usdCap:
      "this key has a USD/day cap, which the gateway does not enforce; delete and re-add it with a token cap",
    delete: "delete",
  },
  confirmDelete: {
    title: "Delete this credential?",
    body: "Calls that use it fall back to the next one by priority.",
    action: "delete",
  },
  search: {
    openrouter:
      "Web search: your agents search through your OpenRouter key (Exa, about $0.007 per search). A Brave, Tavily or Exa key, added below as a web search key, takes precedence.",
    backend: "Web search: your agents search with {backend}.",
    off: "Web search is turned off in the gateway's config ([search] provider).",
    notSetUp:
      "Web search is not set up: your agents have no web_search tool. Add a Brave, Tavily or Exa key below (each has a free tier), or an OpenRouter key. Agents started before you add one get the tool on their next start.",
    notSetUpAuto:
      "Web search is not set up: your agents have no web_search tool. Add a Brave, Tavily or Exa key below (each has a free tier), or an OpenRouter key, or have the operator set [search] searxng_url. Agents started before you add one get the tool on their next start.",
  },
} as const;

export default credentials;
