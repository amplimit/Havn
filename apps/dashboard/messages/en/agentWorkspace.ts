// The dashboard's English words for app/agent/workspace/page.tsx: the keys every language has.
const agentWorkspace = {
  back: "back to the chat",
  title: "workspace",
  folder: "folder",
  root: "workspace",
  browsingOff: "Workspace browsing is off for this agent; it is turned on in its settings.",
  empty: "This folder is empty.",
  truncated: "This folder has more entries than are listed here.",
  files: {
    label: "files",
    name: "name",
    size: "size",
    modified: "modified",
    linkTitle: "a link: shown, never followed",
    linkTarget: "→ {target} (link, not followed)",
    download: "download",
    downloadLabel: "download {name}",
  },
  preview: {
    label: "preview",
    tooLarge: "too large to show here",
    notText: "not text",
    notShown: "Not shown here ({why}); download it instead.",
  },
} as const;

export default agentWorkspace;
