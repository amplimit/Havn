import { basePath } from "@/lib/base";
import { signedOut } from "@/lib/login";
import { createTranslator, type Messages } from "use-intl";
import { current } from "./language";
import { messages } from "@/messages";
import type { Attachment } from "./protocol";
/**
 * Thin REST client for the gateway management API.
 *
 * Calls go to `/api/*` on the dashboard's own origin, under its base path:
 * the gateway serves both, and in development `server.mjs` proxies them to
 * it.
 */

const BASE = `${basePath()}/api`;

/** The address of `path` of the API, for a link or `fetch` of its own. */
export function apiUrl(path: string): string {
  return `${BASE}${path}`;
}

/** A chat command, as `GET /commands` lists it. */
export type ChatCommand = {
  name: string;
  aliases: string[];
  /** How its arguments are written; empty when it takes none. */
  args: string;
  about: string;
  /** Only for the agent's owner. */
  admin: boolean;
};

/** What a search of the caller's chats found. */
export type ChatSearch = {
  /** Chats whose title has every word, with the turn each starts at. */
  chats: { id: string; title: string; updated_at: string; first_turn: string | null }[];
  /** Messages that have every word, with an excerpt around the first. */
  turns: {
    id: string;
    chat: string;
    title: string;
    role: "user" | "assistant";
    excerpt: string;
    created_at: string;
    /** On its chat's current branch; off it, opening it moves the chat. */
    on_branch: boolean;
  }[];
};

export type AgentView = {
  id: string;
  name: string;
  status: "created" | "running" | "paused" | "stopped" | "error";
  /** Team the agent was created in; null for a personal agent. */
  team_id: string | null;
  config: Record<string, unknown>;
  pid: number | null;
  created_at: string;
  updated_at: string;
  /** Set after the runtime completes its Hello/Welcome handshake. */
  connected: boolean;
  /** The one others reach its owner through, in the list of agents. */
  main: boolean;
  /** Why an agent that should be up is not: the last lines its runtime
   * wrote to stderr before it exited. */
  failure: string | null;
};

export type MeView = {
  id: string;
  display_name: string;
  created_at: string;
  ws_token: string;
  /** The language the user reads the dashboard in; null until they choose. */
  language: "en" | "zh" | null;
  /** The theme the user sees the dashboard in; null for the system's. Absent before 0.4.0. */
  theme?: "light" | "dark" | null;
  /** May change what is the whole gateway's. Absent before 0.3.5. */
  operator?: boolean;
  /** Signed in with the dashboard's own login, and can sign out. */
  signed_in?: boolean;
  /** No login is asked for though the page is opened under a public name. */
  open_to_all?: boolean;
};

/** Whether the dashboard asks for a login (issue #453). */
export type LoginSettings = {
  on: boolean;
  /** The caller may turn it on and off. */
  editable: boolean;
  /** A proxy signs people in, so Lanting does not. */
  trust_header: boolean;
  /** What the caller signs in with, when they have a name. */
  name: string | null;
  min_password: number;
};

/** Whose link it is, to choose a password by. */
export type LinkView = { name: string; display_name: string; min_password: number };

/** A link, shown once: `/join#<token>`. */
export type NewLink = {
  id: string;
  token: string;
  /** The dashboard's public address, when it has one. */
  origin?: string;
};

/** A browser signed in; times in Unix seconds. */
export type LoginSession = {
  id: string;
  browser: string;
  created_at: number;
  last_used_at: number;
  this: boolean;
};

/** An agent of someone's, as the operator sees it. */
export type PersonAgent = {
  name: string;
  /** Others reach them through it. */
  main: boolean;
  running: boolean;
};

/** What one person asked another through their agents (issue #463). */
export type PersonRequest = {
  id: string;
  /** The reader asked; else they were asked. */
  mine: boolean;
  /** The other person. */
  person: string;
  question: string;
  answer: string | null;
  state: "held" | "open" | "working" | "waiting" | "sent" | "refused" | "unanswered" | "withdrawn" | "failed";
  asked_at: string;
  closed_at: string | null;
  /** The files with the answer, shown as the answer is (issue #459). */
  files: { id: string; name: string; bytes: number; gone: boolean }[];
  /** Asked on the way (issue #459): for whom it is in the end. */
  for_person: string | null;
};

export type RequestsView = {
  requests: PersonRequest[];
  /** Whose questions the reader's agent answers without asking them. */
  allowed: { id: string; person: string; allowed_at: string }[];
};

/** A task one hands people of one's team, or notes for oneself (issue #465). */
export type TaskItem = {
  id: string;
  batch_id: string;
  /** Sent by the reader. */
  mine: boolean;
  /** For the reader. */
  for_me: boolean;
  from: string;
  to: string;
  text: string;
  drafted_by: "person" | "agent";
  /** A notice (issue #468) is one-way: delivered once, answered "got it". */
  kind: "task" | "notice";
  due_at: string | null;
  remind_minutes: number | null;
  remind_most: number;
  reminded: number;
  state: "draft" | "open" | "acknowledged" | "done" | "stuck" | "withdrawn";
  sent_at: string | null;
  closed_at: string | null;
  events: { at: string; by: string | null; kind: string; reached: boolean | null; text: string | null }[];
  /** A draft of the reader's agent that wants confirming again on sending. */
  stale: boolean;
  /** The answer with words the reader's agent drafted for it, waiting for them. */
  answer_draft: { id: string; answer: "acknowledged" | "done" | "stuck"; text: string } | null;
};

export type TasksView = {
  enabled: boolean;
  tasks: TaskItem[];
  /** Whom the reader can hand a task. */
  people: { id: string; name: string; teams: string[] }[];
};

/** Someone reached, or who reaches, and why (issue #459). */
export type ReachedView = {
  id: string;
  name: string;
  teams: string[];
  line: string | null;
  line_by: string | null;
  line_until: string | null;
};
export type PersonReachView = { reaches: ReachedView[]; reached_by: ReachedView[] };

/** A line between two people, beside the teams (issue #459). */
export type LineView = {
  id: string;
  from: string;
  from_name: string;
  to: string;
  to_name: string;
  both_ways: boolean;
  reason: string;
  made_by: string | null;
  made_at: string;
  ends_at: string | null;
  holds: boolean;
  /** One of the two joined or left a team since: keep it or take it away. */
  review: boolean;
};

/** A team in the tree of teams (issue #459): under those its lead is in. */
export type TreeTeamView = {
  id: string;
  name: string;
  open_to_all: boolean;
  lead: { id: string; name: string } | null;
  people: { id: string; name: string }[];
  under: string[];
};

/** Someone with an account; times in Unix seconds. */
export type PersonView = {
  id: string;
  name: string | null;
  display_name: string;
  operator: boolean;
  disabled: boolean;
  has_password: boolean;
  link_until: number | null;
  agents: PersonAgent[];
  last_seen_at: number | null;
  this: boolean;
  /** Only those on their list ask them, hand them tasks or send them notices. */
  reached_by_list: boolean;
  reach_list: string[];
};

export type CredentialView = {
  id: string;
  scope: "user" | "team";
  scope_id: string;
  provider: string;
  priority: number;
  limits: Record<string, unknown>;
  enabled: boolean;
  created_at: string;
};

/** `GET /search`: the backend the caller's agents search with. */
export type SearchStatus = {
  /** `[search] provider` in the gateway config: auto, off, or one backend. */
  provider: string;
  backend: string | null;
};

/** `/agents/{id}/web`: one agent's web access, from its next start. */
export type AgentWebView = {
  can_search_web: boolean;
  /** web_fetch: the gateway reads pages for the agent. */
  can_fetch_web: boolean;
  /** transcribe: the gateway transcribes audio of the agent's workspace. */
  can_transcribe: boolean;
  /** The gateway has `[transcription]` set. */
  transcription: boolean;
  /** watch_video: the gateway asks a model about a video of the agent's workspace. */
  can_watch_video: boolean;
  /** The gateway has `[video]` set. */
  video: boolean;
  /** generate_image: the gateway has a model make pictures for the agent. */
  can_generate_images: boolean;
  /** The gateway has `[images]` set. */
  images: boolean;
  /** Network egress from the agent's sandbox. */
  egress_allowed: boolean;
  /** That egress goes through the gateway's proxy, which asks about new domains. */
  egress_proxy: boolean;
  /** What the owner's policy permits; false only in multi-user mode. */
  search_permitted: boolean;
  fetch_permitted: boolean;
  transcribe_permitted: boolean;
  watch_video_permitted: boolean;
  generate_images_permitted: boolean;
  egress_permitted: boolean;
  /** The backend this agent would search with, or null when none is set up. */
  search_backend: string | null;
  /** The agent's own domain lists. */
  allowed_domains: string[];
  blocked_domains: string[];
  /** Added from the owner: their role's and their own lists, the operator's blocks. */
  inherited_allowed_domains: string[];
  inherited_blocked_domains: string[];
};

/** `[images]`, `[transcription]` and `[video]` of config.toml. */
export type ImagesSetting = { model: string; per_day: number };
export type TranscriptionSetting =
  /** Without its address and variable where one cannot change them. */
  | { kind: "endpoint"; base_url?: string; model: string; api_key_env?: string }
  | { kind: "model"; model: string };
export type VideoSetting = { kind: "model"; model: string; max_mb: number };

export type MediaSettings = {
  version: string;
  editable: boolean;
  images: ImagesSetting | null;
  transcription: TranscriptionSetting | null;
  video: VideoSetting | null;
  /** Those the gateway does not run as config.toml has them: it needs a
   * restart first. */
  waiting: MediaSection[];
  /** The models listed. */
  models: string[];
  image_providers: string[];
};

export type MediaSection = "images" | "transcription" | "video";

