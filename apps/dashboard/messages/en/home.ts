// The dashboard's English words for app/page.tsx: the keys every language has.
const home = {
  title: "your agents",
  intro:
    "Pick an agent to chat with it. Each keeps its own memory, files and skills; its settings say what it may do.",
  newAgent: "new agent",
  noAgents: "no agents yet",
  settings: "settings",
  chat: "chat",
  status: {
    live: "live",
    starting: "starting…",
    error: "error",
    created: "created",
    paused: "paused",
    stopped: "stopped",
  },
} as const;

export default home;
