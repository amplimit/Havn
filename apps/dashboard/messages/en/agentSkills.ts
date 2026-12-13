// The dashboard's English words for app/agent/skills/page.tsx: the keys every language has.
const agentSkills = {
  back: "← back to chat",
  title: "skills + curator log",
  intro:
    "Skills the agent has available, and the curator's history of what it consolidated or archived.",
  loading: "loading…",
  pinStopped: "Start the agent before changing pins — skills_index is single-writer.",
  neverStarted: {
    title: "agent never started",
    body: "Skills are read when the agent first runs. Start the agent and come back.",
  },
  remove: {
    label: "remove",
    labelOf: "remove {name}",
    title: "Remove this skill?",
    body: "skills/{dir}/ is moved to .archive/ in the workspace. The agent does not use it from the next message on.",
    action: "remove",
  },
  problems: {
    heading: "not in use <muted>({count})</muted>",
    body: "These directories hold a skill that is not used. Once what is said of it is mended, or the administrator's rules let it, it works from the next message on.",
  },
  active: {
    heading: "active skills <muted>({count})</muted>",
    empty: "no skills installed.",
    used: "used {count}×",
    lastUsed: "last: {date}",
    pin: "pin",
    unpin: "unpin",
    pinTitle: "Mark as load-bearing — the curator will skip it.",
    unpinTitle: "Allow the curator to consider this skill again.",
  },
  archived: {
    heading: "archived (audit) <muted>({count})</muted>",
    body: "Skills the curator has retired. Files moved to<code>.archive/</code>; rows kept so this trail stays visible.",
  },
  curator: {
    heading: "curator log <muted>({count})</muted>",
    empty:
      "The curator hasn't run yet for this agent. It runs every 7 days when the agent has been idle for at least 2 hours.",
    size: "{size} bytes",
  },
  sources: {
    bundled: "for every agent",
    bundledTitle: "given to every agent by the administrator; the agent only reads it",
    workspace: "workspace",
    workspaceTitle: "installed in this workspace",
  },
  pinned: "pinned",
  pinnedTitle: "pinned — the curator can't archive or merge this skill",
} as const;

export default agentSkills;
