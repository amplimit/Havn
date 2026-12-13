// The dashboard's English words for components: Confirm, SetupChecklist, Widgets, Markdown, SkeletonList: the keys every language has.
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
