// The dashboard's English words for app/settings/page.tsx: the keys every language has.
const settings = {
  title: "gateway settings",
  intro: "Settings of the whole gateway. All but the login are kept in its config.toml.",
  setInConfig: "Only the gateway's operator changes this; with trust_header on, in config.toml.",
  tasks: {
    title: "tasks",
    body: "People hand work to people of their teams on the tasks page, and are reminded in their chat apps until they answer. Off, the page is gone, nobody is reminded, and what there is stays. Written to <code>[tasks] enabled</code>.",
    toggle: "let people hand each other tasks",
  },
  browse: {
    title: "workspace browsing",
    body: "On, each agent's owner can browse its workspace from the dashboard, read-only, unless they turn it off for that agent. Off, no agent's workspace can be browsed. Written to <code>[workspace] browse</code>.",
    toggle: "let owners browse their agents' workspaces",
  },
  protect: {
    title: "protected secrets",
    body: "On, every agent holds a placeholder for each of its secrets, never the value. The egress proxy puts the value in only in HTTPS requests to the hosts each secret is bound to, so a secret works only through the proxy and only there; no owner can turn it off for an agent. Off, each owner chooses for their own agents. Agents get it at their next start. Written to <code>[secrets] protect</code>.",
    unavailable:
      "The egress proxy does not run on this gateway, or has no CA: a protected secret reaches no host here.",
    toggle: "protect every agent's secrets",
  },
  dreaming: {
    title: "dreaming",
    body: "How often each agent checks what it saved about its owner against the owner's own chats, and how long it waits without a message first, for agents whose owner set none on the agent's settings page. A pass runs on the agent's model, only after its owner wrote since the last. Written to <code>[dreaming]</code>.",
    howOften: "how often",
    idle: "after no message for (minutes)",
    idleInvalid: "The wait is a whole number of minutes.",
    never: "never",
    everyDay: "every day",
    everyThreeDays: "every 3 days",
    everyWeek: "every week",
    everyHours: "every {hours, number} hours",
    saving: "saving…",
    save: "save",
    saved: "saved",
  },
} as const;

export default settings;
