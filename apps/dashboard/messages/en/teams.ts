// The dashboard's English words for app/teams/page.tsx: the keys every language has.
const teams = {
  title: "teams",
  intro:
    "Group users for shared agents, shared credentials, and a single audit log. The gateway's operator creates teams, here or with <code>lanting team add</code>; with trust_header on, on the host only.",
  newName: "new team name",
  newNamePlaceholder: "e.g. engineering",
  creating: "creating…",
  create: "create team",
  emptyTitle: "no teams yet",
  emptyBody:
    "Ask your operator to add you to a team, or keep your agents personal — Lanting works fine in single-user mode forever.",
  admin: "admin",
  created: "created {date}",
} as const;

export default teams;
