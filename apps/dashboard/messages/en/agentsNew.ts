// The dashboard's English words for app/agents/new/page.tsx: the keys every language has.
const agentsNew = {
  title: "new agent",
  intro:
    "Pick a name and model. The agent gets its own workspace, three bootstrap files (SOUL / USER / HEARTBEAT), and a WebChat channel binding automatically.",
  name: {
    label: "agent name",
    hint: "Must be unique within your account. Lowercase / hyphens recommended.",
  },
  team: {
    label: "team",
    none: "none (personal agent)",
    limitReached: "{name} (agent limit reached)",
    hint: "A personal agent can use your keys and those of all your teams. A team agent uses your keys and that team's, runs under your role in the team and counts toward your role's agent limit there.",
  },
  model: {
    label: "model",
    gatewayDefault: "gateway default",
    gatewayDefaultNamed: "gateway default ({model})",
    labelled: "{label} ({id})",
    noModels:
      "The gateway lists no models yet, so the agent cannot chat. <link>Add one</link> first.",
    noKeyTeam:
      "No key for <strong>{provider}</strong> reaches this agent, so it cannot chat yet. <link>Add your own</link>, or ask a team admin to add one to the team's credentials.",
    noKeyPersonal:
      "No key for <strong>{provider}</strong> reaches this agent, so it cannot chat yet. <link>Add your own</link>, or ask a team admin to add one to a team you are in.",
  },
  cancel: "cancel",
  creating: "creating…",
  create: "create agent",
} as const;

export default agentsNew;