/** What trying one gave: what it said, or why not; a picture as a data URL. */
export type MediaCheck = { ok: boolean; said: string; picture?: string };

/** `/me/domains`: the caller's own domain lists, for all their agents. */
export type MyDomainsView = {
  allowed_domains: string[];
  blocked_domains: string[];
  /** Set by the caller's roles and the operator; not removable. */
  admin_allowed_domains: string[];
  admin_blocked_domains: string[];
};

export type AgentWebPatch = {
  can_search_web?: boolean;
  can_fetch_web?: boolean;
  can_transcribe?: boolean;
  can_watch_video?: boolean;
  can_generate_images?: boolean;
  egress_allowed?: boolean;
  egress_proxy?: boolean;
  allowed_domains?: string[];
  blocked_domains?: string[];
};

export type MemoryKind = "identity" | "preference" | "project" | "event";

/** Who a memory is put in front of: `private`, the owner's own private
 * chats only; `public`, every chat, other people's and groups' too. */
export type MemoryVisibility = "private" | "public";

export type MemoryEntry = {
  id: string;
  key: string;
  value: string;
  kind: MemoryKind;
  source: "user_told" | "agent_inferred";
  ttl_days: number | null;
  created_at: string;
  updated_at: string;
  recall_count: number;
  last_recalled_at: string | null;
  archived_at: string | null;
  supersedes_id: string | null;
  visibility: MemoryVisibility;
  /** The agent suggests making this private memory public; only the
   * owner does, here. */
  suggested_public: boolean;
};

/** A file the agent sent, kept by the gateway. */
export type SentFile = {
  id: string;
  name: string;
  media_type: string;
  size: number;
  channel_id: string;
  conversation?: string;
  caption?: string;
  created_at: string;
};

/** How long a memory the user saves is kept once unused. */
export type MemoryExpiry = "kind_default" | "never" | { days: number };

/** A topic page as the index lists it (issue #337). */
export type PageHead = {
  slug: string;
  title: string;
  summary: string;
  domain: string;
  updated_at: string;
  chars: number;
};

/** A topic page (issue #337). */
export type TopicPage = PageHead & {
  id: string;
  body: string;
  /** Last written on the dashboard: a dreaming pass leaves it. */
  set_by_owner: boolean;
  revision: number;
  created_at: string;
};

/** A version of a page that a write replaced or a forget removed. */
export type PageVersion = {
  id: string;
  slug: string;
  title: string;
  summary: string;
  domain: string;
  body: string;
  set_by_owner: boolean;
  written_at: string;
  ended_at: string;
  ended_by: "replaced" | "forgotten";
};

/** A topic page with what it links to and what links to it. */
export type PageView = {
  page: TopicPage | null;
  /** What a save gives back: the page changed since is not overwritten. */
  version: string | null;
  links: string[];
  missing: string[];
  linked_from: string[];
  versions: PageVersion[];
};

/** What a dreaming pass did to one memory entry (issue #336). */
export interface DreamingChange {
  key: string;
  what: "corrected" | "marked_inferred" | "merged_into" | "merged_away" | "added";
  /** The entry it replaced or forgot, and the one it wrote: what undoing it takes. */
  before: string | null;
  after: string | null;
  was: string;
  now: string;
  why: string;
}

/** An edit of the agent's instructions a dreaming pass proposes (issue
 * #336): `old`, once in `file` (empty: added at its end), becomes `new`
 * when the owner approves it. */
export interface DreamingProposal {
  id: string;
  file: string;
  old: string;
  new: string;
  why: string;
  /** The owner's words it rests on. */
  said: string;
  made_at: string;
}

/** A dreaming pass's status (issue #336). */
export interface DreamingStatus {
  running: boolean;
  last_ran_at: string | null;
  /** The last pass's report, Markdown. */
  last_report: string | null;
  /** What the last pass changed. */
  last_changes?: DreamingChange[];
  /** What it changed in topic pages (issue #337): undone from a page's earlier version. */
  last_page_changes?: { slug: string; was: string; now: string; why: string }[];
  /** Edits of the agent's instructions waiting for the owner. */
  proposals?: DreamingProposal[];
  started?: boolean;
}

export type MemoryListResponse = {
  agent_id: string;
  entries: MemoryEntry[];
  /** True when agent.db doesn't exist yet (agent never started). */
  uninitialised: boolean;
};

/** A file of the workspace that replies changed (issue #441). */
export type ChangedFile = {
  path: string;
  did: "added" | "changed" | "deleted";
  /** What it is now, given back with the answer. */
  now: string;
  /** What it was is kept, and what it is, to undo it. */
  restorable: boolean;
  /** Why it is not put back unless chosen. */
  why?: "not_kept" | "blocked" | "uncertain" | "moved" | "between" | "since" | "partial" | "only_copy";
  /** Those listed, by their place, that held before what this one does now,
   * when no file that is not listed does. */
  holds?: number[];
  /** The same of what something else wrote, or one that is not listed held. */
  holds_foreign?: boolean;
};

/** Files to put back from `turn` of a chat on, or a restore to undo. */
export type RestoreWhat =
  | { kind: "from"; turn: string; files: { path: string; now: string }[] }
  | { kind: "undo"; id: string; except: string[] };

/** What replies changed: those listed, how many `more` are not, and whether
 * what some of the replies did is forgotten. */
export type ChangedFiles = { files: ChangedFile[]; more: number; partial: boolean };

/** All that were asked for, and `id` to undo it by; or none, for those
 * `skipped`. What is `aside` could not be given its own name again. */
export type RestoredFiles = { id: string | null; restored: string[]; skipped: string[]; aside: string[] };

export type SkillView = {
  name: string;
  description: string;
  source: "bundled" | "workspace";
  pinned: boolean;
  use_count: number;
  last_used_at: string | null;
  /** Its directory under the workspace's `skills/`. */
  dir: string | null;
  /** What the rules on skills tell it by: the SHA-256 of its SKILL.md. */
  sha256: string | null;
};

/** A skill on a list, or a source of them: told by one of the three. */
export type SkillRule = {
  sha256?: string;
  name?: string;
  source?: string;
  reason?: string;
  at?: string;
};

export type SkillRules = { only_allowed: boolean; blocked?: SkillRule[]; allowed?: SkillRule[] };

/** The skills every agent is given, and the rules on skills (issue #447). */
export type SharedSkills = {
  /** Where they are on the host. */
  dir: string;
  editable: boolean;
  skills: {
    dir: string;
    name: string | null;
    description: string | null;
    sha256: string | null;
    /** Why no agent uses it. */
    problem?: string;
  }[];
  rules: SkillRules;
  version: string;
  /** Why the rules cannot be read. */
  problem?: string;
  /** What of it agents that run as other users cannot read. */
  closed?: string;
};

/** A package to install skills from, as it is shown first (issue #442). */
export type SkillPackage = {
  id: string;
  skills: {
    index: number;
    /** Its folder in the package; empty at the top. */
    path: string;
    name: string | null;
    description: string | null;
    /** Its SKILL.md, with the characters that do not show written out. */
    text: string;
    sha256: string | null;
    /** How many of these there are in it. */
    unseen: number;
    files: { path: string; size: number; executable: boolean }[];
    /** What it has none of, to be given. */
    lacks_name: boolean;
    lacks_description: boolean;
    /** Why it cannot be installed. */
    problem?: string;
    /** The folder of `skills/` it would take the place of. */
    replaces?: string;
  }[];
  /** Links and the like in it, which are not installed. */
  left_out: number;
};

/** `replace`: the folder of `skills/` it may take the place of. */
export type SkillToInstall = { index: number; name?: string; description?: string; replace?: string };

export type InstallOutcome = {
  index: number;
  /** Its name and its folder of `skills/`. */
  installed?: [string, string];
  error?: string;
  /** The folder with a skill of its name, which was not the one to be
   * replaced. */
  taken?: string;
};

export type SkillListResponse = {
  agent_id: string;
  active: SkillView[];
  archived: SkillView[];
  /** Directories of `skills/` whose skill is not used, and why. */
  problems: { dir: string; error: string; sha256: string | null }[];
  /** Whether the caller may install and remove skills. */
  installs: boolean;
  uninitialised: boolean;
};

/** One part of what a reply's turn did on the way. */
export type TraceItem =
  | { kind: "thinking"; text: string }
  | {
      kind: "step";
      tool: string;
      input: string;
      result: string;
      error: boolean;
      /** A subagent's own steps, for its call (issue #222). */
      steps?: TraceItem[];
      left_out?: number;
    };

/** What a reply's turn did on the way: the model's reasoning and its tool calls. */
export type TurnTrace = {
  /** How long the turn took. */
  ms: number;
  items: TraceItem[];
  /** Parts not kept. */
  left_out: number;
};

/** What a reply's folded line says of its turn. */
export type TraceSummary = { ms: number; thought: boolean; steps: number };

export type ConversationTurn = {
  id: string;
  role: "user" | "assistant" | "system" | "tool";
  content: string;
  created_at: string;
  /** Its versions: the turns in its place on other branches, itself
   * included, oldest first. */
  versions: string[];
  /** For a reply: what its turn did on the way, in short. */
  trace?: TraceSummary;
};

export type ConversationResponse = {
  agent_id: string;
  channel_id: string;
  /** The chat the turns are of; `null` when there is no active one yet. */
  conversation: string | null;
  turns: ConversationTurn[];
  /** Messages of the chat not answered yet, the one being answered included. */
  waiting?: number;
  uninitialised: boolean;
  /** The chat's own model and thinking choice, when it has them. */
  model?: string;
  thinking?: string;
};

/** One of the caller's chats with an agent. */
export type ChatSummary = {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  /** New messages without a chosen chat continue this one. */
  active: boolean;
};

