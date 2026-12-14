// The dashboard's English words for /skills: the keys every language has.
const skills = {
  title: "skills",
  intro: "Skills every agent is given, and the rules on which skills agents may use. A change holds from each agent's next message on.",
  readOnly: "Only the gateway's operator changes these; with trust_header on, on the host, in {dir}.",
  closed: "Agents that run as other users cannot read {path}, and then use none of the skills in it; without the rules, none of their own either. On the host: chmod -R a+rX.",
  given: {
    heading: "for every agent <muted>({count})</muted>",
    body: "Agents read these and cannot change them. One comes first where an agent has its own of the same name.",
    empty: "None yet.",
    remove: "remove",
    removeOf: "remove {name}",
    removeTitle: "Remove this skill from every agent?",
    removeBody: "skills/{dir}/ is moved to .archive/ beside it. No agent uses it from its next message on.",
  },
  rules: {
    heading: "rules on skills",
    body: "Checked when a skill is installed and each time an agent looks at its skills, so they hold for one copied into a workspace or written by the agent too.",
    limits: "A hash is of SKILL.md, and tells exact copies only: one changed letter gives another. An agent that can read files can still read one that is blocked; it is not given to it as a skill.",
    broken: "The rules cannot be read, so agents use none of their own skills until the file is mended in {dir}: {problem}",
    onlyAllowed: "only allowed skills",
    onlyAllowedBody: "Agents use the skills for every agent and those allowed below, no others. Skills agents write themselves stop working too, until their hash is allowed.",
    onlyAllowedTitle: "Let agents use only allowed skills?",
    onlyAllowedAction: "only allowed",
    blocked: "blocked",
    allowed: "allowed",
    allowedUnused: "Counts only with “only allowed skills” on.",
    none: "None.",
    add: "add",
    kind: "by",
    kinds: {
      sha256: "SHA-256",
      name: "name",
      source: "source",
    },
    placeholders: {
      sha256: "64 letters and digits, as each skill shows",
      name: "name of the skill",
      source: "github.com/owner",
    },
    value: "what to block or allow",
    reason: "why (agents can read it)",
    takeOff: "take off",
    takeOffOf: "take {value} off the list",
  },
  conflict: "The rules changed since this page read them; here they are now.",
} as const;

export default skills;
