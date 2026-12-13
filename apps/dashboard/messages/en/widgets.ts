// The dashboard's English words for components: Confirm, SetupChecklist, Widgets, RestoreFiles, Markdown, SkeletonList: the keys every language has.
const widgets = {
  confirm: {
    typeToConfirm: "Type <code>{name}</code> to confirm.",
    cancel: "cancel",
  },
  setup: {
    title: "get started",
    intro: "Three steps before the first chat. Done steps are checked.",
    introOptional: "Three steps before the first chat, and one optional. Done steps are checked.",
    done: "(done)",
    toDo: "(to do)",
    key: {
      title: "Add an LLM provider key",
      action: "add a key",
      body: "A key you add is yours. To share one, a team admin adds it to the team's credentials; members' personal agents and the team's agents can then use it.",
      noneForDefault:
        "No key your agents can use is for <strong>{provider}</strong>, the provider of the default model {model}.",
    },
    model: {
      title: "List a model",
      action: "add a model",
      editable:
        "Agents use the models listed as <code>provider:model</code>, for example <code>openrouter:deepseek/deepseek-v4.1-flash-1017</code>.",
      operator: "The operator lists models in the gateway's config.toml.",
    },
    agent: {
      title: "Create an agent",
      action: "new agent",
      body: "Each agent gets its own workspace and a chat here.",
    },
    search: {
      title: "Optional: let agents search the web",
      action: "add a search key",
      backend: "Agents search with {backend}.",
      none: "Add a Brave, Tavily or Exa key as a web search key; with only an OpenRouter key and an <code>openrouter:</code> model, agents search through OpenRouter.",
    },
  },
  sheet: {
    close: "Close",
    done: "done",
  },
  restore: {
    title: "Put the files back?",
    body: "The replies this replaces changed these files of the workspace. What is put back can be undone here; messages sent and changes elsewhere are not taken back.",
    added: "added",
    changed: "changed",
    deleted: "deleted",
    notKept: "Cannot be put back: it is too large to keep, or the workspace holds too much to keep it all.",
    blocked: "Cannot be put back: something else is in its place.",
    moved: "Older than the reply: it may have been moved here from a folder that is not followed.",
    uncertain: "Something else was at work at the same time and may have changed it.",
    between: "Something else changed it between these replies.",
    since: "Changed again after these replies.",
    cancel: "cancel",
    keep: "keep the files",
    restore: "put {count} back",
    restored: "{count} put back: {files}",
    undo: "undo",
    undoing: "undoing…",
    undone: "{count} files are as they were before they were put back.",
    skipped: "Not undone for these, which changed since or could not be written: {files}",
    undoRest: "undo the rest",
    gone: "This cannot be undone any more: it was undone already, or is too long ago.",
    partial: "It may have been different before all of these replies.",
    partialAll: "Some of these replies are older than what is kept: files they changed may be missing here, or be put back to how a later reply found them.",
    leftAside: "Something else took their names meanwhile, so these were left beside them: {files}",
    onlyCopyForeign: "It holds what these replies did not write, changed by you perhaps: put back, no file in the workspace has that any more.",
    onlyCopy: "It holds what was in {file}, which you leave as it is: put back, no file in the workspace has that any more.",
    refused: "Nothing was put back, as these changed meanwhile or could not be written: {files}. Choose again.",
    more: "{count} more files changed. They are not listed and stay as they are.",
  },
  markdown: {
    copy: "copy",
    copied: "copied",
    copyCode: "Copy the code",
    noPage: "no page of that name yet",
    footnotes: "Footnotes",
    backToReference: "Back to reference {reference}",
    backToReferenceAgain: "Back to reference {reference}-{again}",
  },
  skeleton: {
    loading: "loading…",
  },
} as const;

export default widgets;