export type CuratorReportFile = {
  name: string;
  size_bytes: number;
  modified_at: string | null;
  body: string;
};

export type CuratorReportsResponse = {
  agent_id: string;
  reports: CuratorReportFile[];
  uninitialised: boolean;
};

// ---- Team-management types ----

export type TeamView = {
  id: string;
  name: string;
  created_at: string;
  /** True when the calling user holds this team's admin role. */
  is_admin: boolean;
  /** True when the caller's role in the team allows another agent there. */
  can_create_agents: boolean;
  /** Everyone reaches its people (issue #459). */
  open_to_all: boolean;
};

export type TeamAgentView = {
  id: string;
  name: string;
  status: AgentView["status"];
  owner_id: string;
  owner_display_name: string;
  created_at: string;
};

export type TeamUsageEntry = {
  user_id: string;
  display_name: string;
  tokens_in: number;
  tokens_out: number;
  call_count: number;
};

export type TeamUsageResponse = {
  team_id: string;
  since: string;
  entries: TeamUsageEntry[];
};

export type MemberView = {
  user_id: string;
  display_name: string;
  role_id: string;
  role_name: string;
  joined_at: string;
};

/** Mirror of `lanting_core::Policy`. JSON shape only — the dashboard
 * passes blobs through to the API; rendering details live in the
 * role-editor page. */
export type PolicyView = Record<string, unknown>;

export type RoleView = {
  id: string;
  team_id: string | null;
  name: string;
  policy: PolicyView;
  created_at: string;
};

/** How a model thinks, as its admin set it. */
export type ThinkingSpec = {
  style: "toggle" | "effort" | "budget";
  /** For `effort`: the levels it takes. */
  levels?: string[];
  /** For `budget`: the token budgets offered. */
  budgets?: number[];
  /** A chat's choice when it made none. */
  default?: string;
  /** It always thinks: off is not offered. */
  mandatory?: boolean;
};

/** What a chat may choose for a model with `spec`, off first unless it must think. */
export function thinkingChoices(spec: ThinkingSpec): string[] {
  const out = spec.mandatory ? [] : ["off"];
  if (spec.style === "toggle") out.push("on");
  if (spec.style === "effort") out.push(...(spec.levels ?? []));
  if (spec.style === "budget") out.push(...(spec.budgets ?? []).map(String));
  return out;
}

/** A model as people read it: its label, else its name without the provider and vendor. */
export function modelName(id: string, label?: string): string {
  if (label) return label;
  const name = id.slice(id.indexOf(":") + 1);
  return name.slice(name.lastIndexOf("/") + 1) || id;
}

export type ModelEntry = {
  id: string;
  label?: string;
  max_output_tokens?: number;
  /** Shown images: always (true), never (false), or tried when unset. */
  vision?: boolean;
  /** Sent the videos of a chat: always (true), never (false), or as
   *  OpenRouter lists it when unset (issue #355). */
  video?: boolean;
  /** How it thinks; absent, it is not asked to. */
  thinking?: ThinkingSpec;
  /** What its tokens cost, in US dollars per million (issue #235). */
  price?: { input: number; output: number; cache_read?: number; cache_write?: number };
};

/** One line of a usage table (issue #235): a day, an agent, a model or a user. */
export type UsageBucket = {
  key: string;
  label: string;
  calls: number;
  tokens: number;
  /** US dollars of its priced calls, at the prices set now. */
  cost: number;
  /** Some of its calls are of a model without a price. */
  unpriced: boolean;
};

export type UsageView = {
  since: string;
  days: number;
  currency: string;
  /** Whose: a user's id, or `all`. */
  user: string;
  /** Whether the caller may see others' (the gateway's owner). */
  everyone: boolean;
  users: { user_id: string; display_name: string }[];
  calls: number;
  tokens: number;
  cost: number;
  unpriced_tokens: number;
  /** Calls still running or unreported, counted at their reserved most. */
  unsettled_calls: number;
  searches: number;
  /** Pictures made, priced each and not in `cost`. */
  images: number;
  by_day: UsageBucket[];
  by_agent: UsageBucket[];
  by_model: UsageBucket[];
  by_user: UsageBucket[];
  /** What agents spent on requests between people, and who pays (issue #477). */
  on_behalf: OnBehalfView[];
};

/** What one agent spent on one chain of requests; the one who asked first pays. */
export type OnBehalfView = {
  request: string;
  /** What was asked, to the one who asked it only. */
  question: string | null;
  payer: string;
  payer_name: string;
  /** Whose agent did it: not told to the one who pays. */
  worker: string | null;
  worker_name: string | null;
  agent: string | null;
  calls: number;
  tokens: number;
  cost: number;
  unpriced: boolean;
};

/** What a model check found. */
export type ModelCheck = {
  outcome: "reasoning" | "no_reasoning" | "error";
  reasoning?: string;
  reply?: string;
  error?: string;
};

/** The models an agent may use, for a chat's model menu. */
export type AgentModels = {
  /** The agent's own model; null for the gateway's default. */
  agent_model: string | null;
  default_model: string | null;
  models: ModelEntry[];
};

export type ModelsView = {
  /** Pass back on put: the gateway refuses it if the list changed since. */
  version: string;
  /** Default set in config.toml; null when the first entry is the default. */
  default_model: string | null;
  effective_default: string | null;
  /** The model that writes chats' titles; null for each agent's own. */
  title_model: string | null;
  models: ModelEntry[];
  /** Only for the gateway's operator; with trust_header on, the list is edited in config.toml only. */
  editable: boolean;
  /**
   * The gateway's [llm.endpoints]: models name them as their provider, and
   * they are called without a key when there is none. Absent from a
   * gateway from before them.
   */
  endpoints?: ModelEndpoint[];
};

/** A named endpoint that speaks the API of the built-in provider `api`, or runs Claude Code. */
export type ModelEndpoint = {
  name: string;
  api: "anthropic" | "openai" | "claude-cli";
};

/** How a remote MCP server is authorized. Token and client secret are best `secret:<name>`. */
export type McpAuth =
  | { type: "none" }
  | { type: "bearer"; token: string }
  | { type: "oauth"; client_id?: string; client_secret?: string; scopes?: string[] };

export type McpTransport = "auto" | "streamable_http" | "sse";

export type McpServerConfig = {
  /** A stdio server's binary; empty for a remote one. */
  binary: string;
  args: string[];
  env: Record<string, string>;
  extra_paths_rw: string[];
  extra_paths_ro: string[];
  timeout_seconds: number;
  enabled: boolean;
  /** A remote server's URL (issue #234). */
  url?: string;
  transport?: McpTransport;
  /** Values are text or `secret:<name>`. */
  headers?: Record<string, string>;
  auth?: McpAuth;
  /** A stdio server given the owner's chats, its tools offered in their
   *  own chats only (issue #429). */
  chats?: boolean;
};

/** How one MCP server started, while the agent runs. */
export type McpServerStatus = {
  name: string;
  connected: boolean;
  tools?: string[];
  error?: string;
};

/** A remote MCP server connected with OAuth: never its tokens. */
export type McpOAuthStatus = {
  /** The server URL the tokens were issued for. */
  url: string;
  connected_at: string;
  expires_at?: string;
  /** Why the last refresh failed. */
  error?: string;
};

export type McpView = {
  /** Master gate: when false, the runtime ignores `servers` entirely
   * and the agent never sees any mcp__* tools. */
  can_use_mcp: boolean;
  /** Whitelisted servers, keyed by operator-chosen name (used as
   * the prefix in `mcp__<name>__<tool>` registrations). */
  servers: Record<string, McpServerConfig>;
  /** Binaries currently installed at /usr/share/lanting/mcp-servers/.
   * Empty when the dir is missing. */
  available_binaries: string[];
  /** What the gateway's operator allows of remote servers (`[mcp]`). */
  remote: { allowed: boolean; hosts: string[] };
  /** How the servers started; absent while the agent is not running. */
  status?: McpServerStatus[];
  /** Servers connected with OAuth, by name. */
  oauth: Record<string, McpOAuthStatus>;
  /** Servers that do not run as set here, and why. */
  refused: Record<string, string>;
  /** Per remote server: `allowed`, `ask` (the owner is asked when the agent connects), `blocked` or `none`. */
  reach: Record<string, string>;
};

/** One of an agent's secrets (issue #233): never its value. */
export type SecretView = {
  name: string;
  /** False while the agent asked for it and it is not set. */
  set: boolean;
  updated_at: string;
  requested?: {
    reason: string;
    env?: string;
    at: string;
    /** Who the agent was answering: a name, or a chat-app sender's id; absent for a scheduled task or a heartbeat. */
    asked_by?: string;
    /** `web chat`, a chat app, `group on <app>`, `webhook`. */
    asked_in?: string;
    /** The agent was answering the owner (in a group when `asked_in` says so). */
    by_owner: boolean;
    /** Times the agent asked again since; the first request is kept. */
    again: number;
  };
  /** The shell variables that get it. */
  variables: string[];
  /** The hosts its value is sent to while the agent's secrets are protected. */
  hosts: string[];
  /**
   * Where in a request to them it goes (`authorization`, `header <name>`,
   * `query <name>`, `path <pattern>`); empty, where a credential goes.
   */
  places: string[];
};

/** Whether the agent holds placeholders for its secrets (issue #233). */
export type SecretsProtection = {
  /** From the agent's next start. */
  on: boolean;
  /** Every agent's are, on this gateway: the owner cannot turn it off. */
  for_every_agent: boolean;
  /** As the running agent started; absent when it is not running. */
  running?: boolean;
  /** The egress proxy runs and can put values in. */
  available: boolean;
};

/** `/settings/secrets`: whether every agent's secrets are protected. */
export type SecretsSettingsView = {
  protect: boolean;
  /** The caller may change it: the gateway's operator, and nobody with trust_header. */
  editable: boolean;
  available: boolean;
};

/** `/agents/{id}/secrets`: the agent's secrets and its shell environment. */
export type SecretsView = {
  secrets: SecretView[];
  /** Variable name to text, or `secret:<name>`. */
  shell_env: Record<string, string>;
  /** Secrets can be set: the gateway has LANTING_AGE_KEY. */
  encrypts: boolean;
  /** Values shorter than this are not redacted from tool output. */
  min_redacted_chars: number;
  /** MCP servers that refer to secrets but run with the settings of the owner's role: they do not start. */
  refused_mcp_servers: string[];
  protection: SecretsProtection;
};

export type BootstrapView = {
  /** Persona + identity (tone, values, name, purpose). null = file
   * absent or empty. Edits take effect on the agent's next start
   * (the system prompt is frozen while it runs). */
  system: string | null;
  /** Periodic-self-tick instructions. Re-read fresh on every tick
   * (the deliberate exception to the frozen-prompt
   * invariant), so edits take effect at the next heartbeat. */
  heartbeat: string | null;
};

export type AuditEntryView = {
  id: string;
  team_id: string | null;
  user_id: string;
  agent_id: string | null;
  action: string;
  details: Record<string, unknown>;
  created_at: string;
};

export type AuditListResponse = {
  entries: AuditEntryView[];
  next_before: string | null;
};

// The gateway answers errors with `{"error": "<kind>: <message>"}`; the
// kind repeats the status, so only the message is shown.
const ERROR_KINDS = /^(bad request|forbidden|conflict|too many requests|unavailable): /i;
const MAX_ERROR_LENGTH = 300;

/** The dashboard's own words for an error, in its language. */
function errorWords() {
  const language = current();
  return createTranslator({ locale: language, messages: messages[language] as Messages, namespace: "errors" });
}

// Said in the dashboard's language; what the gateway says stays its own.
function statusMessage(status: number): string {
  const t = errorWords();
  if (status === 401) return t("signedOut");
  if (status === 403) return t("forbidden");
  if (status === 502 || status === 503 || status === 504) return t("unreachable");
  return t("failed", { status: String(status) });
}

// The gateway's `{"error": ...}` message, or a short plain-text body (the
// dashboard server's own errors, request extractor errors). An HTML page
// from a reverse proxy or SSO login falls back to the status.
export function readableError(status: number, body: string, contentType = ""): string {
  const text = body.trim();
  let message = "";
  if (contentType.includes("json") || text.startsWith("{")) {
    try {
      const parsed: unknown = JSON.parse(text);
      if (parsed && typeof parsed === "object" && "error" in parsed) {
        const { error } = parsed as { error: unknown };
        if (typeof error === "string") message = error.replace(ERROR_KINDS, "");
      }
    } catch {
      // Not the gateway's JSON; fall through to the status.
    }
  } else if (!contentType.includes("html") && !text.startsWith("<")) {
    message = text;
  }
  if (!message) return statusMessage(status);
  return message.length > MAX_ERROR_LENGTH
    ? `${message.slice(0, MAX_ERROR_LENGTH)}…`
    : message;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    public body: string,
    contentType = "",
    message?: string,
  ) {
    super(message ?? readableError(status, body, contentType));
  }
}

export type AuthInfo = {
  /** The dashboard asks for a login; to a browser that has none, all it is told. */
  login?: boolean;
  identity_header: string;
  trust_header: boolean;
  /** Absent on gateways that do not report their version. */
  version?: string;
  /** A newer release the gateway found, as its tag; null when none. */
  newer_release?: string | null;
};

async function request<T>(
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const res = await fetch(`${BASE}${path}`, {
    ...init,
    headers: {
      "Content-Type": "application/json",
      ...(init.headers ?? {}),
    },
    cache: "no-store",
  });
  if (!res.ok) {
    signedOut(res);
    throw new ApiError(res.status, await res.text(), res.headers.get("content-type") ?? "");
  }
  // 204 No Content has no body.
  if (res.status === 204) return undefined as T;
  // A sign-in page from an SSO proxy whose session expired arrives as 200.
  const type = res.headers.get("content-type") ?? "";
  if (!type.includes("json")) {
    throw new ApiError(
      res.status,
      await res.text(),
      type,
      errorWords()("notGateway"),
    );
  }
  return (await res.json()) as T;
}

function qs(params: Record<string, string | number | undefined>): string {
  const entries = Object.entries(params).filter(
    ([, v]) => v !== undefined && v !== "",
  );
  if (entries.length === 0) return "";
  const usp = new URLSearchParams();
  for (const [k, v] of entries) usp.set(k, String(v));
  return `?${usp.toString()}`;
}

/** `/me/timezone`: the zone the caller's agents tell the time in. */
export type TimezoneView = {
  timezone: string;
  /** The caller chose it; otherwise it is the gateway host's. */
  chosen: boolean;
  host: string;
};

/** A webhook of an agent: an address outside systems call (issue #236). */
export type WebhookView = {
  id: string;
  name: string;
  /** Where it is called, under the gateway's `listen` address. */
  path: string;
  instructions: string;
  /** `web`, `last`, or a channel's name. */
  deliver: string;
  created_at: string;
  last_called_at: string | null;
  calls: number;
  /** Only when it was just made: not shown again. */
  secret?: string;
};

/** A scheduled task (cron job) of an agent. */
export type CronJobView = {
  id: string;
  name: string;
  prompt: string;
  summary: string;
  next_run_at: string;
  deliver: string;
  enabled: boolean;
  last_run?: { started_at: string; error: string | null };
};

/** `/agents/{id}/approvals`: tools whose every call waits for approval. */
export type ApprovalsView = { tools: string[]; inherited: string[] };

/** Whether a model titles the agent's new chats. */
export type TitlesView = {
  enabled: boolean;
  /** Off by the owner's role: cannot be turned on here. */
  locked: boolean;
  /** The model that writes them; empty for the agent's own. */
  model: string;
};

/**
 * What the owner always allows in a conversation not theirs (issue #255): a
 * tool's results (`input` empty) or one exact call.
 */
export type Access = {
  scope: string;
  tool: string;
  input: string;
  channel?: string;
  account?: string;
  sender?: string;
  /** What not to say there; empty for nothing. */
  rule: string;
  allowed_at: string;
};

/** One capability that costs model calls; locked when the owner's role has it off. */
export type Capability = { enabled: boolean; locked: boolean };

/** What an agent may do beyond its own turn (issue #222). */
export type CapabilitiesView = { subagents: Capability; agent_queries: Capability };

/** A one-time code that links a chat-app account to the caller (issue #182). */
export type PairingCode = {
  /** The invite's id, for an invite code made on the access page. */
  id?: string;
  channel: string;
  account_id: string;
  code: string;
  /** Opens the bot with the code, when the bot's username is known. */
  link?: string;
  expires_at: string;
};

/** Who can reach one of an agent's bots (issue #231). */
export type AccountAccess = {
  channel: string;
  account_id: string;
  dm_policy: "allowlist" | "open";
  /** Listed in config.toml, removed only there. */
  allow_from: string[];
  /** `yours`: connected to the owner's Lanting account, which removing does not shut out. */
  allowed: { sender_id: string; since: string; by_code: boolean; connected: boolean; yours: boolean }[];
  invites: { id: string; status: "active" | "used" | "expired" | "revoked"; created_at: string; expires_at: string; used_by?: string }[];
  /** `group`: a group turned away (issue #263), with what it is called and the server it is part of (issue #287). */
  refused: {
    sender_id: string;
    group: boolean;
    first_at: string;
    last_at: string;
    count: number;
    said: string;
    title?: string;
    space?: { id: string; title: string };
  }[];
  group_policy: "off" | "allowlist" | "open";
  /** Groups in config.toml, removed only there. */
  allow_groups: string[];
  /** Groups let in by the owner (`owner`), or used while the account was open (`open`). */
  groups: {
    group_id: string;
    title: string;
    source: "owner" | "open";
    since: string;
    /** Whether the bot sees every message there; null when its adapter has not said since the gateway started. */
    sees_all: boolean | null;
    /** A server let in as a whole, every channel in it (issue #287). */
    space: boolean;
    /** The server a channel let in is part of. */
    in_space?: { id: string; title: string };
  }[];
};

export type ChannelAccessView = {
  accounts: AccountAccess[];
  notify_unpaired: boolean;
  /** Whether the caller may set the bots' policies: the gateway's operator, and nobody with trust_header. */
  editable: boolean;
};

/** A change of one bot's policies; what is left out stays as it is. */
export type PolicyChange = {
  dm_policy?: AccountAccess["dm_policy"];
  group_policy?: AccountAccess["group_policy"];
};

/** One sender of one of an agent's bots. */
export type SenderRef = { channel: string; account_id: string; sender_id: string; group?: boolean };

/** One of the caller's chats with an agent in a chat app they linked (issue
 *  #184), or, with channel "agent", one of the agent's with another agent of
 *  theirs (issue #460): its id and name are the account and the sender, the
 *  name empty once it is deleted. */
export type ChannelChat = ChatSummary & {
  channel: string;
  account_id: string;
  sender_id: string;
  /** Pass back to read it, switch its versions or move it to the web. */
  scope: string;
};

/** A chat-app account linked to the caller. */
export type ChannelLinkView = {
  channel: string;
  sender_id: string;
  linked_at: string;
};

/** Whether an agent's workspace can be browsed (issue #177). */
export type WorkspaceAccess = {
  /** `[workspace] browse` in the gateway's config.toml. */
  gateway: boolean;
  /** The owner's switch for this agent. */
  agent: boolean;
  /** Both: the workspace page is there. */
  enabled: boolean;
};

export type WorkspaceEntry = {
  name: string;
  kind: "dir" | "file" | "link" | "other";
  size?: number;
  /** Unix seconds. */
  modified?: number;
  /** Where a link points, as written; never followed. */
  target?: string;
};

export type WorkspaceListing = {
  path: string;
  entries: WorkspaceEntry[];
  /** More entries than were listed. */
  truncated: boolean;
};

/** Dreaming passes' defaults for agents that set none (issue #336). */
export type DreamingDefaultsView = {
  every_hours: number;
  idle_minutes: number;
  /** The caller may change them: the gateway's operator, and nobody with trust_header. */
  editable: boolean;
};

/** How often a dreaming pass may run, in hours, as the pages offer it: `0` never. */
export const DREAMING_EVERY: readonly number[] = [0, 6, 24, 72, 168];

/** The gateway's workspace browsing switch. */
export type BrowseView = {
  browse: boolean;
  /** The caller may change it: the gateway's operator, and nobody with trust_header. */
  editable: boolean;
};

/** Where a file of agent `agentId`'s workspace is fetched or downloaded. */
export function workspaceFileUrl(agentId: string, path: string): string {
  return `${BASE}/agents/${agentId}/workspace/file?path=${encodeURIComponent(path)}`;
}

/** Where the skills of an agent are, or those for every agent. */
const skillsOf = (agentId: string | null) => (agentId === null ? "/skills" : `/agents/${agentId}/skills`);

export const api = {
  /** What model calls used (issue #235): the caller's, or `user`'s (`all`) for the gateway's owner. */
  usage: (days = 30, user?: string) => request<UsageView>(`/usage${qs({ days, user })}`),
  me: () => request<MeView>("/me"),
  /** The dashboard's login (issue #453). */
  login: {
    signIn: (name: string, password: string) =>
      request<void>("/login", { method: "POST", body: JSON.stringify({ name, password }) }),
    signOut: () => request<void>("/login/out", { method: "POST" }),
    /** Whose a link is; 409 when it is not good (any more). */
    link: (token: string) =>
      request<LinkView>("/login/link", { method: "POST", body: JSON.stringify({ token }) }),
    usePassword: (token: string, password: string) =>
      request<void>("/login/link/password", { method: "POST", body: JSON.stringify({ token, password }) }),
    settings: () => request<LoginSettings>("/settings/login"),
    turnOn: (name: string, password: string) =>
      request<void>("/settings/login/on", { method: "POST", body: JSON.stringify({ name, password }) }),
    turnOff: (password: string) =>
      request<void>("/settings/login/off", { method: "POST", body: JSON.stringify({ password }) }),
    changePassword: (present: string, password: string) =>
      request<void>("/me/password", { method: "PUT", body: JSON.stringify({ present, password }) }),
    sessions: () => request<LoginSession[]>("/me/sessions"),
    /** Sign out the browser `id`, or with `null` all but this one. */
    endSession: (id: string | null) =>
      request<void>(id === null ? "/me/sessions" : `/me/sessions/${id}`, { method: "DELETE" }),
    people: () => request<PersonView[]>("/people"),
    add: (name: string, displayName: string) =>
      request<NewLink>("/people", { method: "POST", body: JSON.stringify({ name, display_name: displayName }) }),
    newLink: (id: string) => request<NewLink>(`/people/${id}/link`, { method: "POST" }),
    setDisabled: (id: string, disabled: boolean) =>
      request<void>(`/people/${id}/disabled`, { method: "PUT", body: JSON.stringify({ disabled }) }),
    /** Whom someone reaches and who reaches them, with why (issue #459). */
    personReach: (id: string) => request<PersonReachView>(`/people/${id}/reach`),
    lines: () => request<LineView[]>("/people/lines"),
    addLine: (body: { from: string; to: string; both_ways: boolean; reason: string; days: number }) =>
      request<{ id: string }>("/people/lines", { method: "POST", body: JSON.stringify(body) }),
    removeLine: (id: string) => request<void>(`/people/lines/${id}`, { method: "DELETE" }),
    keepLine: (id: string) => request<void>(`/people/lines/${id}/keep`, { method: "POST" }),
    /** The teams as a tree, each with its lead and people (the operator's). */
    tree: () => request<TreeTeamView[]>("/people/tree"),
    setReach: (id: string, by_list: boolean, allowed: string[]) =>
      request<void>(`/people/${id}/reach`, { method: "PUT", body: JSON.stringify({ by_list, allowed }) }),
  },
  tasks: {
    list: () => request<TasksView>("/tasks"),
    waiting: () => request<{ enabled: boolean; waiting: number }>("/tasks/waiting"),
    send: (body: {
      to: string[];
      text: string;
      due_at?: string;
      remind_minutes?: number;
      remind_most?: number;
      kind?: "task" | "notice";
    }) =>
      request<{ ids: string[] }>("/tasks", { method: "POST", body: JSON.stringify(body) }),
    answer: (id: string, answer: "acknowledged" | "done" | "stuck", text?: string) =>
      request<void>(`/tasks/${id}/answer`, { method: "POST", body: JSON.stringify({ answer, text }) }),
    withdraw: (id: string) => request<void>(`/tasks/${id}/withdraw`, { method: "POST" }),
    reopen: (id: string) => request<void>(`/tasks/${id}/reopen`, { method: "POST" }),
    remind: (id: string) => request<void>(`/tasks/${id}/remind`, { method: "POST" }),
    /** Send what the reader's agent drafted; `stale` when it wants `again`. */
    sendDraft: (batch: string, again: boolean) =>
      request<{ sent?: string[]; stale?: "due" | "old" }>(`/tasks/drafts/${batch}/send`, {
        method: "POST",
        body: JSON.stringify({ again }),
      }),
    dropDraft: (batch: string) => request<void>(`/tasks/drafts/${batch}/drop`, { method: "POST" }),
    sendAnswerDraft: (id: string) => request<void>(`/tasks/answer-drafts/${id}/send`, { method: "POST" }),
    dropAnswerDraft: (id: string) => request<void>(`/tasks/answer-drafts/${id}/drop`, { method: "POST" }),
    switch: () => request<{ enabled: boolean; editable: boolean }>("/settings/tasks"),
    setSwitch: (enabled: boolean) =>
      request<{ enabled: boolean; editable: boolean }>("/settings/tasks", {
        method: "PUT",
        body: JSON.stringify({ enabled }),
      }),
  },
  requests: {
    list: () => request<RequestsView>("/requests"),
    waiting: () => request<{ waiting: number }>("/requests/waiting"),
    /** Send `answer`, or nothing for `null`. */
    decide: (id: string, answer: string | null, always: boolean) =>
      request<void>(`/requests/${id}/decision`, {
        method: "POST",
        body: JSON.stringify(answer === null ? {} : { answer, always }),
      }),
    withdraw: (id: string) => request<void>(`/requests/${id}`, { method: "DELETE" }),
    /** Send what the reader's agent asked on, as it is or changed, or not. */
    release: (id: string, send: boolean, question?: string) =>
      request<void>(`/requests/${id}/release`, {
        method: "POST",
        body: JSON.stringify(question === undefined ? { send } : { send, question }),
      }),
    /** Send the answer without this file. */
    dropFile: (id: string, file: string) => request<void>(`/requests/${id}/files/${file}`, { method: "DELETE" }),
    /** Ask the reader again before an answer goes to this person. */
    disallow: (user: string) => request<void>(`/requests/allowed/${user}`, { method: "DELETE" }),
  },
  timezone: () => request<TimezoneView>("/me/timezone"),
  channels: {
    pair: (agentId: string) =>
      request<PairingCode[]>(`/agents/${agentId}/pairing`, { method: "POST" }),
    links: () => request<ChannelLinkView[]>("/me/channel-links"),
    /** The caller's chats with `agentId` in the chat apps they linked. */
    chats: (agentId: string) => request<ChannelChat[]>(`/agents/${agentId}/channel-chats`),
    /** Continue channel chat `chat` on the web; there is no way back. */
    move: (agentId: string, chat: string, scope: string) =>
      request<void>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}/move`, {
        method: "POST",
        body: JSON.stringify({ scope }),
      }),
    unlink: (channel: string, sender: string) =>
      request<void>(
        `/me/channel-links?channel=${encodeURIComponent(channel)}&sender=${encodeURIComponent(sender)}`,
        { method: "DELETE" },
      ),
    /** Who can reach the agent's bots (issue #231). */
    access: (agentId: string) => request<ChannelAccessView>(`/agents/${agentId}/channel-access`),
    invite: (agentId: string, channel: string, account_id: string, hours: number) =>
      request<PairingCode>(`/agents/${agentId}/channel-access/invites`, {
        method: "POST",
        body: JSON.stringify({ channel, account_id, hours }),
      }),
    revokeInvite: (agentId: string, invite: string) =>
      request<ChannelAccessView>(`/agents/${agentId}/channel-access/invites/${encodeURIComponent(invite)}`, {
        method: "DELETE",
      }),
    allow: (agentId: string, who: SenderRef) =>
      request<ChannelAccessView>(`/agents/${agentId}/channel-access/senders`, {
        method: "POST",
        body: JSON.stringify(who),
      }),
    remove: (agentId: string, who: SenderRef) =>
      request<ChannelAccessView>(`/agents/${agentId}/channel-access/senders`, {
        method: "DELETE",
        body: JSON.stringify(who),
      }),
    forget: (agentId: string, who: SenderRef) =>
      request<ChannelAccessView>(`/agents/${agentId}/channel-access/refused`, {
        method: "DELETE",
        body: JSON.stringify(who),
      }),
    policy: (agentId: string, account: Pick<AccountAccess, "channel" | "account_id">, change: PolicyChange) =>
      request<ChannelAccessView>(`/agents/${agentId}/channel-access/policy`, {
        method: "PUT",
        body: JSON.stringify({ channel: account.channel, account_id: account.account_id, ...change }),
      }),
  },
  /** The gateway's models and services for pictures, sound and video. */
  media: {
    get: () => request<MediaSettings>("/settings/media"),
    /** Write one section, or take it out with `null`; 409 when they changed
     * since `version`. */
    put: (what: MediaSection, version: string, set: object | null) =>
      request<MediaSettings>(`/settings/media/${what}`, {
        method: "PUT",
        body: JSON.stringify({ version, set }),
      }),
    /** Try it once as it was saved at `version`. */
    check: (what: MediaSection, version: string) =>
      request<MediaCheck>(`/settings/media/${what}/check`, { method: "POST", body: JSON.stringify({ version }) }),
  },

  workspace: {
    access: (agentId: string) => request<WorkspaceAccess>(`/agents/${agentId}/workspace/access`),
    setAccess: (agentId: string, enabled: boolean) =>
      request<WorkspaceAccess>(`/agents/${agentId}/workspace/access`, {
        method: "PUT",
        body: JSON.stringify({ enabled }),
      }),
    list: (agentId: string, path: string) =>
      request<WorkspaceListing>(`/agents/${agentId}/workspace?path=${encodeURIComponent(path)}`),
    /** Dreaming passes' defaults for agents that set none. */
    dreamingDefaults: () => request<DreamingDefaultsView>("/settings/dreaming"),
    setDreamingDefaults: (every_hours: number, idle_minutes: number) =>
      request<DreamingDefaultsView>("/settings/dreaming", {
        method: "PUT",
        body: JSON.stringify({ every_hours, idle_minutes }),
      }),
    browse: () => request<BrowseView>("/settings/workspace"),
    setBrowse: (browse: boolean) =>
      request<BrowseView>("/settings/workspace", { method: "PUT", body: JSON.stringify({ browse }) }),
  },
  titles: {
    get: (agentId: string) => request<TitlesView>(`/agents/${agentId}/titles`),
    put: (agentId: string, enabled: boolean) =>
      request<TitlesView>(`/agents/${agentId}/titles`, {
        method: "PUT",
        body: JSON.stringify({ enabled }),
      }),
  },
  access: {
    get: (agentId: string) => request<{ allowed: Access[] }>(`/agents/${agentId}/access`),
    put: (agentId: string, allowed: Pick<Access, "scope" | "tool" | "input">, rule: string | null) =>
      request<{ allowed: Access[] }>(`/agents/${agentId}/access`, {
        method: "PUT",
        body: JSON.stringify({ scope: allowed.scope, tool: allowed.tool, input: allowed.input, rule }),
      }),
  },
  capabilities: {
    get: (agentId: string) => request<CapabilitiesView>(`/agents/${agentId}/capabilities`),
    put: (agentId: string, change: Partial<Record<keyof CapabilitiesView, boolean>>) =>
      request<CapabilitiesView>(`/agents/${agentId}/capabilities`, {
        method: "PUT",
        body: JSON.stringify(change),
      }),
  },
  approvals: {
    get: (agentId: string) => request<ApprovalsView>(`/agents/${agentId}/approvals`),
    put: (agentId: string, tools: string[]) =>
      request<ApprovalsView>(`/agents/${agentId}/approvals`, {
        method: "PUT",
        body: JSON.stringify({ tools }),
      }),
  },
  cron: {
    list: (agentId: string) => request<CronJobView[]>(`/agents/${agentId}/cron`),
    setEnabled: (agentId: string, jobId: string, enabled: boolean) =>
      request<CronJobView>(`/agents/${agentId}/cron/${jobId}`, {
        method: "PATCH",
        body: JSON.stringify({ enabled }),
      }),
    remove: (agentId: string, jobId: string) =>
      request<void>(`/agents/${agentId}/cron/${jobId}`, { method: "DELETE" }),
    runNow: (agentId: string, jobId: string) =>
      request<{ run_id: string }>(`/agents/${agentId}/cron/${jobId}/run`, { method: "POST" }),
  },
  webhooks: {
    list: (agentId: string) => request<WebhookView[]>(`/agents/${agentId}/webhooks`),
    create: (agentId: string, made: { name: string; instructions: string; deliver: string }) =>
      request<WebhookView>(`/agents/${agentId}/webhooks`, {
        method: "POST",
        body: JSON.stringify(made),
      }),
    update: (agentId: string, id: string, change: { instructions: string; deliver: string }) =>
      request<WebhookView>(`/agents/${agentId}/webhooks/${id}`, {
        method: "PATCH",
        body: JSON.stringify(change),
      }),
    remove: (agentId: string, id: string) =>
      request<void>(`/agents/${agentId}/webhooks/${id}`, { method: "DELETE" }),
  },
  secrets: {
    list: (agentId: string) => request<SecretsView>(`/agents/${agentId}/secrets`),
    /** With `env`, shell commands get it as that variable. */
    set: (agentId: string, name: string, value: string, env?: string) =>
      request<SecretsView>(`/agents/${agentId}/secrets/${encodeURIComponent(name)}`, {
        method: "PUT",
        body: JSON.stringify(env ? { value, env } : { value }),
      }),
    remove: (agentId: string, name: string) =>
      request<SecretsView>(`/agents/${agentId}/secrets/${encodeURIComponent(name)}`, { method: "DELETE" }),
    setShellEnv: (agentId: string, env: Record<string, string>) =>
      request<SecretsView>(`/agents/${agentId}/shell-env`, {
        method: "PUT",
        body: JSON.stringify({ env }),
      }),
    /** The hosts the secret's value is sent to while protected. */
    setHosts: (agentId: string, name: string, hosts: string[]) =>
      request<SecretsView>(`/agents/${agentId}/secrets/${encodeURIComponent(name)}/hosts`, {
        method: "PUT",
        body: JSON.stringify({ hosts }),
      }),
    /** Where in a request the secret's value goes while protected. */
    setPlaces: (agentId: string, name: string, places: string[]) =>
      request<SecretsView>(`/agents/${agentId}/secrets/${encodeURIComponent(name)}/places`, {
        method: "PUT",
        body: JSON.stringify({ places }),
      }),
    settings: () => request<SecretsSettingsView>("/settings/secrets"),
    setProtectAll: (protect: boolean) =>
      request<SecretsSettingsView>("/settings/secrets", {
        method: "PUT",
        body: JSON.stringify({ protect }),
      }),
  },
  /** The language the caller reads the dashboard in; null for the browser's. */
  setLanguage: (language: "en" | "zh" | null) =>
    request<{ language: "en" | "zh" | null }>("/me/language", {
      method: "PUT",
      body: JSON.stringify({ language }),
    }),
  /** The theme the caller sees the dashboard in; null for the system's. */
  setTheme: (theme: "light" | "dark" | null) =>
    request<{ theme: "light" | "dark" | null }>("/me/theme", {
      method: "PUT",
      body: JSON.stringify({ theme }),
    }),
  setTimezone: (timezone: string | null) =>
    request<TimezoneView>("/me/timezone", {
      method: "PUT",
      body: JSON.stringify({ timezone }),
    }),
  authInfo: () => request<AuthInfo>("/auth/info"),
  search: {
    get: () => request<SearchStatus>("/search"),
    agent: (agentId: string) => request<AgentWebView>(`/agents/${agentId}/web`),
    patchAgent: (agentId: string, patch: AgentWebPatch) =>
      request<AgentWebView>(`/agents/${agentId}/web`, {
        method: "PATCH",
        body: JSON.stringify(patch),
      }),
    myDomains: () => request<MyDomainsView>("/me/domains"),
    putMyDomains: (lists: { allowed_domains: string[]; blocked_domains: string[] }) =>
      request<MyDomainsView>("/me/domains", {
        method: "PUT",
        body: JSON.stringify(lists),
      }),
  },

  models: {
    get: () => request<ModelsView>("/llm/models"),
    /** A very short request to `entry`, saved or not, with its thinking at its default. */
    check: (entry: ModelEntry) =>
      request<ModelCheck>("/llm/models/check", { method: "POST", body: JSON.stringify({ entry }) }),
    /** The models agent `agentId` may use. */
    forAgent: (agentId: string) => request<AgentModels>(`/agents/${agentId}/models`),
    /** Replaces the whole list; the gateway writes it to config.toml. */
    put: (body: {
      version: string;
      default_model: string | null;
      title_model: string | null;
      models: ModelEntry[];
    }) =>
      request<ModelsView>("/llm/models", {
        method: "PUT",
        body: JSON.stringify(body),
      }),
  },
  myAuditLog: (before?: string, limit = 100) =>
    request<AuditListResponse>(`/me/audit-log${qs({ before, limit })}`),

  agents: {
    list: () => request<AgentView[]>("/agents"),
    /** Others reach the reader through this agent. */
    makeMain: (id: string) => request<void>(`/agents/${id}/main`, { method: "PUT" }),
    get: (id: string) => request<AgentView>(`/agents/${id}`),
    create: (
      name: string,
      config: Record<string, unknown> = {},
      teamId: string | null = null,
    ) =>
      request<AgentView>("/agents", {
        method: "POST",
        body: JSON.stringify({ name, config, team_id: teamId }),
      }),
    /** PATCH agent — rename and/or shallow-merge config keys.
     * Pass null in a config value to clear that key. */
    patch: (
      id: string,
      patch: { name?: string; config?: Record<string, unknown | null> },
    ) =>
      request<AgentView>(`/agents/${id}`, {
        method: "PATCH",
        body: JSON.stringify(patch),
      }),
    start: (id: string) =>
      request<AgentView>(`/agents/${id}/start`, { method: "POST" }),
    stop: (id: string) =>
      request<AgentView>(`/agents/${id}/stop`, { method: "POST" }),
    delete: (id: string) =>
      request<void>(`/agents/${id}`, { method: "DELETE" }),
  },

  conversation: {
    /** Recent webchat turns for the calling user's stable channel
     * with `agentId`. Newest at the end. Empty when the agent has
     * never been started (`uninitialised: true`) or when this is the
     * user's first chat with this agent. */
    list: (agentId: string, limit = 100, conversation?: string, scope?: string) =>
      request<ConversationResponse>(
        `/agents/${agentId}/conversation?limit=${limit}` +
          (conversation ? `&conversation=${encodeURIComponent(conversation)}` : "") +
          (scope ? `&scope=${encodeURIComponent(scope)}` : ""),
      ),
  },

  /** The chat commands the gateway answers. */
  commands: () => request<ChatCommand[]>("/commands"),
  chats: {
    /** The caller's chats with `agentId`, most recently used first. */
    list: (agentId: string) => request<ChatSummary[]>(`/agents/${agentId}/chats`),
    /** Titles and messages of the caller's chats with `agentId` that have every word of `q`. */
    search: (agentId: string, q: string) =>
      request<ChatSearch>(`/agents/${agentId}/search?q=${encodeURIComponent(q)}`),
    rename: (agentId: string, chat: string, title: string) =>
      request<void>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}`, {
        method: "PATCH",
        body: JSON.stringify({ title }),
      }),
    delete: (agentId: string, chat: string) =>
      request<void>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}`, {
        method: "DELETE",
      }),
    /** A chat's own model and thinking choice; `null` goes back to the default. */
    settings: (agentId: string, chat: string, settings: { model?: string | null; thinking?: string | null }) =>
      request<void>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}`, {
        method: "PATCH",
        body: JSON.stringify(settings),
      }),
    /** What reply `turn` of `chat` did on the way. */
    trace: (agentId: string, chat: string, turn: string, scope?: string) =>
      request<TurnTrace>(
        `/agents/${agentId}/chats/${encodeURIComponent(chat)}/turns/${encodeURIComponent(turn)}/trace` +
          (scope ? `?scope=${encodeURIComponent(scope)}` : ""),
      ),
    /** What the chat's replies changed in the workspace from `turn` on;
     * the agent's owner only. */
    changedFiles: (agentId: string, chat: string, turn: string) =>
      request<ChangedFiles>(
        `/agents/${agentId}/chats/${encodeURIComponent(chat)}/files?turn=${encodeURIComponent(turn)}`,
      ),
    /** What was put back for the chat, and can be undone. */
    restores: (agentId: string, chat: string) =>
      request<{ restores: { id: string; at: string; files: string[] }[] }>(
        `/agents/${agentId}/chats/${encodeURIComponent(chat)}/restores`,
      ),
    restoreFiles: (agentId: string, chat: string, what: RestoreWhat) =>
      request<RestoredFiles>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}/files`, {
        method: "POST",
        body: JSON.stringify(what),
      }),
    /** Continue `chat` from the branch of `turn`, at its newest turn. */
    branch: (agentId: string, chat: string, turn: string, scope?: string) =>
      request<void>(`/agents/${agentId}/chats/${encodeURIComponent(chat)}/branch`, {
        method: "POST",
        body: JSON.stringify(scope ? { turn, scope } : { turn }),
      }),
  },

  bootstrap: {
    /** Read SOUL.md / HEARTBEAT.md from the agent's
     * workspace. Each field is `null` when
     * the file doesn't exist or is empty. (The `system` field name is
     * kept for backward compat; it maps to SOUL.md on disk.) */
    get: (agentId: string) =>
      request<BootstrapView>(`/agents/${agentId}/bootstrap`),
    /** Write any non-null field. Empty string is treated as "delete
     * the file" — same semantics as the runtime ("absent or empty =
     * skip this section"). SOUL.md changes take effect on the
     * agent's next start (frozen-prompt invariant);
     * HEARTBEAT.md is re-read on every tick. */
    put: (agentId: string, patch: Partial<BootstrapView>) =>
      request<BootstrapView>(`/agents/${agentId}/bootstrap`, {
        method: "PUT",
        body: JSON.stringify(patch),
      }),
  },

  mcp: {
    /** Read the agent's MCP whitelist + `can_use_mcp` flag + the list
     * of binaries currently installed at /usr/share/lanting/mcp-servers/. */
    get: (agentId: string) => request<McpView>(`/agents/${agentId}/mcp`),
    /** Patch the MCP config. `servers` is a full replacement when
     * present (omit to leave it untouched). Effects land on the
     * agent's next start. */
    patch: (
      agentId: string,
      patch: {
        can_use_mcp?: boolean;
        servers?: Record<string, McpServerConfig>;
      },
    ) =>
      request<McpView>(`/agents/${agentId}/mcp`, {
        method: "PATCH",
        body: JSON.stringify(patch),
      }),
    /** Start connecting a server whose auth is OAuth: where to send the browser. */
    connect: (agentId: string, server: string) =>
      request<{ authorization_url: string }>(
        `/agents/${agentId}/mcp/${encodeURIComponent(server)}/oauth`,
        { method: "POST" },
      ),
    /** Forget the server's OAuth tokens. */
    disconnect: (agentId: string, server: string) =>
      request<void>(`/agents/${agentId}/mcp/${encodeURIComponent(server)}/oauth`, {
        method: "DELETE",
      }),
  },

  outbox: {
    /** The files the agent sent in chat `conversation`, oldest first. */
    list: (agentId: string, conversation?: string) =>
      request<SentFile[]>(
        `/agents/${agentId}/outbox${conversation ? `?conversation=${encodeURIComponent(conversation)}` : ""}`,
      ),
  },

  files: {
    /** Upload `file` to the agent's inbox for a chat message. */
    upload: async (agentId: string, file: File): Promise<Attachment> => {
      const res = await fetch(
        `${BASE}/agents/${agentId}/files?name=${encodeURIComponent(file.name)}`,
        {
          method: "POST",
          body: file,
          // A page on another site cannot set this header, so it cannot
          // post files in the owner's name.
          headers: { "Content-Type": file.type || "application/octet-stream", "X-Lanting-Upload": "1" },
          cache: "no-store",
        },
      );
      if (!res.ok) {
        signedOut(res);
        throw new ApiError(res.status, await res.text(), res.headers.get("content-type") ?? "");
      }
      return (await res.json()) as Attachment;
    },
  },

  memory: {
    /** Active entries, at most `limit` (the gateway's default 200, up to 1000). */
    list: (agentId: string, kind?: MemoryKind, limit?: number) => {
      const params = new URLSearchParams();
      if (kind) params.set("kind", kind);
      if (limit) params.set("limit", String(limit));
      const query = params.toString();
      return request<MemoryListResponse>(`/agents/${agentId}/memory${query ? `?${query}` : ""}`);
    },
    /**
     * DELETE the memory row for `key`. Routes through the agent socket
     * (agent.db is single-writer). The runtime must be
     * running; offline agents return 409.
     */
    forget: (agentId: string, key: string) =>
      request<void>(
        `/agents/${agentId}/memory/${encodeURIComponent(key)}`,
        { method: "DELETE" },
      ),
    /** Topic pages (issue #337): the index. 409 while the agent is stopped. */
    pages: (agentId: string) => request<{ pages: PageHead[] }>(`/agents/${agentId}/pages`),
    /** A topic page, its links and earlier versions; 404 when there is none. */
    page: (agentId: string, slug: string) =>
      request<PageView>(`/agents/${agentId}/pages/${encodeURIComponent(slug)}`),
    /** Save a page as you wrote it, over the `version` read (none for a new
     * page): 409 when it changed since or the name is taken. */
    savePage: (
      agentId: string,
      slug: string,
      page: { title: string; summary: string; domain: string; body: string; version?: string | null },
    ) =>
      request<{ written: string; page: TopicPage | null; version: string | null }>(
        `/agents/${agentId}/pages/${encodeURIComponent(slug)}`,
        { method: "PUT", body: JSON.stringify(page) },
      ),
    /** Forget a page, its last version kept. */
    forgetPage: (agentId: string, slug: string) =>
      request<void>(`/agents/${agentId}/pages/${encodeURIComponent(slug)}`, { method: "DELETE" }),
    /** The dreaming pass (issue #336): whether one runs, when the last ran, and its report. 409 while the agent is stopped. */
    dreaming: (agentId: string) => request<DreamingStatus>(`/agents/${agentId}/dreaming`),
    /** Start a dreaming pass now, unless one runs (`started` says). */
    dream: (agentId: string) =>
      request<DreamingStatus>(`/agents/${agentId}/dreaming`, { method: "POST" }),
    /** Apply or decline a proposal of a dreaming pass. 409 when the file
     * changed since or a pass runs. */
    decideProposal: (agentId: string, id: string, approve: boolean) =>
      request<{ outcome: string }>(
        `/agents/${agentId}/dreaming/proposals/${encodeURIComponent(id)}`,
        { method: "POST", body: JSON.stringify({ approve }) },
      ),
    /** Undo a change a chat showed: take entry `after` out and bring
     * entry `before` back. 409 when the memory changed since. */
    undo: (agentId: string, key: string, before?: string, after?: string) =>
      request<void>(`/agents/${agentId}/memory/${encodeURIComponent(key)}/undo`, {
        method: "POST",
        body: JSON.stringify({ before: before ?? null, after: after ?? null }),
      }),
    /** Add or edit the memory under `key`, as something the user said. */
    save: (
      agentId: string,
      key: string,
      entry: { value: string; kind: MemoryKind; expiry: MemoryExpiry },
    ) =>
      request<MemoryEntry>(`/agents/${agentId}/memory/${encodeURIComponent(key)}`, {
        method: "PUT",
        body: JSON.stringify(entry),
      }),
    /** Make the memory under `key` private or public; only while it is
     * entry `entry` when given. Owner only; 409 when it changed since. */
    setVisibility: (agentId: string, key: string, visibility: MemoryVisibility, entry?: string) =>
      request<MemoryEntry>(`/agents/${agentId}/memory/${encodeURIComponent(key)}/visibility`, {
        method: "PUT",
        body: JSON.stringify({ visibility, entry: entry ?? null }),
      }),
  },

  skills: {
    list: (agentId: string) =>
      request<SkillListResponse>(`/agents/${agentId}/skills`),
    curatorReports: (agentId: string) =>
      request<CuratorReportsResponse>(`/agents/${agentId}/curator/reports`),
    /** Those every agent is given, and the rules on skills. */
    shared: () => request<SharedSkills>("/skills"),
    setRules: (version: string, rules: SkillRules) =>
      request<SharedSkills>("/skills/rules", { method: "PUT", body: JSON.stringify({ version, rules }) }),
    /** Show what a .md, .zip or .tar.gz file would install: in an agent, or,
     * with `null`, for every agent. */
    upload: async (agentId: string | null, file: File): Promise<SkillPackage> => {
      const res = await fetch(
        `${BASE}${skillsOf(agentId)}/packages?name=${encodeURIComponent(file.name)}`,
        {
          method: "POST",
          body: file,
          headers: { "Content-Type": "application/octet-stream", "X-Lanting-Upload": "1" },
          cache: "no-store",
        },
      );
      if (!res.ok) {
        signedOut(res);
        throw new ApiError(res.status, await res.text(), res.headers.get("content-type") ?? "");
      }
      return (await res.json()) as SkillPackage;
    },
    /** The same of what is at an address. */
    fetch: (agentId: string | null, url: string) =>
      request<SkillPackage>(`${skillsOf(agentId)}/packages/fetch`, {
        method: "POST",
        body: JSON.stringify({ url }),
      }),
    install: (agentId: string | null, id: string, skills: SkillToInstall[]) =>
      request<InstallOutcome[]>(`${skillsOf(agentId)}/packages/${id}/install`, {
        method: "POST",
        body: JSON.stringify({ skills }),
      }),
    dismiss: (agentId: string | null, id: string) =>
      request<void>(`${skillsOf(agentId)}/packages/${id}`, { method: "DELETE" }),
    /** Move a skill's directory out of `skills/`, to `.archive/`. */
    remove: (agentId: string | null, dir: string) =>
      request<void>(`${skillsOf(agentId)}/dirs/${encodeURIComponent(dir)}`, { method: "DELETE" }),
    /** Pin a skill — curator will skip it. */
    pin: (agentId: string, name: string) =>
      request<void>(
        `/agents/${agentId}/skills/${encodeURIComponent(name)}/pin`,
        { method: "POST" },
      ),
    unpin: (agentId: string, name: string) =>
      request<void>(
        `/agents/${agentId}/skills/${encodeURIComponent(name)}/unpin`,
        { method: "POST" },
      ),
  },

  credentials: {
    list: () => request<CredentialView[]>("/credentials"),
    create: (
      provider: string,
      api_key: string,
      priority = 10,
      limits: Record<string, unknown> = {},
    ) =>
      request<CredentialView>("/credentials", {
        method: "POST",
        body: JSON.stringify({ provider, api_key, priority, limits }),
      }),
    delete: (id: string) =>
      request<void>(`/credentials/${id}`, { method: "DELETE" }),
  },

  // ---- Team management ----------------------------------

  teams: {
    list: () => request<TeamView[]>("/teams"),
    get: (id: string) => request<TeamView>(`/teams/${id}`),
    create: (name: string) =>
      request<TeamView>("/teams", {
        method: "POST",
        body: JSON.stringify({ name }),
      }),
    /** Let everyone reach its people, or only its own (the operator's). */
    setOpen: (id: string, open: boolean) =>
      request<void>(`/teams/${id}/open`, { method: "PUT", body: JSON.stringify({ open }) }),
    /** Which of its people leads a team, or none (the operator's). */
    setLead: (id: string, user: string | null) =>
      request<void>(`/teams/${id}/lead`, { method: "PUT", body: JSON.stringify({ user }) }),
    rename: (id: string, name: string) =>
      request<TeamView>(`/teams/${id}`, {
        method: "PATCH",
        body: JSON.stringify({ name }),
      }),
    delete: (id: string) =>
      request<void>(`/teams/${id}`, { method: "DELETE" }),
    listAgents: (id: string) =>
      request<TeamAgentView[]>(`/teams/${id}/agents`),
    usage: (id: string, days = 30) =>
      request<TeamUsageResponse>(`/teams/${id}/usage${qs({ days })}`),
    auditLog: (id: string, before?: string, limit = 100) =>
      request<AuditListResponse>(
        `/teams/${id}/audit-log${qs({ before, limit })}`,
      ),

    members: {
      list: (teamId: string) =>
        request<MemberView[]>(`/teams/${teamId}/members`),
      add: (teamId: string, user_id: string, role_id: string) =>
        request<MemberView>(`/teams/${teamId}/members`, {
          method: "POST",
          body: JSON.stringify({ user_id, role_id }),
        }),
      patch: (teamId: string, userId: string, role_id: string) =>
        request<MemberView>(`/teams/${teamId}/members/${userId}`, {
          method: "PATCH",
          body: JSON.stringify({ role_id }),
        }),
      remove: (teamId: string, userId: string) =>
        request<void>(`/teams/${teamId}/members/${userId}`, {
          method: "DELETE",
        }),
    },

    roles: {
      list: (teamId: string) => request<RoleView[]>(`/teams/${teamId}/roles`),
      create: (teamId: string, name: string, policy?: PolicyView) =>
        request<RoleView>(`/teams/${teamId}/roles`, {
          method: "POST",
          body: JSON.stringify({ name, policy }),
        }),
      patch: (teamId: string, roleId: string, policy: PolicyView) =>
        request<RoleView>(`/teams/${teamId}/roles/${roleId}`, {
          method: "PATCH",
          body: JSON.stringify({ policy }),
        }),
      delete: (teamId: string, roleId: string) =>
        request<void>(`/teams/${teamId}/roles/${roleId}`, {
          method: "DELETE",
        }),
    },

    credentials: {
      list: (teamId: string) =>
        request<CredentialView[]>(`/teams/${teamId}/credentials`),
      create: (
        teamId: string,
        provider: string,
        api_key: string,
        priority = 10,
        limits: Record<string, unknown> = {},
      ) =>
        request<CredentialView>(`/teams/${teamId}/credentials`, {
          method: "POST",
          body: JSON.stringify({ provider, api_key, priority, limits }),
        }),
      patch: (
        teamId: string,
        credId: string,
        patch: { priority?: number; limits?: Record<string, unknown>; enabled?: boolean },
      ) =>
        request<CredentialView>(`/teams/${teamId}/credentials/${credId}`, {
          method: "PATCH",
          body: JSON.stringify(patch),
        }),
      delete: (teamId: string, credId: string) =>
        request<void>(`/teams/${teamId}/credentials/${credId}`, {
          method: "DELETE",
        }),
    },
  },
};

export const LLM_PROVIDERS: readonly string[] = ["anthropic", "openai", "openrouter", "gemini"];

/** Web search backends whose keys are stored as `search:<name>`. */
export const SEARCH_PROVIDERS: readonly string[] = ["brave", "tavily", "exa"];

export function isSearchCredential(credentialProvider: string): boolean {
  return credentialProvider.startsWith("search:");
}

// Credentials are stored as `llm:<provider>` or a bare name; channel and
// SaaS tokens are not LLM keys.
export function llmProvider(credentialProvider: string): string | null {
  const name = credentialProvider.startsWith("llm:")
    ? credentialProvider.slice(4)
    : credentialProvider;
  return LLM_PROVIDERS.includes(name) ? name : null;
}

export function modelProvider(id: string | null | undefined): string | null {
  const provider = id?.split(":")[0];
  return provider ? provider : null;
}

/** The endpoint of [llm.endpoints] named `provider`, which needs no key. */
export function endpointOf(
  view: ModelsView | null | undefined,
  provider: string | null,
): ModelEndpoint | undefined {
  return view?.endpoints?.find((e) => e.name === provider);
}

export type KeyScopes = { own: Set<string>; teams: Map<string, Set<string>> };

function enabledProviders(creds: CredentialView[]): Set<string> {
  const out = new Set<string>();
  for (const c of creds) {
    const provider = llmProvider(c.provider);
    if (c.enabled && provider) out.add(provider);
  }
  return out;
}

// Rejects when a list cannot be read, so callers show no coverage rather
// than a false gap; only a team the user has just left (403) counts as empty.
export async function keyScopes(teams: TeamView[]): Promise<KeyScopes> {
  const [own, ...shared] = await Promise.all([
    api.credentials.list(),
    ...teams.map((t) =>
      api.teams.credentials.list(t.id).catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 403) return [] as CredentialView[];
        throw e;
      }),
    ),
  ]);
  return {
    own: enabledProviders(own),
    teams: new Map(teams.map((t, i) => [t.id, enabledProviders(shared[i])])),
  };
}

// As the gateway resolves keys: the owner's own, plus the agent's team, or
// every team the owner is in for an agent without a team.
export function reachable(scopes: KeyScopes, teamId: string | null): Set<string> {
  const out = new Set(scopes.own);
  const teams = teamId ? [scopes.teams.get(teamId)] : [...scopes.teams.values()];
  for (const set of teams) for (const p of set ?? []) out.add(p);
  return out;
}
