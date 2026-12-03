"use client";

/**
 * `/agent/settings?id=` — per-agent configuration, as widgets: one tile a
 * question (which model, how often a heartbeat, what memory holds, what
 * waits on the owner), each opening a sheet with its settings. The sheet
 * in view is in the address (`#memory`), and the page's former groups
 * (`#basics`, `#tools`, ...) still open theirs.
 *
 * The PATCH endpoint shallow-merges config keys, so saving "model" doesn't
 * disturb "heartbeat" or any per-agent policy override set elsewhere.
 * Changes apply on the agent's next start: a running runtime keeps its
 * frozen system prompt and policy (spec §9.4).
 */

import { cloneElement, isValidElement, useCallback, useEffect, useId, useRef, useState } from "react";
import {
  Activity,
  ChevronRight,
  Clock,
  Cpu,
  FileText,
  Globe,
  Layers,
  Lock,
  MessageSquare,
  Search,
  Shield,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { Sheet, Tile } from "@/components/Widgets";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import {
  ApiError,
  api,
  type AgentView,
  type AgentWebPatch,
  type AgentWebView,
  type BootstrapView,
  type DreamingChange,
  type DreamingDefaultsView,
  type DreamingProposal,
  type DreamingStatus,
  DREAMING_EVERY,
  dreamingEvery,
  type EmbeddingStatus,
  type McpAuth,
  type McpServerConfig,
  type McpTransport,
  type McpView,
  type ModelsView,
  type CronJobView,
  type ApprovalsView,
  type TitlesView,
  type CapabilitiesView,
  type Access,
  type WorkspaceAccess,
  type PairingCode,
  type ChannelLinkView,
  type ChannelAccessView,
  type AccountAccess,
  type SenderRef,
  type MyDomainsView,
  type TimezoneView,
  type WebhookView,
  type SecretsView,
} from "@/lib/api";
import { confirmed } from "@/components/Confirm";

function useFlash(ms = 4000): [boolean, () => void] {
  const [on, setOn] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );
  const flash = useCallback(() => {
    setOn(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setOn(false), ms);
  }, [ms]);
  return [on, flash];
}

export default function SettingsPage() {
  const id = useSearchParams().get("id") ?? "";
  return <Settings key={id} id={id} />;
}

function Settings({ id }: { id: string }) {
  const router = useRouter();

  const [agent, setAgent] = useState<AgentView | null>(null);
  const [embedding, setEmbedding] = useState<EmbeddingStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, flashSaved] = useFlash();
  const [busy, setBusy] = useState(false);
  // A basics sheet's save failing: shown in the sheet, not under it.
  const [saveError, setSaveError] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);

  // Form state, seeded from the agent on load and again when a sheet
  // closes: a draft left unsaved is dropped, not saved by another sheet.
  const [name, setName] = useState("");
  const [model, setModel] = useState("");
  const [models, setModels] = useState<ModelsView | null>(null);
  const [heartbeatMin, setHeartbeatMin] = useState<string>("");
  const [heartbeatTo, setHeartbeatTo] = useState("last");
  const [language, setLanguage] = useState<"en" | "zh">("en");
  // The sheet open, as the address names it; the tiles read again when one
  // closes, as its settings may have changed.
  const [sheet, setSheet] = useState<SheetId | null>(null);
  const [round, setRound] = useState(0);
  const summary = useSummary(id, round);
  // The sheet shown and the agent as saved, for the address's listener.
  const shownSheet = useRef<SheetId | null>(null);
  const savedAgent = useRef<AgentView | null>(null);
  useEffect(() => {
    shownSheet.current = sheet;
  }, [sheet]);
  useEffect(() => {
    savedAgent.current = agent;
  }, [agent]);
  const linked = [...new Set((summary.links ?? []).map((l) => l.channel))];
  const linksKnown = summary.links !== undefined;

  const seed = useCallback((a: AgentView) => {
    setName(a.name);
    const cfg = a.config as Record<string, unknown>;
    setModel(typeof cfg.model === "string" ? cfg.model : "");
    setLanguage(cfg.language === "zh" ? "zh" : "en");
    const hb = (cfg.heartbeat as Record<string, unknown> | undefined) ?? {};
    const secs = typeof hb.interval_seconds === "number" ? hb.interval_seconds : null;
    setHeartbeatMin(secs ? String(Math.round(secs / 60)) : "");
    setHeartbeatTo(typeof hb.deliver === "string" ? hb.deliver : "last");
  }, []);

  useEffect(() => {
    const look = () => {
      const named = sheetOfHash(window.location.hash);
      // Closed by Back: the tiles read again and drafts go, as on close.
      if (shownSheet.current && !named) {
        setRound((r) => r + 1);
        if (savedAgent.current) seed(savedAgent.current);
      }
      setSheet(named);
    };
    // Back from an MCP server's sign-in: its notice is in the tools sheet.
    const query = new URLSearchParams(window.location.search);
    if (!window.location.hash && query.has("mcp_server")) {
      window.history.replaceState(null, "", `${window.location.pathname}${window.location.search}#tools`);
    }
    look();
    window.addEventListener("hashchange", look);
    return () => window.removeEventListener("hashchange", look);
  }, [seed]);

  // A sheet opened here is marked in its history entry: closing it goes
  // back, so Back does not land on the same page again. One the address
  // opened (a link, a reload) is dropped from it instead.
  const open = (to: SheetId) => {
    setSaveError(null);
    if ((window.history.state as { sheet?: string } | null)?.sheet) {
      window.history.replaceState({ sheet: to }, "", `#${to}`);
    } else {
      window.history.pushState({ sheet: to }, "", `#${to}`);
    }
    setSheet(to);
  };
  const close = useCallback(() => {
    // An MCP sign-in's notice was shown: a reload does not show it again.
    const query = new URLSearchParams(window.location.search);
    const signIn = ["mcp_server", "mcp_oauth", "mcp_oauth_error"].filter((k) => query.has(k));
    if (signIn.length > 0) {
      for (const k of signIn) query.delete(k);
      window.history.replaceState(null, "", `${window.location.pathname}?${query.toString()}`);
    } else if ((window.history.state as { sheet?: string } | null)?.sheet) {
      window.history.back();
    } else if (window.location.hash) {
      window.history.replaceState(null, "", window.location.pathname + window.location.search);
    }
    setSheet(null);
    setRound((r) => r + 1);
    if (agent) seed(agent);
  }, [agent, seed]);

  async function toggleRunning() {
    if (!agent) return;
    setSwitching(true);
    setError(null);
    try {
      setAgent(agent.connected ? await api.agents.stop(id) : await api.agents.start(id));
      setRound((r) => r + 1);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSwitching(false);
    }
  }

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const [a, e] = await Promise.all([api.agents.get(id), api.embedding()]);
        if (cancelled) return;
        setAgent(a);
        setEmbedding(e);
        seed(a);
        // Without the list the picker only offers the current model.
        api.models
          .get()
          .then((m) => {
            if (!cancelled) setModels(m);
          })
          .catch(() => {});
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [id, seed]);

  /** Save what the sheet `part` edits, and nothing another sheet holds. */
  async function saveBasics(part: "general" | "model" | "heartbeat") {
    if (!agent) return;
    if (part === "general" && !name.trim()) {
      setSaveError("Name can't be empty.");
      return;
    }
    setBusy(true);
    setSaveError(null);
    try {
      // A minimal config patch — shallow-merged server-side, so keys not
      // sent stay as they are.
      const config: Record<string, unknown> = {};
      const savedConfig = agent.config as Record<string, unknown>;
      if (part === "model") {
        // Only a changed model is sent: an agent whose model was taken
        // off the list can still be renamed. null clears the key, and the
        // agent then follows the gateway's default model.
        const saved = savedConfig.model;
        if (model !== (typeof saved === "string" ? saved : "")) config.model = model || null;
      }
      if (part === "general") {
        const savedLanguage = savedConfig.language === "zh" ? "zh" : "en";
        if (language !== savedLanguage) config.language = language === "en" ? null : language;
      }
      if (part === "heartbeat") {
        const hbNum = Number(heartbeatMin);
        const heartbeat: Record<string, unknown> = {};
        const savedHeartbeat = (savedConfig.heartbeat as Record<string, unknown> | undefined) ?? {};
        if (heartbeatMin.trim() && Number.isFinite(hbNum) && hbNum > 0) {
          heartbeat.interval_seconds = Math.round(hbNum * 60);
        } else if (heartbeatMin.trim() && typeof savedHeartbeat.interval_seconds === "number") {
          // An interval that is not a number of minutes leaves the saved one.
          heartbeat.interval_seconds = savedHeartbeat.interval_seconds;
        }
        if (heartbeatTo !== "last") heartbeat.deliver = heartbeatTo;
        if (Object.keys(heartbeat).length > 0) {
          config.heartbeat = heartbeat;
        } else if (!heartbeatMin.trim() || typeof savedHeartbeat.deliver === "string") {
          config.heartbeat = null;
        }
      }
      const updated = await api.agents.patch(id, {
        name: part === "general" && name.trim() !== agent.name ? name.trim() : undefined,
        config,
      });
      setAgent(updated);
      seed(updated);
      flashSaved();
    } catch (e) {
      setSaveError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function onDelete() {
    if (!agent) return;
    if (
      !(await confirmed({
        title: `Delete ${agent.name}?`,
        body: "Its workspace, chats, memory and skills are all removed. This cannot be undone.",
        action: "delete agent",
        danger: true,
        typeToConfirm: agent.name,
      }))
    )
      return;
    try {
      await api.agents.delete(id);
      router.push("/");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  if (error && !agent) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-8 sm:px-8 sm:py-12">
        <div
          className="card px-4 py-3 text-sm"
          style={{
            color: "var(--color-ruby)",
            borderColor: "rgba(234, 34, 97, 0.3)",
          }}
        >
          {error}
        </div>
      </div>
    );
  }
  if (!agent) {
    return (
      <div className="px-4 py-8 sm:px-8 sm:py-12" style={{ color: "var(--color-body)" }}>
        loading…
      </div>
    );
  }

  const running = agent.connected;
  const basicsSave = (
    <div className="grid gap-2">
      <div className="flex items-center gap-3">
        <button type="submit" className="btn-primary" disabled={busy}>
          {busy ? "saving…" : "save"}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? "saved · the agent uses it from its next start" : ""}
        </span>
      </div>
      {saveError && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {saveError}
        </p>
      )}
    </div>
  );

  return (
    <div className="mx-auto max-w-5xl px-4 py-8 sm:px-8 sm:py-10">
      <header className="mb-7">
        <Link
          href={`/agent?id=${id}`}
          className="mb-2 inline-block text-sm"
          style={{ color: "var(--color-body)" }}
        >
          ← back to chat
        </Link>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-3">
          <h1 className="display-h1">{agent.name}</h1>
          <span className={`pill ${running ? "pill-running" : agent.status === "error" ? "pill-error" : "pill-stopped"}`}>
            {running ? "running" : agent.status === "error" ? "failed" : "stopped"}
          </span>
          <div className="flex w-full gap-2 sm:ml-auto sm:w-auto">
            <Link href={`/agent?id=${id}`} className="btn-ghost flex-1 text-center sm:flex-none">
              open chat
            </Link>
            <button
              type="button"
              className="btn-quiet flex-1 sm:flex-none"
              disabled={switching}
              onClick={() => void toggleRunning()}
            >
              {switching ? (running ? "stopping…" : "starting…") : running ? "stop" : "start"}
            </button>
          </div>
        </div>
      </header>

      {error && (
        <div
          className="card mb-4 px-4 py-3 text-sm"
          role="alert"
          style={{ color: "var(--color-ruby)", borderColor: "rgba(234, 34, 97, 0.3)" }}
        >
          {error}
        </div>
      )}

      <div className="tile-grid">
        <ToolsTile summary={summary} onOpen={() => open("tools")} />
        <Tile size="s" icon={Cpu} label="model" onOpen={() => open("model")}>
          <span className="datum datum-words">{modelName(model || models?.effective_default || "", models)}</span>
          <span className="caption">
            {[providerOf(model || models?.effective_default || ""), model ? "chosen for this agent" : "the gateway's default"]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </Tile>
        <Tile size="s" icon={Activity} label="heartbeat" onOpen={() => open("heartbeat")}>
          <span className="datum">
            {heartbeatMin.trim() || "30"}
            <span className="datum-unit">min</span>
          </span>
          <span className="caption">{deliverLabel(heartbeatTo)}</span>
        </Tile>
        <Tile
          size="m"
          icon={Layers}
          label="memory"
          pill={
            (summary.dreaming?.proposals?.length ?? 0) > 0 ? (
              <span className="pill pill-attention">needs you</span>
            ) : undefined
          }
          onOpen={() => open("memory")}
        >
          <span className="datum">
            {summary.facts ?? "—"}
            <span className="datum-unit">facts</span>
          </span>
          <span className="caption">
            {summary.dreaming === undefined
              ? ""
              : summary.dreaming.running
                ? "dreaming now"
                : summary.dreaming.last_ran_at
                ? `dreaming ${ago(summary.dreaming.last_ran_at)}${changesNote(summary.dreaming)}`
                : "dreaming has not run yet"}
          </span>
        </Tile>
        <Tile size="m" icon={MessageSquare} label="chat apps" onOpen={() => open("chat-apps")}>
          {!linksKnown ? (
            <span className="datum">—</span>
          ) : linked.length > 0 ? (
            <>
              <span className="datum">
                {linked.length}
                <span className="datum-unit">linked to you</span>
              </span>
              <span className="tile-apps">
                {linked.map((c) => (
                  <span key={c} className="tile-app">
                    {c}
                  </span>
                ))}
              </span>
            </>
          ) : (
            <>
              <span className="datum datum-words">none linked</span>
              <span className="caption">Pair a chat app to talk to the agent there.</span>
            </>
          )}
        </Tile>
        <ScheduleTile jobs={summary.cron} onOpen={() => open("schedule")} />
        <Tile size="m" icon={FileText} label="soul" onOpen={() => open("soul")}>
          {summary.soul ? (
            <>
              <span className="datum datum-quote">“{summary.soul}”</span>
              <span className="caption">SOUL.md, in the prompt of every chat</span>
            </>
          ) : (
            <>
              <span className="datum datum-words">empty</span>
              <span className="caption">SOUL.md: who the agent is, in the prompt of every chat</span>
            </>
          )}
        </Tile>
        <Tile
          size="s"
          icon={Lock}
          label="secrets"
          pill={secretsAsked(summary.secrets) > 0 ? <span className="pill pill-attention">needs you</span> : undefined}
          onOpen={() => open("secrets")}
        >
          <span className="datum">{summary.secrets?.secrets.filter((s) => s.set).length ?? "—"}</span>
          <span className="caption">
            {secretsAsked(summary.secrets) > 0
              ? `${secretsAsked(summary.secrets)} asked for, not set`
              : "for shell commands and MCP"}
          </span>
        </Tile>
        <Tile size="s" icon={Globe} label="general" onOpen={() => open("general")}>
          <span className="datum datum-words">{language === "zh" ? "中文" : "English"}</span>
          <span className="caption">
            {[
              summary.timezone ? zoneName(summary.timezone.timezone) : null,
              summary.titles ? `chat titles ${summary.titles.enabled ? "on" : "off"}` : null,
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </Tile>
      </div>

      <h2 className="mb-2.5 mt-8 text-sm font-medium" style={{ color: "var(--color-label)" }}>
        more
      </h2>
      <div className="row-list">
        <button type="button" className="row-link" aria-haspopup="dialog" onClick={() => open("webhooks")}>
          <Zap aria-hidden="true" />
          <span className="row-link-label">webhooks</span>
          <span className="row-link-value">{summary.webhooks ?? ""}</span>
          <ChevronRight aria-hidden="true" />
        </button>
        <button type="button" className="row-link" aria-haspopup="dialog" onClick={() => open("retrieval")}>
          <Search aria-hidden="true" />
          <span className="row-link-label">memory search</span>
          <span className="row-link-value">
            {embedding ? (embedding.hybrid_enabled ? "keywords and meaning" : "keywords") : ""}
          </span>
          <ChevronRight aria-hidden="true" />
        </button>
      </div>

      <div
        className="mt-8 flex flex-wrap items-center gap-x-6 gap-y-3 border-t pt-5 text-sm"
        style={{ borderColor: "var(--color-border-default)" }}
      >
        <p className="m-0 min-w-0 flex-1 basis-64">
          <span className="block font-medium" style={{ color: "var(--color-heading)" }}>
            delete this agent
          </span>
          Its workspace, chats, memory, skills and scheduled tasks go with it. It cannot be undone.
        </p>
        <button type="button" className="btn-danger" onClick={onDelete}>
          delete agent
        </button>
      </div>

      <SettingsSheet id="general" title="general" icon={Globe} open={sheet === "general"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("general"); }} className="grid gap-6">
          <Field label="Name" hint="Shown in the sidebar and conversation header.">
            <input
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              className="input"
              placeholder="e.g. dev assistant"
              required
            />
          </Field>
          <Field
            label="Language"
            hint="What Havn writes for this agent: the parts of the prompt it adds, and its own messages, such as replies to /model or /new and approval notices. The agent answers people in their own language either way; tool descriptions stay English."
          >
            <select
              value={language}
              onChange={(e) => setLanguage(e.target.value === "zh" ? "zh" : "en")}
              className="input"
              style={{ maxWidth: 200 }}
            >
              <option value="en">English</option>
              <option value="zh">中文</option>
            </select>
          </Field>
          {basicsSave}
        </form>
        <TimezoneEditor />
        <TitlesEditor agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="model" title="model" icon={Cpu} open={sheet === "model"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("model"); }} className="grid gap-6">
          <Field
            label="Model"
            hint="Used for every LLM call of this agent. The list is the gateway's [[llm.models]]; your role's policy may allow only some of them."
          >
            <select value={model} onChange={(e) => setModel(e.target.value)} className="input font-mono">
              <option value="">
                {models?.effective_default ? `gateway default (${models.effective_default})` : "gateway default"}
              </option>
              {(models?.models ?? []).map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label ? `${m.label} (${m.id})` : m.id}
                </option>
              ))}
              {model && !models?.models.some((m) => m.id === model) && (
                <option value={model}>{model} (not in the model list)</option>
              )}
            </select>
            <p className="mt-1.5 text-xs" style={{ color: "var(--color-body)" }}>
              <Link href="/models" className="underline">
                Manage the model list
              </Link>
            </p>
          </Field>
          {basicsSave}
        </form>
      </SettingsSheet>

      <SettingsSheet id="heartbeat" title="heartbeat" icon={Activity} open={sheet === "heartbeat"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("heartbeat"); }} className="grid gap-6">
          <Field
            label="Interval (minutes)"
            hint="How often the agent's heartbeat tick fires (a proactive tick that reads HEARTBEAT.md). Empty = use the default 30 min. Lower bound 1 min."
          >
            <input
              type="number"
              value={heartbeatMin}
              onChange={(e) => setHeartbeatMin(e.target.value)}
              min={1}
              placeholder="30"
              className="input"
              style={{ maxWidth: 160 }}
            />
          </Field>
          <Field
            label="Messages go to"
            hint="Where a heartbeat that has something to say sends it. Each one is also kept in the Heartbeat chat of your web chat. A chat app needs your account there connected (see chat apps)."
          >
            <select
              value={heartbeatTo}
              onChange={(e) => setHeartbeatTo(e.target.value)}
              className="input"
              style={{ maxWidth: 280 }}
            >
              <option value="last">Where you wrote last</option>
              <option value="web">The web chat only</option>
              {[...new Set([...linked, ...(["last", "web"].includes(heartbeatTo) ? [] : [heartbeatTo])])].map((c) => (
                <option key={c} value={c}>
                  {c}
                </option>
              ))}
            </select>
          </Field>
          {basicsSave}
        </form>
        <BootstrapEditor agentId={id} only="heartbeat" />
      </SettingsSheet>

      <SettingsSheet id="memory" title="memory" icon={Layers} open={sheet === "memory"} onClose={close}>
        <div className="row-list">
          <Link href={`/agent/memory?id=${id}`} className="row-link">
            <Layers aria-hidden="true" />
            <span className="row-link-label">open the memory page</span>
            <span className="row-link-value">{summary.facts !== undefined ? `${summary.facts} facts` : ""}</span>
            <ChevronRight aria-hidden="true" />
          </Link>
        </div>
        <DreamingEditor key={running ? "running" : "stopped"} agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="soul" title="soul" icon={FileText} open={sheet === "soul"} onClose={close}>
        <BootstrapEditor agentId={id} only="system" />
      </SettingsSheet>

      <SettingsSheet id="schedule" title="scheduled tasks" icon={Clock} open={sheet === "schedule"} onClose={close}>
        <ScheduledTasks agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="chat-apps" title="chat apps" icon={MessageSquare} open={sheet === "chat-apps"} onClose={close}>
        <ChannelPairing agentId={id} />
        <BotAccess agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="tools" title="tools and permissions" icon={Shield} open={sheet === "tools"} onClose={close}>
        <ApprovalsEditor agentId={id} />
        <AccessEditor agentId={id} />
        <WebAccessEditor agentId={id} />
        <WorkspaceAccessEditor agentId={id} />
        <CapabilitiesEditor agentId={id} />
        <McpEditor key={running ? "running" : "stopped"} agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="secrets" title="secrets" icon={Lock} open={sheet === "secrets"} onClose={close}>
        <SecretsEditor agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="webhooks" title="webhooks" icon={Zap} open={sheet === "webhooks"} onClose={close}>
        <Webhooks agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="retrieval" title="memory search" icon={Search} open={sheet === "retrieval"} onClose={close}>
        {embedding && <RetrievalEditor embedding={embedding} onChange={(next) => setEmbedding(next)} />}
      </SettingsSheet>
    </div>
  );
}

/** The sheets a tile opens, as the address names them. */
const SHEETS = [
  "general",
  "model",
  "heartbeat",
  "memory",
  "soul",
  "schedule",
  "chat-apps",
  "tools",
  "secrets",
  "webhooks",
  "retrieval",
] as const;
type SheetId = (typeof SHEETS)[number];

/** The page's former groups, as links to them still name them. */
const FORMER_GROUPS: Record<string, SheetId> = {
  basics: "general",
  prompt: "soul",
  "chat-apps": "chat-apps",
  tools: "tools",
  secrets: "secrets",
  advanced: "retrieval",
};

/** The sheet the address names, if any. */
function sheetOfHash(hash: string): SheetId | null {
  const name = hash.replace(/^#/, "");
  if ((SHEETS as readonly string[]).includes(name)) return name as SheetId;
  return FORMER_GROUPS[name] ?? null;
}

/** What the tiles show: each read on its own, and again when a sheet closes. */
type Summary = {
  facts?: number;
  dreaming?: DreamingStatus;
  cron?: CronJobView[];
  approvals?: ApprovalsView;
  access?: number;
  web?: AgentWebView;
  workspace?: WorkspaceAccess;
  capabilities?: CapabilitiesView;
  mcp?: McpView;
  secrets?: SecretsView;
  soul?: string | null;
  titles?: TitlesView;
  timezone?: TimezoneView;
  webhooks?: number;
  links?: ChannelLinkView[];
};

function useSummary(id: string, round: number): Summary {
  const [summary, setSummary] = useState<Summary>({});
  useEffect(() => {
    let cancelled = false;
    const take = <K extends keyof Summary>(key: K, value: Promise<Summary[K]>) =>
      value.then(
        (v) => {
          if (!cancelled) setSummary((was) => ({ ...was, [key]: v }));
        },
        () => {},
      );
    void take(
      "facts",
      api.memory.list(id, undefined, 1000).then((r) => r.entries.length),
    );
    void take("dreaming", api.memory.dreaming(id));
    void take("cron", api.cron.list(id));
    void take("approvals", api.approvals.get(id));
    void take(
      "access",
      api.access.get(id).then((r) => r.allowed.length),
    );
    void take("web", api.search.agent(id));
    void take("workspace", api.workspace.access(id));
    void take("capabilities", api.capabilities.get(id));
    void take("mcp", api.mcp.get(id));
    void take("secrets", api.secrets.list(id));
    void take(
      "soul",
      api.bootstrap.get(id).then((b) => firstLine(b.system)),
    );
    void take("titles", api.titles.get(id));
    void take("timezone", api.timezone());
    void take(
      "webhooks",
      api.webhooks.list(id).then((w) => w.length),
    );
    void take("links", api.channels.links());
    return () => {
      cancelled = true;
    };
  }, [id, round]);
  // While a pass runs, the tile looks again every few seconds.
  const dreaming = summary.dreaming;
  useEffect(() => {
    if (!dreaming?.running) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      api.memory.dreaming(id).then(
        (d) => {
          if (!cancelled) setSummary((was) => ({ ...was, dreaming: d }));
        },
        () => {
          if (!cancelled) setSummary((was) => ({ ...was, dreaming: undefined }));
        },
      );
    }, 5000);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [id, dreaming]);
  return summary;
}

/** The first line of `text` with words in it, without Markdown's heading marks. */
function firstLine(text: string | null): string | null {
  const line = (text ?? "")
    .split("\n")
    .map((l) => l.replace(/^#+\s*/, "").trim())
    .find((l) => l.length > 0);
  return line ?? null;
}

/** How long ago `iso` was, as a tile says it. */
function ago(iso: string): string {
  const minutes = Math.round((Date.now() - new Date(iso).getTime()) / 60000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

function changesNote(status: DreamingStatus): string {
  const n = (status.last_changes?.length ?? 0) + (status.last_page_changes?.length ?? 0);
  if (n === 0) return ", nothing changed";
  return `, ${n} ${n === 1 ? "change" : "changes"}`;
}

/** A time zone as a person reads it: UTC for `Etc/UTC`, a city's name with spaces. */
function zoneName(zone: string): string {
  if (/^(Etc\/)?(UTC|GMT|UCT|Zulu|Universal)$/.test(zone)) return "UTC";
  return zone.replace(/_/g, " ");
}

/** A model's name without its provider: its label when the list has one. */
function modelName(id: string, models: ModelsView | null): string {
  if (!id) return "gateway default";
  const listed = models?.models.find((m) => m.id === id);
  if (listed?.label) return listed.label;
  return id.includes(":") ? id.slice(id.indexOf(":") + 1) : id;
}

/** The provider a model id names, before its first `:`. */
function providerOf(id: string): string | null {
  return id.includes(":") ? id.slice(0, id.indexOf(":")) : null;
}

function deliverLabel(to: string): string {
  if (to === "last") return "to where you wrote last";
  if (to === "web") return "to the web chat";
  return `to ${to}`;
}

function secretsAsked(secrets: SecretsView | undefined): number {
  return secrets?.secrets.filter((s) => !s.set && s.requested).length ?? 0;
}

/** What the agent may do without asking, and what it asks about. */
function ToolsTile({ summary, onOpen }: { summary: Summary; onOpen: () => void }) {
  // The role's tools ask first too.
  const asking = summary.approvals
    ? new Set([...summary.approvals.tools, ...summary.approvals.inherited]).size
    : undefined;
  const servers = summary.mcp ? Object.keys(summary.mcp.servers).length : undefined;
  const connected = summary.mcp?.status?.filter((s) => s.connected).length;
  const web = summary.web
    ? [summary.web.can_search_web && "search", summary.web.can_fetch_web && "fetch"].filter(Boolean).join(", ") ||
      "off"
    : "—";
  return (
    <Tile size="l" icon={Shield} label="tools and permissions" onOpen={onOpen}>
      {asking === undefined ? (
        <span className="datum">—</span>
      ) : asking > 0 ? (
        <span className="datum">
          {asking}
          <span className="datum-unit">{asking === 1 ? "tool asks first" : "tools ask first"}</span>
        </span>
      ) : (
        <span className="datum datum-words">no tool asks first</span>
      )}
      <span className="caption">
        {asking
          ? "In your own chats, these wait for your approval. In other people's chats, what reads or runs waits for you."
          : "In your own chats it runs tools without asking. In other people's chats, what reads or runs still waits for you."}
      </span>
      <span className="tile-facts">
        <span className="tile-fact">
          <span>always allowed</span>
          <span>{summary.access === undefined ? "—" : `${summary.access} ${summary.access === 1 ? "rule" : "rules"}`}</span>
        </span>
        <span className="tile-fact">
          <span>web</span>
          <span>{web}</span>
        </span>
        <span className="tile-fact">
          <span>MCP servers</span>
          <span>
            {servers === undefined
              ? "—"
              : servers === 0
                ? "none"
                : connected !== undefined
                  ? `${connected} of ${servers} connected`
                  : `${servers}`}
          </span>
        </span>
        <span className="tile-fact">
          <span>subagents</span>
          <span>{summary.capabilities ? (summary.capabilities.subagents.enabled ? "on" : "off") : "—"}</span>
        </span>
      </span>
    </Tile>
  );
}

/** When the next scheduled task runs. */
function ScheduleTile({ jobs, onOpen }: { jobs: CronJobView[] | undefined; onOpen: () => void }) {
  const next = (jobs ?? [])
    .filter((j) => j.enabled)
    .sort((a, b) => a.next_run_at.localeCompare(b.next_run_at))[0];
  return (
    <Tile size="m" icon={Clock} label="scheduled tasks" onOpen={onOpen}>
      {next ? (
        <>
          <span className="datum">
            {new Date(next.next_run_at).toLocaleString(undefined, {
              weekday: "short",
              hour: "2-digit",
              minute: "2-digit",
            })}
            <span className="datum-unit">next</span>
          </span>
          <span className="caption">
            {next.name} · {jobs?.length} {jobs?.length === 1 ? "task" : "tasks"} in all
          </span>
        </>
      ) : (
        <>
          <span className="datum datum-words">{jobs === undefined ? "—" : "none scheduled"}</span>
          <span className="caption">The agent schedules tasks when you ask it to.</span>
        </>
      )}
    </Tile>
  );
}

/** A settings sheet: its footer says how its parts save. */
function SettingsSheet(props: {
  id: SheetId;
  title: string;
  icon: LucideIcon;
  open: boolean;
  onClose: () => void;
  children: React.ReactNode;
}) {
  return <Sheet {...props} note="each part has its own save · applies on the agent's next start" />;
}

/**
 * Bootstrap-file editor: SOUL.md / HEARTBEAT.md (spec §5.3, §9.4
 * layer 2). Each file gets its own textarea + save button
 * because (a) the two have different effect timing and the user
 * benefits from a clear "saved!" beat per file, (b) one big form
 * makes a typo in HEARTBEAT.md block a SOUL.md save the user really
 * wanted to land. Independent saves keep it simple.
 *
 * Effect timing on the hint lines mirrors spec §9.4: SOUL is
 * frozen into the system prompt at session start, so edits land on
 * the agent's next start. HEARTBEAT.md is the deliberate exception —
 * it's re-read on every tick (§9.6), so edits land on the next tick
 * (≤ 30 min by default). What USER.md held is public memory now
 * (issue #309): the memory page edits it.
 */
function BootstrapEditor({ agentId, only }: { agentId: string; only: "system" | "heartbeat" }) {
  const [loaded, setLoaded] = useState<BootstrapView | null>(null);
  const [system, setSystem] = useState("");
  const [heartbeat, setHeartbeat] = useState("");
  const [saving, setSaving] = useState<string | null>(null);
  const [savedSystem, flashSystem] = useFlash();
  const [savedHeartbeat, flashHeartbeat] = useFlash();
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const b = await api.bootstrap.get(agentId);
        if (cancelled) return;
        setLoaded(b);
        setSystem(b.system ?? "");
        setHeartbeat(b.heartbeat ?? "");
      } catch (e) {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [agentId]);

  async function save(field: "system" | "heartbeat", value: string) {
    setSaving(field);
    setError(null);
    try {
      const next = await api.bootstrap.put(agentId, { [field]: value });
      setLoaded(next);
      ({ system: flashSystem, heartbeat: flashHeartbeat })[field]();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(null);
    }
  }

  return (
    <section>
      {error && (
        <div
          className="mb-3 px-3 py-2 text-sm"
          role="alert"
          style={{
            background: "rgba(234, 34, 97, 0.05)",
            border: "1px solid rgba(234, 34, 97, 0.3)",
            borderRadius: 4,
            color: "var(--color-ruby)",
          }}
        >
          {error}
        </div>
      )}
      {only === "system" && (
        <>
          <p className="mb-4 text-sm" role="note" style={{ color: "var(--color-warning-text)" }}>
            SOUL.md is in the agent&apos;s prompt in every chat: other people&apos;s it is open to, and
            groups&apos;, as well as yours. Write in it only what anyone who can talk to the bot may
            know. An empty file is deleted.
          </p>
          <BootstrapFileEditor
            title="SOUL.md — persona + identity"
            hint="Tone, values, name, purpose. Frozen into the system prompt at session start; edits take effect on the agent's next start."
            value={system}
            onChange={setSystem}
            loaded={loaded?.system ?? ""}
            onSave={() => save("system", system)}
            saving={saving === "system"}
            justSaved={savedSystem}
          />
          <p className="text-xs" style={{ color: "var(--color-body)" }}>
            Facts about you are in the agent&apos;s memory, each private (in your own private chats
            only) or public (in every chat, other people&apos;s and groups&apos; too: your name, how
            to address you, your language). If the agent had a USER.md, it became a public memory
            under the key USER.md, and the old file is kept in its workspace as USER.md.bak, where
            the agent&apos;s file tools can still read it in any chat: delete it if what it says
            should not stay there.{" "}
            <Link href={`/agent/memory?id=${agentId}`} className="underline" style={{ color: "var(--color-purple)" }}>
              see and edit them on the memory page
            </Link>
          </p>
        </>
      )}
      {only === "heartbeat" && (
        <BootstrapFileEditor
          title="HEARTBEAT.md — what a heartbeat does"
          hint="Re-read on every heartbeat tick (unlike the system prompt, which is fixed while the agent runs). Edits take effect on the next tick. An empty file is deleted, and a heartbeat then does nothing."
          value={heartbeat}
          onChange={setHeartbeat}
          loaded={loaded?.heartbeat ?? ""}
          onSave={() => save("heartbeat", heartbeat)}
          saving={saving === "heartbeat"}
          justSaved={savedHeartbeat}
        />
      )}
    </section>
  );
}

function BootstrapFileEditor({
  title,
  hint,
  value,
  onChange,
  loaded,
  onSave,
  saving,
  justSaved,
}: {
  title: string;
  hint: string;
  value: string;
  onChange: (v: string) => void;
  loaded: string;
  onSave: () => void;
  saving: boolean;
  justSaved: boolean;
}) {
  const dirty = value !== loaded;
  return (
    <div className="mb-5">
      <label className="block">
        <div
          className="mb-1.5 text-sm"
          style={{ color: "var(--color-label)", fontWeight: 400 }}
        >
          {title}
        </div>
        <textarea
          value={value}
          onChange={(e) => onChange(e.target.value)}
          className="input font-mono"
          rows={6}
          placeholder="(empty)"
          style={{ minHeight: 90, fontSize: 12, resize: "vertical" }}
        />
        <div
          className="mt-1 text-xs"
          style={{ color: "var(--color-body)" }}
        >
          {hint}
        </div>
      </label>
      <div className="mt-2 flex items-center gap-2">
        <button
          type="button"
          onClick={onSave}
          disabled={saving || !dirty}
          className="btn-primary"
          style={{
            opacity: saving || !dirty ? 0.5 : 1,
            cursor: saving || !dirty ? "not-allowed" : "pointer",
          }}
        >
          {saving ? "saving…" : "save"}
        </button>
        {justSaved && (
          <span
            className="text-xs"
            style={{ color: "var(--color-success-text)" }}
          >
            saved
          </span>
        )}
        {dirty && !saving && !justSaved && (
          <span className="text-xs" style={{ color: "var(--color-body)" }}>
            unsaved
          </span>
        )}
      </div>
    </div>
  );
}

/** How long an invite made here lasts, in hours, and how it is shown. */
const INVITE_HOURS: [number, string][] = [
  [1, "1 hour"],
  [24, "1 day"],
  [24 * 7, "7 days"],
  [24 * 30, "30 days"],
];

/**
 * Who can reach this agent's bots (issue #231): invite codes, the senders
 * let in, those turned away, and whether the owner is told about them.
 */
function BotAccess({ agentId }: { agentId: string }) {
  const [view, setView] = useState<ChannelAccessView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState<PairingCode | null>(null);
  const [hours, setHours] = useState<Record<string, number>>({});
  const [typed, setTyped] = useState<Record<string, string>>({});
  useEffect(() => {
    let cancelled = false;
    api.channels.access(agentId).then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function run(change: () => Promise<ChannelAccessView | void>) {
    setBusy(true);
    setError(null);
    try {
      const next = await change();
      if (next) setView(next);
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }
  async function invite(account: AccountAccess, lasts: number) {
    await run(async () => {
      setMade(await api.channels.invite(agentId, account.channel, account.account_id, lasts));
      return api.channels.access(agentId);
    });
  }
  async function setNotify(on: boolean) {
    await run(async () => {
      await api.agents.patch(agentId, { config: { notify_unpaired: on ? null : false } });
      return api.channels.access(agentId);
    });
  }
  const muted = { color: "var(--color-body)" };
  const when = (at: string) => new Date(at).toLocaleString();
  if (view && view.accounts.length === 0) return null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="bot-access-title">
      <h3 id="bot-access-title" className="display-h3 mb-2">
        who can reach the bot
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        On an allowlist bot, only the people let in reach the agent: those in config.toml, those who
        sent an invite code, and those you let in here. Someone who writes without being let in is
        turned away and listed below.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {view && view.accounts.some((a) => a.dm_policy === "allowlist" || a.group_policy !== "open") && (
        <label className="mb-4 flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={view.notify_unpaired}
            disabled={busy}
            onChange={(e) => void setNotify(e.target.checked)}
          />
          Tell me in my connected chat with the bot when someone not let in writes, with a button to let
          them in (once a day per person, a few an hour at most; you must have started that bot)
        </label>
      )}
      {made && (
        <div className="mb-4 rounded border px-3 py-2 text-sm" role="status">
          <div>
            Invite code for {made.channel} · {made.account_id}, shown once:{" "}
            <span className="font-mono text-base tracking-wider">{made.code}</span>
          </div>
          {made.link && (
            <div className="wrap-anywhere">
              or the link{" "}
              <a className="underline" href={made.link} target="_blank" rel="noreferrer">
                {made.link}
              </a>
            </div>
          )}
          <div className="text-xs" style={muted}>
            Works once, until {when(made.expires_at)}. Send it to the person over a channel you trust.
          </div>
        </div>
      )}
      {(view?.accounts ?? []).map((account) => {
        const key = `${account.channel}|${account.account_id}`;
        const who = (sender_id: string, group = false): SenderRef => ({
          channel: account.channel,
          account_id: account.account_id,
          sender_id,
          group,
        });
        // A server let in already is not offered again.
        const inAlready = (space: string) =>
          account.allow_groups.includes(space) || account.groups.some((g) => g.group_id === space);
        const refusedBlock = (
          <>
            <h4 className="mt-3 text-xs uppercase" style={muted}>
              turned away recently
            </h4>
            {account.refused.length === 0 ? (
              <p className="text-sm" style={muted}>
                No one.
              </p>
            ) : (
              <ul className="flex flex-col gap-2 text-sm">
                {account.refused.map((r) => (
                  <li key={r.sender_id}>
                    {r.group && (
                      <span className="text-xs uppercase">{r.space ? "channel " : "group "}</span>
                    )}
                    {r.title && <span>{r.title} </span>}
                    <span className="font-mono">{r.sender_id}</span>{" "}
                    <span className="text-xs" style={muted}>
                      {r.count} {r.count === 1 ? "message" : "messages"}, last {when(r.last_at)}
                    </span>
                    {r.space && (
                      <div className="text-xs" style={muted}>
                        in the server {r.space.title || r.space.id}
                        {r.space.title && <span className="font-mono"> ({r.space.id})</span>}
                      </div>
                    )}
                    {r.said && <div className="text-xs wrap-anywhere">&ldquo;{r.said}&rdquo;</div>}
                    <div className="mt-1 flex flex-wrap gap-2">
                      {r.space && !inAlready(r.space.id) && (
                        <button
                          type="button"
                          className="btn-ghost"
                          disabled={busy || account.group_policy === "off"}
                          title={
                            account.group_policy === "off"
                              ? "turn groups on first"
                              : "Every channel of the server, those made later too, for everyone in it"
                          }
                          onClick={() => {
                            const space = r.space;
                            if (space) void run(() => api.channels.allow(agentId, who(space.id, true)));
                          }}
                        >
                          let in the whole server
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy || (r.group && account.group_policy === "off")}
                        title={r.group && account.group_policy === "off" ? "turn groups on first" : undefined}
                        onClick={() => void run(() => api.channels.allow(agentId, who(r.sender_id, r.group)))}
                      >
                        {r.space ? "let in this channel" : "let in"}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy}
                        onClick={() => void run(() => api.channels.forget(agentId, who(r.sender_id, r.group)))}
                      >
                        dismiss
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </>
        );
        const groups = (
          <>
            <h4 className="mt-3 text-xs uppercase" style={muted}>
              groups (
              {account.group_policy === "open"
                ? "open: every group it is added to"
                : account.group_policy === "allowlist"
                  ? "those let in"
                  : "off: group messages are not used"}
              )
            </h4>
            {account.groups.some((g) => g.sees_all === false) && (
              <p className="text-sm" style={muted}>
                In the groups marked &quot;mentions do not reach it&quot;, the bot does not see every message, so a
                mention that is not a reply does not reach it: members reply to its messages or send it commands. On
                Telegram, turn its privacy mode off with BotFather (/setprivacy), then remove the bot from each such
                group and add it again.
              </p>
            )}
            {account.allow_groups.length === 0 && account.groups.length === 0 ? (
              <p className="text-sm" style={muted}>
                None yet.
              </p>
            ) : (
              <ul className="flex flex-col gap-1 text-sm">
                {account.allow_groups.map((g) => (
                  <li key={`toml-group-${g}`}>
                    <span className="font-mono">{g}</span>{" "}
                    <span className="text-xs" style={muted}>
                      in config.toml (allow_groups)
                    </span>
                  </li>
                ))}
                {account.groups.map((g) => (
                  <li key={`group-${g.group_id}`} className="flex flex-wrap items-center gap-2">
                    {g.space && (
                      <span className="pill pill-stopped" title="Every channel of the server, those made later too">
                        server
                      </span>
                    )}
                    <span className="font-mono">{g.group_id}</span>
                    {g.title && <span>{g.title}</span>}
                    {g.in_space && (
                      <span className="text-xs" style={muted}>
                        in the server {g.in_space.title || g.in_space.id}
                      </span>
                    )}
                    {g.sees_all === false && (
                      <span className="text-xs" style={muted}>
                        mentions do not reach it
                      </span>
                    )}
                    <span className="text-xs" style={muted}>
                      {g.source === "owner"
                        ? "let in by you"
                        : account.group_policy === "open"
                          ? "used while open"
                          : "used while open; no longer counts"}{" "}
                      since {when(g.since)}
                    </span>
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={busy}
                      onClick={() => void run(() => api.channels.remove(agentId, who(g.group_id, true)))}
                    >
                      remove
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </>
        );
        return (
          <div key={key} className="mb-6">
            <h4 className="mb-1 font-mono text-sm">
              {account.channel} · {account.account_id}
            </h4>
            <div className="mb-2 flex flex-wrap items-center gap-3 text-sm">
              <label className="flex items-center gap-1">
                private chats
                <select
                  className="input"
                  style={{ maxWidth: 200 }}
                  value={account.dm_policy}
                  disabled={busy || !view?.editable}
                  onChange={async (e) => {
                    const next = e.target.value as AccountAccess["dm_policy"];
                    if (
                      next === "open" &&
                      !(await confirmed({
                        title: "Let anyone write to this bot?",
                        body: "Anyone on the platform can then chat with the agent through it.",
                        action: "let anyone",
                        danger: true,
                      }))
                    )
                      return;
                    void run(() => api.channels.policy(agentId, account, { dm_policy: next }));
                  }}
                >
                  <option value="allowlist">those let in</option>
                  <option value="open">anyone</option>
                </select>
              </label>
              <label className="flex items-center gap-1">
                groups
                <select
                  className="input"
                  style={{ maxWidth: 220 }}
                  value={account.group_policy}
                  disabled={busy || !view?.editable}
                  onChange={async (e) => {
                    const next = e.target.value as AccountAccess["group_policy"];
                    if (
                      next === "open" &&
                      !(await confirmed({
                        title: "Let every group use this bot?",
                        body: "Any group it is added to can then use the agent.",
                        action: "let every group",
                        danger: true,
                      }))
                    )
                      return;
                    void run(() => api.channels.policy(agentId, account, { group_policy: next }));
                  }}
                >
                  <option value="off">off</option>
                  <option value="allowlist">those let in</option>
                  <option value="open">any group it is added to</option>
                </select>
              </label>
              {!view?.editable && (
                <span className="text-xs" style={muted}>
                  set in config.toml (trust_header is on)
                </span>
              )}
            </div>
            {account.dm_policy === "open" ? (
              <>
                <p className="text-sm" style={muted}>
                  Open: anyone can write to this bot.
                </p>
                {groups}
                {account.refused.length > 0 && refusedBlock}
              </>
            ) : (
              <>
                <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
                  <select
                    className="input"
                    style={{ maxWidth: 140 }}
                    value={hours[key] ?? 24}
                    onChange={(e) => {
                      const lasts = Number(e.target.value);
                      setHours((h) => ({ ...h, [key]: lasts }));
                    }}
                    aria-label="how long the invite lasts"
                  >
                    {INVITE_HOURS.map(([h, label]) => (
                      <option key={h} value={h}>
                        {label}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy}
                    onClick={() => void invite(account, hours[key] ?? 24)}
                  >
                    make an invite code
                  </button>
                </div>
                <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
                  <input
                    className="input font-mono"
                    style={{ maxWidth: 220 }}
                    placeholder="sender id, such as tg:123"
                    value={typed[key] ?? ""}
                    onChange={(e) => {
                      const value = e.target.value;
                      setTyped((t) => ({ ...t, [key]: value }));
                    }}
                  />
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy || !(typed[key] ?? "").trim()}
                    onClick={() =>
                      void run(() => api.channels.allow(agentId, who((typed[key] ?? "").trim()))).then((ok) => {
                        if (ok) setTyped((t) => ({ ...t, [key]: "" }));
                      })
                    }
                  >
                    let in
                  </button>
                </div>

                {refusedBlock}

                <h5 className="mt-3 text-xs uppercase" style={muted}>
                  let in
                </h5>
                {account.allow_from.length === 0 && account.allowed.length === 0 ? (
                  <p className="text-sm" style={muted}>
                    No one yet.
                  </p>
                ) : (
                  <ul className="flex flex-col gap-1 text-sm">
                    {account.allow_from.map((s) => (
                      <li key={`toml-${s}`}>
                        <span className="font-mono">{s}</span>{" "}
                        <span className="text-xs" style={muted}>
                          in config.toml (allow_from)
                        </span>
                      </li>
                    ))}
                    {account.allowed.map((a) => (
                      <li key={a.sender_id} className="flex flex-wrap items-center gap-2">
                        <span className="font-mono">{a.sender_id}</span>
                        <span className="text-xs" style={muted}>
                          {a.yours ? "you, connected; " : a.connected ? "connected to a Havn account, " : ""}
                          {a.by_code ? "by a code" : "by you"} since {when(a.since)}
                        </span>
                        {!a.yours && (
                          <button
                            type="button"
                            className="btn-ghost"
                            disabled={busy}
                            onClick={() => void run(() => api.channels.remove(agentId, who(a.sender_id)))}
                          >
                            remove
                          </button>
                        )}
                      </li>
                    ))}
                  </ul>
                )}

                {groups}

                {account.invites.length > 0 && (
                  <>
                    <h5 className="mt-3 text-xs uppercase" style={muted}>
                      invite codes
                    </h5>
                    <ul className="flex flex-col gap-1 text-sm">
                      {account.invites.map((i) => (
                        <li key={i.id} className="flex flex-wrap items-center gap-2">
                          <span>{i.status}</span>
                          <span className="text-xs" style={muted}>
                            made {when(i.created_at)}
                            {i.status === "active" && `, until ${when(i.expires_at)}`}
                            {i.used_by && `, used by ${i.used_by}`}
                          </span>
                          {i.status === "active" && (
                            <button
                              type="button"
                              className="btn-ghost"
                              disabled={busy}
                              onClick={() =>
                                void run(() => api.channels.revokeInvite(agentId, i.id)).then((ok) => {
                                  if (ok) setMade((m) => (m?.id === i.id ? null : m));
                                })
                              }
                            >
                              revoke
                            </button>
                          )}
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </>
            )}
          </div>
        );
      })}
    </section>
  );
}

/**
 * Connect the caller's chat-app accounts (Telegram, ...) to their Havn
 * account through this agent's bots, and see or remove those links.
 */
function ChannelPairing({ agentId }: { agentId: string }) {
  const [codes, setCodes] = useState<PairingCode[] | null>(null);
  const [links, setLinks] = useState<ChannelLinkView[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const loadLinks = useCallback(() => {
    api.channels.links().then(setLinks, (e: unknown) =>
      setError(e instanceof Error ? e.message : String(e)),
    );
  }, []);
  useEffect(loadLinks, [loadLinks]);
  // While codes are shown: a code redeemed in the chat app shows up as a
  // link, and one past its time as expired.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!codes) return;
    const timer = setInterval(() => {
      setNow(Date.now());
      loadLinks();
    }, 5000);
    return () => clearInterval(timer);
  }, [codes, loadLinks]);
  async function connect() {
    setBusy(true);
    setError(null);
    try {
      setCodes(await api.channels.pair(agentId));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  async function remove(link: ChannelLinkView) {
    setError(null);
    try {
      await api.channels.unlink(link.channel, link.sender_id);
      loadLinks();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }
  const muted = { color: "var(--color-body)" };
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="pairing-title">
      <h3 id="pairing-title" className="display-h3 mb-2">
        chat apps
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        Connect your Telegram account to your Havn account: then this agent&apos;s bot (and your
        other agents&apos; bots) answers you without a code from the server, and you can use the
        admin commands there, such as /model and /approve.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <button type="button" className="btn-ghost" disabled={busy} onClick={() => void connect()}>
        {codes ? "make new codes" : "connect"}
      </button>
      {codes && (
        <ul className="mt-3 grid gap-2 text-sm" aria-label="pairing codes">
          {codes.map((c) => (
            <li key={`${c.channel}/${c.account_id}`} className="rounded border px-3 py-2" style={{ borderColor: "var(--color-hairline)" }}>
              <p className="font-mono text-xs" style={muted}>
                {c.channel} / {c.account_id}
              </p>
              {c.link ? (
                <p>
                  Open{" "}
                  <a href={c.link} target="_blank" rel="noreferrer" className="underline">
                    {c.link}
                  </a>{" "}
                  and press Start, or send the bot <span className="font-mono">/start</span> and this
                  code:
                </p>
              ) : (
                <p>
                  Send the bot <span className="font-mono">/start</span> and this code:
                </p>
              )}
              <p className="font-mono text-base tracking-wider" aria-label="pairing code">
                {c.code}
              </p>
              <p className="text-xs" style={muted}>
                {Date.parse(c.expires_at) > now
                  ? `Works once, until ${new Date(c.expires_at).toLocaleTimeString()}.`
                  : "Expired: make new codes."}
              </p>
            </li>
          ))}
        </ul>
      )}
      {links && links.length > 0 && (
        <div className="mt-4">
          <p className="mb-1 text-sm" style={muted}>
            Connected to your Havn account (for all your agents):
          </p>
          <ul className="grid gap-1 text-sm" aria-label="connected accounts">
            {links.map((l) => (
              <li key={`${l.channel}/${l.sender_id}`} className="flex flex-wrap items-center gap-3">
                <span className="font-mono">{l.sender_id}</span>
                <span style={muted}>{l.channel}</span>
                <button type="button" className="text-xs underline" onClick={() => void remove(l)}>
                  disconnect
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}

/** Whether the agent's workspace can be browsed from the dashboard. */
function WorkspaceAccessEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<WorkspaceAccess | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let cancelled = false;
    api.workspace.access(agentId).then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function toggle(enabled: boolean) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.workspace.setAccess(agentId, enabled));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="workspace-title">
      <h3 id="workspace-title" className="display-h3 mb-2">
        workspace browsing
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        A read-only page of the files in the agent&apos;s workspace: folders, previews of text
        and images, downloads. Only you see it.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <label className="inline-flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={view.agent}
          disabled={saving || (!view.gateway && !view.agent)}
          onChange={(e) => void toggle(e.target.checked)}
        />
        let me browse this agent&apos;s workspace
      </label>
      {!view.gateway && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          Workspace browsing is off for this gateway; it is turned on in the gateway&apos;s
          settings ([workspace] browse in config.toml). You can still turn it off here, so
          this agent stays closed when the gateway allows it.
        </p>
      )}
    </section>
  );
}

/** Whether a model titles the agent's new chats. */
function TitlesEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<TitlesView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let cancelled = false;
    api.titles.get(agentId).then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function toggle(enabled: boolean) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.titles.put(agentId, enabled));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="titles-title">
      <h3 id="titles-title" className="display-h3 mb-2">
        chat titles
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        A model names each new chat from its first message, while the agent answers it.
        Off, a chat is named after the start of its first message. Written by{" "}
        {view.model ? <span className="font-mono">{view.model}</span> : "the agent's own model"}
        ; the gateway&apos;s title model is set on the models page. Applies on the
        agent&apos;s next start.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <label className="inline-flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={view.enabled}
          disabled={saving || (view.locked && !view.enabled)}
          onChange={(e) => void toggle(e.target.checked)}
        />
        let a model title new chats
      </label>
      {view.locked && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          Your role has chat titles off; a team admin can turn them on.
        </p>
      )}
    </section>
  );
}

/** What each change of a dreaming pass reads as. */
const DREAMING_ACTION: Record<DreamingChange["what"], string> = {
  corrected: "corrected",
  marked_inferred: "marked as only inferred",
  merged_into: "merged into",
  merged_away: "merged away",
  added: "added from your chats",
};

/**
 * Dreaming (issue #336): how often the agent checks what it saved about you
 * against your own chats, correcting what you said differently since and
 * merging what is saved twice; each setting the gateway's unless set here.
 * Start one now, and read the last report.
 */
function DreamingEditor({ agentId }: { agentId: string }) {
  // null: the gateway's.
  const [every, setEvery] = useState<number | null>(null);
  const [savedEvery, setSavedEvery] = useState<number | null>(null);
  const [idle, setIdle] = useState("");
  const [defaults, setDefaults] = useState<DreamingDefaultsView | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [status, setStatus] = useState<DreamingStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [saved, flashSaved] = useFlash();
  // Changes of the last pass undone here, and the one being undone, by
  // the entry each wrote or forgot.
  const [undone, setUndone] = useState<Set<string>>(new Set());
  const [undoing, setUndoing] = useState<string | null>(null);
  // The proposal being decided.
  const [deciding, setDeciding] = useState<string | null>(null);

  // The status as it is now, or why it cannot be read.
  const readStatus = useCallback(
    (): Promise<[DreamingStatus | null, string | null]> =>
      api.memory.dreaming(agentId).then(
        (s): [DreamingStatus | null, string | null] => [s, null],
        (e: unknown): [DreamingStatus | null, string | null] => [
          null,
          e instanceof ApiError && e.status === 409
            ? "Start the agent to run a pass or read the last report."
            : e instanceof Error
              ? e.message
              : String(e),
        ],
      ),
    [agentId],
  );

  useEffect(() => {
    let cancelled = false;
    api.agents.get(agentId).then(
      (a) => {
        if (cancelled) return;
        const d = ((a.config as Record<string, unknown>).dreaming ?? {}) as Record<string, unknown>;
        const hours = typeof d.every_hours === "number" ? d.every_hours : null;
        setEvery(hours);
        setSavedEvery(hours);
        setIdle(typeof d.idle_minutes === "number" ? String(d.idle_minutes) : "");
        setLoaded(true);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    api.workspace.dreamingDefaults().then(
      (v) => {
        if (!cancelled) setDefaults(v);
      },
      () => {},
    );
    readStatus().then(([s, why]) => {
      if (cancelled) return;
      setStatus(s);
      setStatusError(why);
    });
    return () => {
      cancelled = true;
    };
  }, [agentId, readStatus]);

  // While a pass runs, look again every few seconds; a look that fails
  // stops looking, and run now can be pressed again.
  useEffect(() => {
    if (!status?.running) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      readStatus().then(([s, why]) => {
        if (cancelled) return;
        setStatus((was) => s ?? (was ? { ...was, running: false } : was));
        setStatusError(why);
      });
    }, 5000);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [status, readStatus]);

  async function save() {
    const setting: Record<string, number> = {};
    if (every !== null) setting.every_hours = every;
    if (idle.trim()) {
      const minutes = Number(idle);
      if (!Number.isInteger(minutes) || minutes < 0) {
        setError("The wait is a whole number of minutes, or empty for the gateway's.");
        return;
      }
      setting.idle_minutes = minutes;
    }
    setBusy(true);
    setError(null);
    try {
      await api.agents.patch(agentId, {
        config: { dreaming: Object.keys(setting).length > 0 ? setting : null },
      });
      setSavedEvery(every);
      flashSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function undo(id: string, c: DreamingChange) {
    setError(null);
    setUndoing(id);
    try {
      await api.memory.undo(agentId, c.key, c.before ?? undefined, c.after ?? undefined);
      setUndone((was) => new Set(was).add(id));
    } catch (e) {
      setError(
        e instanceof ApiError && e.status === 409 && !/not running/.test(e.message)
          ? `Already undone, or ${c.key} changed since: undo its newer change above first, or edit it on the memory page.`
          : e instanceof Error
            ? e.message
            : String(e),
      );
    } finally {
      setUndoing(null);
    }
  }

  async function decide(p: DreamingProposal, approve: boolean) {
    setError(null);
    setDeciding(p.id);
    try {
      await api.memory.decideProposal(agentId, p.id, approve);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      const [s, why] = await readStatus();
      setStatus(s);
      setStatusError(why);
      setDeciding(null);
    }
  }

  async function runNow() {
    setError(null);
    setUndone(new Set());
    try {
      const s = await api.memory.dream(agentId);
      setStatus(s);
      if (!s.started) setError("A pass is already running.");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  // The listed choices, and the one saved if it is not listed.
  const choices = [...DREAMING_EVERY];
  for (const hours of [every, savedEvery]) {
    if (hours !== null && !choices.some((c) => c.hours === hours)) {
      choices.push({ hours, label: dreamingEvery(hours) });
    }
  }
  const off = (every ?? defaults?.every_hours) === 0;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="dreaming-title">
      <h3 id="dreaming-title" className="display-h3 mb-2">
        dreaming
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        The agent reads what it knows about you against your own chats with it: it corrects what
        you have since said differently, marks what you only guessed, merges what it saved twice,
        adds what you said and it did not save, and keeps its topic pages true. Where you
        corrected how it works, it proposes an edit of its instructions, made only when you
        approve it here. What you saved or edited on the memory page is never changed; a
        contradiction of it is listed in the report for you. It runs on the agent&apos;s model,
        when you wrote since the last pass and the agent has had no message for a while. Left to
        the gateway, a setting follows the gateway settings page.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-end gap-4">
        <label className="grid gap-1 text-sm">
          how often
          <select
            value={every === null ? "gateway" : String(every)}
            onChange={(e) => setEvery(e.target.value === "gateway" ? null : Number(e.target.value))}
            className="input"
            style={{ maxWidth: 240 }}
            disabled={!loaded}
          >
            <option value="gateway">
              the gateway&apos;s{defaults ? ` (${dreamingEvery(defaults.every_hours)})` : ""}
            </option>
            {choices.map((c) => (
              <option key={c.hours} value={c.hours}>
                {c.label}
              </option>
            ))}
          </select>
        </label>
        <label className="grid gap-1 text-sm">
          after no message for (minutes)
          <input
            type="number"
            min={0}
            max={10080}
            value={idle}
            onChange={(e) => setIdle(e.target.value)}
            placeholder={defaults ? String(defaults.idle_minutes) : "the gateway's"}
            className="input"
            style={{ maxWidth: 160 }}
            disabled={!loaded || off}
          />
        </label>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button
          type="button"
          className="btn-primary"
          disabled={busy || !loaded}
          onClick={() => void save()}
        >
          {busy ? "saving…" : "save"}
        </button>
        <button
          type="button"
          className="btn-ghost"
          disabled={!status || status.running}
          onClick={() => void runNow()}
        >
          {status?.running ? "running…" : "run now"}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? "saved" : ""}
        </span>
      </div>
      {statusError && (
        <p className="mt-3 text-xs" style={{ color: "var(--color-body)" }}>
          {statusError}
        </p>
      )}
      {status && (
        <div className="mt-3 text-sm">
          <p style={{ color: "var(--color-body)" }}>
            {status.last_ran_at
              ? `Last pass: ${new Date(status.last_ran_at).toLocaleString()}`
              : "No pass has run yet."}
          </p>
          {!status.running && status.last_changes && status.last_changes.length > 0 && (
            <ul className="mt-2 grid gap-2" aria-label="what the last pass changed, newest first">
              {[...status.last_changes].reverse().map((c) => {
                // The entry it replaced, or added: one change each in a pass.
                const id = c.before ?? c.after ?? `${c.what}:${c.key}`;
                return (
                  <li key={id} className="break-words text-xs">
                    <span className="font-mono">{c.key}</span>{" "}
                    <span style={{ color: "var(--color-body)" }}>
                      {DREAMING_ACTION[c.what]}:{" "}
                      {c.what === "marked_inferred" ? c.was : c.what === "added" ? c.now : `${c.was} → ${c.now}`}
                      {c.why ? ` (${c.why})` : ""}
                    </span>{" "}
                    {c.before || c.what === "added" ? (
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={undone.has(id) || undoing !== null}
                        aria-label={`undo: ${DREAMING_ACTION[c.what]} ${c.key}`}
                        onClick={() => void undo(id, c)}
                      >
                        {undone.has(id) ? "undone" : undoing === id ? "undoing…" : "undo"}
                      </button>
                    ) : (
                      <span style={{ color: "var(--color-body)" }}>
                        (save it again on the memory page to mark it told)
                      </span>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          {(status.proposals?.length ?? 0) > 0 && (
            <div className="mt-4 grid gap-3" aria-label="proposals waiting for you">
              <p className="font-medium" style={{ color: "var(--color-heading)" }}>
                proposed changes to its instructions
              </p>
              <p className="text-xs" style={{ color: "var(--color-body)" }}>
                Nothing changes until you approve one. An approved change to SOUL.md applies on the
                agent&apos;s next start; HEARTBEAT.md and skills, at once.
              </p>
              {status.proposals?.map((p) => (
                <div key={p.id} className="card grid gap-2 px-3 py-3 text-xs">
                  <div className="flex flex-wrap items-baseline gap-2">
                    <span className="font-mono" style={{ color: "var(--color-heading)" }}>
                      {p.file}
                    </span>
                    {p.why && <span style={{ color: "var(--color-body)" }}>{p.why}</span>}
                  </div>
                  <p style={{ color: "var(--color-body)" }}>
                    you said: <q>{p.said}</q>
                  </p>
                  {p.file === "SOUL.md" && (
                    <p style={{ color: "var(--color-attention-text)" }}>
                      SOUL.md is in every chat, other people&apos;s and groups&apos; too: nothing
                      private belongs in it.
                    </p>
                  )}
                  {p.file === "HEARTBEAT.md" && !p.old && (
                    <p style={{ color: "var(--color-attention-text)" }}>
                      Added to an empty HEARTBEAT.md, this starts the agent&apos;s periodic runs.
                    </p>
                  )}
                  <div className="grid gap-2 sm:grid-cols-2">
                    <div className="min-w-0">
                      <p className="mb-1" style={{ color: "var(--color-label)" }}>
                        now
                      </p>
                      <pre
                        className="whitespace-pre-wrap break-words rounded p-2"
                        style={{ background: "rgba(234, 34, 97, 0.05)" }}
                      >
                        {p.old || "(added at the end)"}
                      </pre>
                    </div>
                    <div className="min-w-0">
                      <p className="mb-1" style={{ color: "var(--color-label)" }}>
                        proposed
                      </p>
                      <pre
                        className="whitespace-pre-wrap break-words rounded p-2"
                        style={{ background: "rgba(21, 190, 83, 0.07)" }}
                      >
                        {p.new}
                      </pre>
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-3">
                    <button
                      type="button"
                      className="btn-primary"
                      disabled={deciding !== null || status.running}
                      onClick={() => void decide(p, true)}
                    >
                      {deciding === p.id ? "applying…" : "approve"}
                    </button>
                    <button
                      type="button"
                      className="btn-quiet"
                      disabled={deciding !== null || status.running}
                      onClick={() => void decide(p, false)}
                    >
                      decline
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
          {status.last_report && (
            <details className="mt-2">
              <summary className="cursor-pointer">last report</summary>
              <pre
                className="mt-2 overflow-x-auto whitespace-pre-wrap text-xs leading-relaxed"
                style={{
                  background: "rgba(100, 116, 141, 0.05)",
                  padding: "12px",
                  borderRadius: "4px",
                }}
              >
                {status.last_report}
              </pre>
            </details>
          )}
        </div>
      )}
    </section>
  );
}

/** One permission's key, for the rules being edited. */
function accessKey(a: Pick<Access, "scope" | "tool" | "input">): string {
  return JSON.stringify([a.scope, a.tool, a.input]);
}

/** The scope of what is allowed in every conversation with the agent (issue #268). */
const EVERY_CONVERSATION = "*";

/** Tools that read, which can be allowed in every conversation: those `Review::of` in the runtime's approvals.rs reviews after they run. */
const READING_TOOLS = ["memory_search", "page_read", "file_read", "file_find", "file_search"];

/**
 * What is always allowed in conversations not the owner's (issue #255): a
 * tool's results, or one exact call, each with its rule for what not to say.
 */
function AccessEditor({ agentId }: { agentId: string }) {
  const [allowed, setAllowed] = useState<Access[] | null>(null);
  const [rules, setRules] = useState<Record<string, string>>({});
  const [everyTool, setEveryTool] = useState(READING_TOOLS[0]);
  const [everyRule, setEveryRule] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  function show(list: Access[]) {
    setAllowed(list);
    setRules(Object.fromEntries(list.map((a) => [accessKey(a), a.rule])));
  }
  useEffect(() => {
    let cancelled = false;
    api.access.get(agentId).then(
      (v) => {
        if (!cancelled) show(v.allowed);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  /** Whether it was saved. */
  async function save(a: Pick<Access, "scope" | "tool" | "input">, rule: string | null): Promise<boolean> {
    setSaving(true);
    setError(null);
    try {
      show((await api.access.put(agentId, a, rule)).allowed);
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setSaving(false);
    }
  }
  const allowedEverywhere = (allowed ?? []).some(
    (a) => a.scope === EVERY_CONVERSATION && a.tool === everyTool && a.input === "",
  );
  const muted = { color: "var(--color-body)" };
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="access-title">
      <h3 id="access-title" className="display-h3 mb-2">
        tools in other people&apos;s conversations
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        When someone other than you is talking to the agent, you decide before it runs or changes
        anything, and before it uses what it read (memory, files). These are always allowed, with your
        rule for what not to say there. Revoke one to be asked again.
      </p>
      <div className="mb-4 text-sm">
        <div className="mb-1">Allow a reading tool in every conversation with this agent:</div>
        <div className="flex flex-wrap items-start gap-2">
          <select
            className="input"
            style={{ maxWidth: 200 }}
            value={everyTool}
            onChange={(e) => setEveryTool(e.target.value)}
            aria-label="tool to allow everywhere"
          >
            {READING_TOOLS.map((t) => (
              <option key={t} value={t}>
                {t}
              </option>
            ))}
          </select>
          <input
            className="input"
            style={{ flex: "1 1 220px" }}
            maxLength={1000}
            placeholder="what not to say (optional)"
            value={everyRule}
            onChange={(e) => setEveryRule(e.target.value)}
          />
          <button
            type="button"
            className="btn-ghost"
            disabled={saving || allowed === null || allowedEverywhere}
            onClick={() =>
              void save({ scope: EVERY_CONVERSATION, tool: everyTool, input: "" }, everyRule).then((saved) => {
                if (saved) setEveryRule("");
              })
            }
          >
            allow everywhere
          </button>
        </div>
        {allowedEverywhere && (
          <div className="mt-1 text-xs" style={muted}>
            Already allowed everywhere: change its rule below.
          </div>
        )}
      </div>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {allowed === null ? null : allowed.length === 0 ? (
        <p className="text-sm" style={muted}>
          None yet.
        </p>
      ) : (
        <ul className="flex flex-col gap-3">
          {allowed.map((a) => {
            const key = accessKey(a);
            return (
              <li key={key} className="text-sm">
                <div className="font-mono wrap-anywhere">
                  {a.scope === EVERY_CONVERSATION
                    ? "every conversation"
                    : a.channel
                      ? `${a.channel} · ${a.account} · ${a.sender}`
                      : a.scope}
                </div>
                <div className="text-xs wrap-anywhere" style={muted}>
                  <span className="font-mono">{a.tool}</span>
                  {a.input ? (
                    <>
                      {" "}
                      only with <span className="font-mono">{a.input}</span>
                    </>
                  ) : (
                    " results"
                  )}
                </div>
                <textarea
                  className="input mt-1 w-full"
                  rows={2}
                  maxLength={1000}
                  placeholder="what not to say here (optional)"
                  value={rules[key] ?? ""}
                  onChange={(e) => setRules({ ...rules, [key]: e.target.value })}
                />
                <div className="mt-1 flex gap-2">
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={saving || (rules[key] ?? "") === a.rule}
                    onClick={() => void save(a, rules[key] ?? "")}
                  >
                    save rule
                  </button>
                  <button type="button" className="btn-ghost" disabled={saving} onClick={() => void save(a, null)}>
                    revoke
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

/** What the agent may do beyond its own turn: subagents, and asking other agents. */
function CapabilitiesEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<CapabilitiesView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let cancelled = false;
    api.capabilities.get(agentId).then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function toggle(key: keyof CapabilitiesView, enabled: boolean) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.capabilities.put(agentId, { [key]: enabled }));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  const rows: { key: keyof CapabilitiesView; label: string; about: string; locked: string }[] = [
    {
      key: "subagents",
      label: "hand tasks to subagents",
      about:
        "The agent can split work into tasks that run at once, each on a model and thinking it picks, with or without the chat so far. They show in the chat's steps, not as chats of their own. Each costs model calls.",
      locked: "Your role has subagents off; a team admin can turn them on.",
    },
    {
      key: "agent_queries",
      label: "ask your other agents",
      about:
        "The agent can put a question to another agent of yours and use its answer. The other agent answers from its own memory and tools, on its own model.",
      locked: "Your role does not let agents ask each other; a team admin can allow it.",
    },
  ];
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="capabilities-title">
      <h3 id="capabilities-title" className="display-h3 mb-2">
        working with other agents
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Applies on the agent&apos;s next start.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-col gap-4">
        {rows.map((row) => (
          <div key={row.key}>
            <label className="inline-flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={view[row.key].enabled}
                disabled={saving || (view[row.key].locked && !view[row.key].enabled)}
                onChange={(e) => void toggle(row.key, e.target.checked)}
              />
              {row.label}
            </label>
            <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
              {row.about}
            </p>
            {view[row.key].locked && (
              <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
                {row.locked}
              </p>
            )}
          </div>
        ))}
      </div>
    </section>
  );
}

/**
 * Tools whose every call waits for your approval in the chat (or /approve
 * in a channel). A name ending in * covers a prefix, such as all tools of
 * one MCP server. Applies on the agent's next start.
 */
function ApprovalsEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<ApprovalsView | null>(null);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let cancelled = false;
    api.approvals.get(agentId).then(
      (v) => {
        if (cancelled) return;
        setView(v);
        setText(v.tools.join("\n"));
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function save() {
    setSaving(true);
    setError(null);
    try {
      const tools = text
        .split(/[\s,]+/)
        .map((t) => t.trim())
        .filter((t) => t.length > 0);
      const v = await api.approvals.put(agentId, tools);
      setView(v);
      setText(v.tools.join("\n"));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="approvals-title">
      <h3 id="approvals-title" className="display-h3 mb-2">
        tools that need your approval
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Every call of these tools waits until you approve it in the chat, or with
        /approve in a channel; unanswered calls are refused after 10 minutes, and
        scheduled runs cannot use them. One name per line, such as{" "}
        <code className="font-mono">shell</code> or{" "}
        <code className="font-mono">mcp__github__*</code>. Applies on the agent&apos;s next
        start.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <textarea
        className="input w-full font-mono text-xs"
        rows={3}
        value={text}
        disabled={saving}
        onChange={(e) => setText(e.target.value)}
        aria-label="tools that need approval"
      />
      {view.inherited.length > 0 && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          Also, from your role: <span className="font-mono">{view.inherited.join(", ")}</span>
        </p>
      )}
      <div className="mt-2">
        <button
          type="button"
          className="btn-ghost"
          disabled={saving || text === view.tools.join("\n")}
          onClick={save}
        >
          save
        </button>
      </div>
    </section>
  );
}

/**
 * The agent's scheduled tasks: the ones it made from chat with its
 * `schedule` tool and the ones created over the API. Pause, resume or
 * delete them here.
 */
function ScheduledTasks({ agentId }: { agentId: string }) {
  const [jobs, setJobs] = useState<CronJobView[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    api.cron.list(agentId).then(setJobs, (e: unknown) =>
      setError(e instanceof Error ? e.message : String(e)),
    );
  }, [agentId]);
  useEffect(load, [load]);
  async function act(work: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await work();
      load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  if (!jobs) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="tasks-title">
      <h3 id="tasks-title" className="display-h3 mb-2">
        scheduled tasks
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Reminders and recurring jobs. Ask the agent in chat to create one, such as
        &quot;remind me at 17:00 to call Anna&quot; or &quot;every weekday at 9, summarise
        the news&quot;.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {jobs.length === 0 ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          No scheduled tasks.
        </p>
      ) : (
        <ul className="grid gap-3 text-sm">
          {jobs.map((job) => (
            <li key={job.id} className="flex flex-wrap items-start justify-between gap-2">
              <div className="min-w-0">
                <strong>{job.name}</strong>{" "}
                <span style={{ color: "var(--color-body)" }}>{job.summary}</span>
                <div className="text-xs" style={{ color: "var(--color-body)" }}>
                  {job.enabled
                    ? `next ${new Date(job.next_run_at).toLocaleString()}`
                    : job.summary.startsWith("once") && new Date(job.next_run_at) <= new Date()
                      ? "done"
                      : "paused"}
                  {job.last_run &&
                    (job.last_run.error
                      ? `; last run failed: ${job.last_run.error}`
                      : `; last run ${new Date(job.last_run.started_at).toLocaleString()}`)}
                </div>
                <div className="truncate text-xs" title={job.prompt}>
                  {job.prompt}
                </div>
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  title="run it now; a recurring task keeps its schedule, a one-shot is done"
                  onClick={() => act(() => api.cron.runNow(agentId, job.id))}
                >
                  run now
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  onClick={() => act(() => api.cron.setEnabled(agentId, job.id, !job.enabled))}
                >
                  {job.enabled ? "pause" : "resume"}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  onClick={() => act(() => api.cron.remove(agentId, job.id))}
                >
                  delete
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** Where a webhook's results go, as its select names them. */
const WEBHOOK_DELIVER: [string, string][] = [
  ["web", "its chat in the web chat"],
  ["last", "also where you wrote last"],
];

/** An agent's webhooks (issue #236): addresses outside systems call. */
function Webhooks({ agentId }: { agentId: string }) {
  const [hooks, setHooks] = useState<WebhookView[] | null>(null);
  const [channels, setChannels] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState<WebhookView | null>(null);
  const [name, setName] = useState("");
  const [instructions, setInstructions] = useState("");
  const [deliver, setDeliver] = useState("web");
  const load = useCallback(() => {
    api.webhooks.list(agentId).then(setHooks, (e: unknown) =>
      setError(e instanceof Error ? e.message : String(e)),
    );
    api.channels.access(agentId).then(
      (view) => setChannels([...new Set(view.accounts.map((a) => a.channel))]),
      () => setChannels([]),
    );
  }, [agentId]);
  useEffect(load, [load]);
  async function act(work: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await work();
      load();
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }
  const muted = { color: "var(--color-body)" };
  const options = [...WEBHOOK_DELIVER, ...channels.map((c): [string, string] => [c, `also to you on ${c}`])];
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  if (!hooks) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="webhooks-title">
      <h3 id="webhooks-title" className="display-h3 mb-2">
        webhooks
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        An address that other systems (an alert, a CI build, a form) call to have the agent act on what they send.
        What a call brings is treated as from someone other than you: reading tools and calls that run things wait
        for your approval, nothing is saved to your memory, and it cannot make tasks or ask other agents. Each
        webhook has its own chat in the web chat. It is served under the gateway&apos;s{" "}
        <span className="font-mono">listen</span> address (put it behind your proxy for outside callers); a caller
        sends the secret as <span className="font-mono">Authorization: Bearer</span> or{" "}
        <span className="font-mono">X-Havn-Token</span>, or signs the body with it (
        <span className="font-mono">X-Hub-Signature-256</span>, as GitHub does).
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {made && (
        <div className="mb-4 rounded border px-3 py-2 text-sm" role="status">
          <div>
            Webhook <span className="font-mono">{made.name}</span>: call{" "}
            <span className="font-mono wrap-anywhere">POST {made.path}</span>
          </div>
          <div>
            Secret, shown once: <span className="font-mono wrap-anywhere">{made.secret}</span>
          </div>
          <div className="text-xs" style={muted}>
            For example:{" "}
            <span className="font-mono wrap-anywhere">
              curl -X POST -H &quot;Authorization: Bearer {made.secret}&quot; --data &quot;hello&quot; http://
              {"<listen>"}
              {made.path}
            </span>
          </div>
        </div>
      )}
      <div className="mb-4 flex flex-col gap-2 text-sm">
        <div className="flex flex-wrap items-center gap-2">
          <input
            className="input"
            style={{ maxWidth: 200 }}
            placeholder="name, such as alerts"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
          <select className="input" style={{ maxWidth: 240 }} value={deliver} onChange={(e) => setDeliver(e.target.value)}>
            {options.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <textarea
          className="input"
          rows={2}
          placeholder="what to do with a call, such as: tell me which service is down and why"
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
        />
        <div>
          <button
            type="button"
            className="btn-ghost"
            disabled={busy || !name.trim()}
            onClick={() =>
              void act(async () => {
                setMade(await api.webhooks.create(agentId, { name: name.trim(), instructions, deliver }));
              }).then((ok) => {
                if (ok) {
                  setName("");
                  setInstructions("");
                }
              })
            }
          >
            make a webhook
          </button>
        </div>
      </div>
      {hooks.length === 0 ? (
        <p className="text-sm" style={muted}>
          None yet.
        </p>
      ) : (
        <ul className="flex flex-col gap-3 text-sm">
          {hooks.map((hook) => (
            <li key={hook.id}>
              <div>
                <span className="font-mono">{hook.name}</span>{" "}
                <span className="text-xs" style={muted}>
                  POST {hook.path} ·{" "}
                  {hook.last_called_at
                    ? `called ${hook.calls} ${hook.calls === 1 ? "time" : "times"}, last ${new Date(hook.last_called_at).toLocaleString()}`
                    : "not called yet"}
                </span>
              </div>
              {hook.instructions && <div className="text-xs wrap-anywhere">{hook.instructions}</div>}
              <div className="mt-1 flex flex-wrap items-center gap-2">
                <select
                  className="input"
                  style={{ maxWidth: 240 }}
                  value={hook.deliver}
                  disabled={busy}
                  onChange={(e) =>
                    void act(() =>
                      api.webhooks.update(agentId, hook.id, { instructions: hook.instructions, deliver: e.target.value }),
                    )
                  }
                  aria-label="where its results go"
                >
                  {(options.some(([v]) => v === hook.deliver)
                    ? options
                    : [...options, [hook.deliver, hook.deliver] as [string, string]]
                  ).map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  onClick={async () => {
                    if (
                      await confirmed({
                        title: "Delete this webhook?",
                        body: `Calls to ${hook.name} are refused from now on.`,
                        action: "delete",
                        danger: true,
                      })
                    ) {
                      void act(() => api.webhooks.remove(agentId, hook.id)).then((ok) => {
                        if (ok && made?.id === hook.id) setMade(null);
                      });
                    }
                  }}
                >
                  delete
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {origin && (
        <p className="mt-3 text-xs" style={muted}>
          The path is on the gateway&apos;s API address, not this page&apos;s ({origin}).
        </p>
      )}
    </section>
  );
}

/** The caller's time zone, which all their agents tell the time in. */
function TimezoneEditor() {
  const [view, setView] = useState<TimezoneView | null>(null);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const zones = useState<string[]>(() => {
    try {
      return Intl.supportedValuesOf("timeZone");
    } catch {
      return [];
    }
  })[0];
  const browser = Intl.DateTimeFormat().resolvedOptions().timeZone;
  useEffect(() => {
    let cancelled = false;
    api.timezone().then(
      (v) => {
        if (cancelled) return;
        setView(v);
        setDraft(v.timezone);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);
  async function save(timezone: string | null) {
    setSaving(true);
    setError(null);
    try {
      const v = await api.setTimezone(timezone);
      setView(v);
      setDraft(v.timezone);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="timezone-title">
      <h3 id="timezone-title" className="display-h3 mb-2">
        your time zone
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        All your agents tell the time in it, and read &quot;tomorrow at 9&quot; in it. It
        applies at once.{" "}
        {view.chosen ? "" : `Not set: the gateway's zone, ${view.host}, is used.`}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <input
          className="input font-mono"
          list="timezone-names"
          value={draft}
          disabled={saving}
          onChange={(e) => setDraft(e.target.value)}
          aria-label="time zone"
          style={{ minWidth: 240 }}
        />
        <datalist id="timezone-names">
          {zones.map((z) => (
            <option key={z} value={z} />
          ))}
        </datalist>
        <button
          type="button"
          className="btn-primary"
          disabled={saving || !draft.trim() || draft === view.timezone}
          onClick={() => save(draft.trim())}
        >
          save
        </button>
        {browser && browser !== view.timezone && (
          <button
            type="button"
            className="btn-ghost"
            disabled={saving}
            onClick={() => save(browser)}
          >
            use this browser&apos;s ({browser})
          </button>
        )}
        {view.chosen && (
          <button
            type="button"
            className="btn-ghost"
            disabled={saving}
            onClick={() => save(null)}
          >
            use the gateway&apos;s
          </button>
        )}
      </div>
    </section>
  );
}

// Web search and network egress, two switches in the agent's policy.
function WebAccessEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<AgentWebView | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A gateway older than these settings has no /agents/{id}/web.
  const [unsupported, setUnsupported] = useState(false);
  const [saving, setSaving] = useState(false);
  const [justSaved, flashSaved] = useFlash();

  useEffect(() => {
    let cancelled = false;
    api.search.agent(agentId).then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e) => {
        if (cancelled) return;
        if (e instanceof ApiError && e.status === 404) setUnsupported(true);
        else setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);

  async function save(patch: AgentWebPatch) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.search.patchAgent(agentId, patch));
      flashSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }

  if (unsupported) return null;
  const searchLocked = saving || (view !== null && !view.search_permitted && !view.can_search_web);
  const fetchLocked = saving || (view !== null && !view.fetch_permitted && !view.can_fetch_web);
  const transcribeLocked =
    saving || (view !== null && !view.transcribe_permitted && !view.can_transcribe);
  const videoLocked =
    saving || (view !== null && !view.watch_video_permitted && !view.can_watch_video);
  const egressLocked = saving || (view !== null && !view.egress_permitted && !view.egress_allowed);

  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="web-access-title">
      <h3 id="web-access-title" className="display-h3 mb-2">
        web access
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Changes apply on the agent&apos;s next start.
        <span className="ml-2" style={{ color: "var(--color-success-text)" }} role="status">
          {justSaved ? "saved" : ""}
        </span>
      </p>
      {error && (
        <div
          role="alert"
          className="mb-3 px-3 py-2 text-sm"
          style={{
            background: "rgba(234, 34, 97, 0.05)",
            border: "1px solid rgba(234, 34, 97, 0.3)",
            borderRadius: 4,
            color: "var(--color-ruby)",
          }}
        >
          {error}
        </div>
      )}
      {!view ? (
        !error && <p style={{ color: "var(--color-body)" }}>loading…</p>
      ) : (
        <div className="grid gap-4">
          <label className="flex items-start gap-3 text-sm">
            <input
              type="checkbox"
              className={`mt-1 h-4 w-4 shrink-0 ${searchLocked ? "cursor-not-allowed" : "cursor-pointer"}`}
              checked={view.can_search_web}
              disabled={searchLocked}
              onChange={(e) => save({ can_search_web: e.target.checked })}
            />
            <span>
              <strong>web search</strong>: the gateway searches for the agent, so it
              works without network access and the search key stays out of the
              sandbox. Queries go to the search provider.{" "}
              {view.search_backend ? (
                <>Searches use {view.search_backend}.</>
              ) : (
                <>
                  No search backend is set up yet: add a key on the{" "}
                  <Link href="/credentials" className="underline" style={{ color: "var(--color-stripe-purple)" }}>
                    credentials
                  </Link>{" "}
                  page.
                </>
              )}
              {!view.search_permitted && " Your role does not allow it."}
            </span>
          </label>
          <label className="flex items-start gap-3 text-sm">
            <input
              type="checkbox"
              className={`mt-1 h-4 w-4 shrink-0 ${fetchLocked ? "cursor-not-allowed" : "cursor-pointer"}`}
              checked={view.can_fetch_web}
              disabled={fetchLocked}
              onChange={(e) => save({ can_fetch_web: e.target.checked })}
            />
            <span>
              <strong>read web pages</strong>: the gateway reads a page or PDF for the
              agent and answers its question about it with a model call, so it works
              without network access. The agent can read only links you sent it, search
              results and links on pages it read.
              {!view.fetch_permitted && " Your role does not allow it."}
            </span>
          </label>
          <label className="flex items-start gap-3 text-sm">
            <input
              type="checkbox"
              className={`mt-1 h-4 w-4 shrink-0 ${transcribeLocked ? "cursor-not-allowed" : "cursor-pointer"}`}
              checked={view.can_transcribe}
              disabled={transcribeLocked}
              onChange={(e) => save({ can_transcribe: e.target.checked })}
            />
            <span>
              <strong>transcribe audio</strong>: the gateway sends an audio file of the
              agent&apos;s workspace to the transcription service and gives the agent its
              transcript, counted against the agent&apos;s budget.
              {!view.transcription && " The gateway has no [transcription] set up, so it is not offered."}
              {!view.transcribe_permitted && " Your role does not allow it."}
            </span>
          </label>
          <label className="flex items-start gap-3 text-sm">
            <input
              type="checkbox"
              className={`mt-1 h-4 w-4 shrink-0 ${videoLocked ? "cursor-not-allowed" : "cursor-pointer"}`}
              checked={view.can_watch_video}
              disabled={videoLocked}
              onChange={(e) => save({ can_watch_video: e.target.checked })}
            />
            <span>
              <strong>watch videos</strong>: the gateway sends a video of the agent&apos;s
              workspace and the agent&apos;s question to the gateway&apos;s video model and gives
              the agent its answer, counted against the agent&apos;s budget.
              {!view.video && " The gateway has no [video] set up, so it is not offered."}
              {!view.watch_video_permitted && " Your role does not allow it."}
            </span>
          </label>
          <label className="grid gap-1 text-sm">
            <span>
              <strong>network access</strong> of the agent&apos;s shell tools (pip, npm, git,
              curl). Private, link-local and gateway-host addresses stay blocked.
              {!view.egress_permitted && " Your role does not allow it."}
            </span>
            <select
              className="input"
              value={!view.egress_allowed ? "off" : view.egress_proxy ? "allowlist" : "all"}
              disabled={egressLocked}
              onChange={(e) => {
                const mode = e.target.value;
                save(
                  mode === "off"
                    ? { egress_allowed: false }
                    : { egress_allowed: true, egress_proxy: mode === "allowlist" },
                );
              }}
              style={{ maxWidth: 420 }}
            >
              <option value="off">off</option>
              <option value="allowlist">
                allowed domains; ask me about each new one
              </option>
              <option value="all">every public address</option>
            </select>
          </label>
          <DomainLists
            key={`${view.allowed_domains.join(",")}|${view.blocked_domains.join(",")}`}
            title="this agent"
            allowed={view.allowed_domains}
            blocked={view.blocked_domains}
            inheritedAllowed={view.inherited_allowed_domains}
            inheritedBlocked={view.inherited_blocked_domains}
            inheritedLabel="from you, your role and the operator"
            saving={saving}
            onSave={(allowed_domains, blocked_domains) =>
              save({ allowed_domains, blocked_domains })
            }
          />
          <MyDomainsEditor
            onSaved={() => {
              // The agent's inherited lines include the user's lists.
              void api.search.agent(agentId).then(setView, () => undefined);
            }}
          />
        </div>
      )}
    </section>
  );
}

function parseDomains(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((d) => d.trim().toLowerCase().replace(/\.$/, ""))
    .filter((d) => d.length > 0);
}

/**
 * Allowed and blocked domains at one level. Allowed domains can be read
 * by web_fetch without appearing in the conversation first; blocked ones
 * are never read and win over allowed ones. Inherited lists are shown
 * read-only: this level can add to them, not remove them. Callers key it
 * by the saved lists, so a save resets the text.
 */
function DomainLists({
  title,
  allowed,
  blocked,
  inheritedAllowed,
  inheritedBlocked,
  inheritedLabel,
  saving,
  onSave,
}: {
  title: string;
  allowed: string[];
  blocked: string[];
  inheritedAllowed: string[];
  inheritedBlocked: string[];
  inheritedLabel: string;
  saving: boolean;
  onSave: (allowed: string[], blocked: string[]) => void | Promise<void>;
}) {
  const [allowedText, setAllowedText] = useState(allowed.join("\n"));
  const [blockedText, setBlockedText] = useState(blocked.join("\n"));
  const changed =
    parseDomains(allowedText).join("\n") !== allowed.join("\n") ||
    parseDomains(blockedText).join("\n") !== blocked.join("\n");
  const inherited = (list: string[]) =>
    list.length > 0 && (
      <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
        Also, {inheritedLabel}: <span className="font-mono">{list.join(", ")}</span>
      </p>
    );
  return (
    <fieldset className="grid gap-2 text-sm">
      <legend className="mb-1">
        <strong>domains for {title}</strong>: one per line; a domain covers its
        subdomains. Allowed domains can be read without appearing in the
        conversation first; blocked domains are never read, even when allowed.
      </legend>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="grid gap-1">
          <span>allowed</span>
          <textarea
            className="input font-mono text-xs"
            rows={4}
            value={allowedText}
            disabled={saving}
            onChange={(e) => setAllowedText(e.target.value)}
            placeholder="docs.example.com"
          />
          {inherited(inheritedAllowed)}
        </label>
        <label className="grid gap-1">
          <span>blocked</span>
          <textarea
            className="input font-mono text-xs"
            rows={4}
            value={blockedText}
            disabled={saving}
            onChange={(e) => setBlockedText(e.target.value)}
            placeholder="ads.example.com"
          />
          {inherited(inheritedBlocked)}
        </label>
      </div>
      <div>
        <button
          type="button"
          className="btn-ghost"
          disabled={saving || !changed}
          onClick={() => onSave(parseDomains(allowedText), parseDomains(blockedText))}
        >
          save domains
        </button>
      </div>
    </fieldset>
  );
}

/** The caller's own domain lists, added to every agent they own. */
function MyDomainsEditor({ onSaved }: { onSaved: () => void }) {
  const [view, setView] = useState<MyDomainsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let cancelled = false;
    api.search.myDomains().then(
      (v) => {
        if (!cancelled) setView(v);
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);
  async function save(allowed_domains: string[], blocked_domains: string[]) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.search.putMyDomains({ allowed_domains, blocked_domains }));
      onSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  if (!view) return error ? <p className="text-sm" role="alert">{error}</p> : null;
  return (
    <div className="grid gap-2">
      {error && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <DomainLists
        key={`${view.allowed_domains.join(",")}|${view.blocked_domains.join(",")}`}
        title="all your agents"
        allowed={view.allowed_domains}
        blocked={view.blocked_domains}
        inheritedAllowed={view.admin_allowed_domains}
        inheritedBlocked={view.admin_blocked_domains}
        inheritedLabel="from your role and the operator"
        saving={saving}
        onSave={save}
      />
    </div>
  );
}

/**
 * MCP servers section (spec §13 Phase 3, remote servers issue #234). Lets
 * the owner toggle the master gate (`policy.permissions.can_use_mcp`) and
 * edit the whitelist (`policy.mcp_servers`): stdio binaries the operator
 * installed, and remote servers over Streamable HTTP or HTTP+SSE, with
 * headers, a bearer token or OAuth. The gateway re-validates everything on
 * PATCH; obvious mistakes are caught here first.
 *
 * Edits land on the agent's NEXT start (frozen-prompt invariant — the
 * runtime materialises the MCP server set in its boot sequence and
 * holds it for the rest of the session).
 */
function McpEditor({ agentId }: { agentId: string }) {
  const params = useSearchParams();
  const [view, setView] = useState<McpView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [justSaved, flashSaved] = useFlash();
  const form = useRef<HTMLDetailsElement>(null);

  // The form adds a server, or replaces the one being edited.
  const [editing, setEditing] = useState<string | null>(null);
  const [kind, setKind] = useState<"stdio" | "remote">("stdio");
  const [draftName, setDraftName] = useState("");
  const [draftBinary, setDraftBinary] = useState("");
  const [draftArgs, setDraftArgs] = useState(""); // space-separated; empty = none
  const [draftPathsRw, setDraftPathsRw] = useState(""); // newline-separated
  const [draftPathsRo, setDraftPathsRo] = useState("");
  const [draftUrl, setDraftUrl] = useState("");
  const [draftTransport, setDraftTransport] = useState<McpTransport>("auto");
  const [draftHeaders, setDraftHeaders] = useState(""); // `Name: value` a line
  const [draftAuth, setDraftAuth] = useState<McpAuth["type"]>("none");
  const [draftToken, setDraftToken] = useState("");
  const [draftClientId, setDraftClientId] = useState("");
  const [draftClientSecret, setDraftClientSecret] = useState("");
  const [draftScopes, setDraftScopes] = useState("");
  const [draftTimeout, setDraftTimeout] = useState(60);

  async function load() {
    try {
      setView(await api.mcp.get(agentId));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  useEffect(() => {
    let cancelled = false;
    api.mcp
      .get(agentId)
      .then((v) => {
        if (!cancelled) setView(v);
      })
      .catch((e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [agentId]);

  // Back from a provider: the callback says how connecting went.
  const backServer = params.get("mcp_server");
  const backFailed = params.get("mcp_oauth_error");
  const notice =
    backServer && params.get("mcp_oauth") === "connected"
      ? `"${backServer}" is connected. The agent uses it from its next start: stop and start it to use it now.`
      : null;
  const shownError =
    error ?? (backServer && backFailed ? `Connecting "${backServer}" failed: ${backFailed}` : null);

  async function setEnabled(can_use_mcp: boolean) {
    setSaving(true);
    setError(null);
    try {
      const next = await api.mcp.patch(agentId, { can_use_mcp });
      setView(next);
      flashSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }

  async function commitServers(
    next: Record<string, McpServerConfig>,
  ): Promise<boolean> {
    setSaving(true);
    setError(null);
    try {
      const updated = await api.mcp.patch(agentId, { servers: next });
      setView(updated);
      flashSaved();
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setSaving(false);
    }
  }

  async function removeServer(name: string) {
    if (!view) return;
    const next = { ...view.servers };
    delete next[name];
    await commitServers(next);
  }

  async function toggleServerEnabled(name: string) {
    if (!view) return;
    const cur = view.servers[name];
    if (!cur) return;
    const next = {
      ...view.servers,
      [name]: { ...cur, enabled: !cur.enabled },
    };
    await commitServers(next);
  }

  function resetForm() {
    setEditing(null);
    setDraftName("");
    setDraftBinary("");
    setDraftArgs("");
    setDraftPathsRw("");
    setDraftPathsRo("");
    setDraftUrl("");
    setDraftTransport("auto");
    setDraftHeaders("");
    setDraftAuth("none");
    setDraftToken("");
    setDraftClientId("");
    setDraftClientSecret("");
    setDraftScopes("");
    setDraftTimeout(60);
  }

  function editServer(name: string) {
    const cfg = view?.servers[name];
    if (!cfg) return;
    resetForm();
    setEditing(name);
    setDraftName(name);
    setDraftTimeout(cfg.timeout_seconds);
    if (cfg.url) {
      setKind("remote");
      setDraftUrl(cfg.url);
      setDraftTransport(cfg.transport ?? "auto");
      setDraftHeaders(headersText(cfg.headers ?? {}));
      const auth = cfg.auth ?? { type: "none" };
      setDraftAuth(auth.type);
      if (auth.type === "bearer") setDraftToken(auth.token);
      if (auth.type === "oauth") {
        setDraftClientId(auth.client_id ?? "");
        setDraftClientSecret(auth.client_secret ?? "");
        setDraftScopes((auth.scopes ?? []).join(" "));
      }
    } else {
      setKind("stdio");
      setDraftBinary(cfg.binary);
      setDraftArgs(cfg.args.join(" "));
      setDraftPathsRw(cfg.extra_paths_rw.join("\n"));
      setDraftPathsRo(cfg.extra_paths_ro.join("\n"));
    }
    if (form.current) form.current.open = true;
  }

  async function addServer(e: React.FormEvent) {
    e.preventDefault();
    if (!view) return;
    const trimmed = draftName.trim();
    if (!trimmed) {
      setError("server name is required");
      return;
    }
    if (trimmed !== editing && view.servers[trimmed]) {
      setError(`server name "${trimmed}" already exists`);
      return;
    }
    const kept = editing ? view.servers[editing] : undefined;
    let cfg: McpServerConfig;
    if (kind === "stdio") {
      if (!draftBinary) {
        setError("pick a binary (operator must install it under /usr/share/havn/mcp-servers/ first)");
        return;
      }
      cfg = {
        binary: draftBinary,
        args: draftArgs.trim() ? draftArgs.trim().split(/\s+/) : [],
        // env is set through the API and kept as it was.
        env: kept && !kept.url ? kept.env : {},
        extra_paths_rw: splitPaths(draftPathsRw),
        extra_paths_ro: splitPaths(draftPathsRo),
        timeout_seconds: draftTimeout,
        enabled: kept?.enabled ?? true,
      };
    } else {
      const url = draftUrl.trim();
      if (!hostOf(url)) {
        setError("the URL must be http:// or https:// with a host");
        return;
      }
      const headers = parseHeaders(draftHeaders);
      if (typeof headers === "string") {
        setError(headers);
        return;
      }
      let auth: McpAuth = { type: "none" };
      if (draftAuth === "bearer") {
        if (!draftToken.trim()) {
          setError("a bearer token is required, best as secret:<name>");
          return;
        }
        auth = { type: "bearer", token: draftToken.trim() };
      } else if (draftAuth === "oauth") {
        if (!url.startsWith("https://")) {
          setError("OAuth needs an https URL");
          return;
        }
        auth = { type: "oauth" };
        if (draftClientId.trim()) auth.client_id = draftClientId.trim();
        if (draftClientSecret.trim()) auth.client_secret = draftClientSecret.trim();
        const scopes = draftScopes.trim() ? draftScopes.trim().split(/\s+/) : [];
        if (scopes.length > 0) auth.scopes = scopes;
      }
      cfg = {
        binary: "",
        args: [],
        env: {},
        extra_paths_rw: [],
        extra_paths_ro: [],
        timeout_seconds: draftTimeout,
        enabled: kept?.enabled ?? true,
        url,
        transport: draftTransport,
        headers,
        auth,
      };
    }
    const next = { ...view.servers };
    if (editing) delete next[editing];
    next[trimmed] = cfg;
    if (await commitServers(next)) resetForm();
  }

  async function connect(name: string) {
    setError(null);
    try {
      const { authorization_url } = await api.mcp.connect(agentId, name);
      // Only ever to an https page: a URL the server's metadata made up must
      // not run as script here.
      if (!isHttpsUrl(authorization_url)) {
        setError("the authorization server's address is not an https URL; not following it");
        return;
      }
      window.location.assign(authorization_url);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function disconnect(name: string) {
    if (
      !(await confirmed({
        title: `Disconnect ${name}?`,
        body: "Its OAuth tokens are forgotten, and the agent loses the server at its next start. Revoke the grant at the provider too.",
        action: "disconnect",
        danger: true,
      }))
    )
      return;
    setError(null);
    try {
      await api.mcp.disconnect(agentId, name);
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function allowHost(host: string) {
    setError(null);
    try {
      const web = await api.search.agent(agentId);
      if (!web.allowed_domains.includes(host)) {
        await api.search.patchAgent(agentId, {
          allowed_domains: [...web.allowed_domains, host],
        });
      }
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  const serverEntries = view ? Object.entries(view.servers) : [];
  const literal = [
    ...Object.entries(parseHeadersLoose(draftHeaders))
      .filter(([, v]) => looksLikeSecret(v))
      .map(([k]) => `header ${k}`),
    ...(draftAuth === "bearer" && looksLikeSecret(draftToken) ? ["the bearer token"] : []),
    ...(draftAuth === "oauth" && looksLikeSecret(draftClientSecret) ? ["the client secret"] : []),
  ];
  const plainHttp =
    draftUrl.trim().startsWith("http://") && (draftAuth !== "none" || draftHeaders.trim() !== "");

  return (
    <section className="mt-10 card px-4 py-4">
      <h3 className="display-h3 mb-2">MCP servers</h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Model Context Protocol servers the agent can invoke as
        <code className="font-mono"> mcp__&lt;server&gt;__&lt;tool&gt;</code>:
        stdio binaries the operator installed under{" "}
        <code className="font-mono">/usr/share/havn/mcp-servers/</code>, and
        remote servers at a URL, which the agent reaches through its network
        access like any other host. Changes apply on the agent&apos;s next start.
      </p>
      {notice && (
        <div
          className="mb-3 px-3 py-2 text-sm"
          style={{
            border: "1px solid var(--color-border)",
            borderRadius: 4,
            color: "var(--color-success-text)",
          }}
        >
          {notice}
        </div>
      )}
      {shownError && (
        <div
          className="mb-3 px-3 py-2 text-sm"
          style={{
            background: "rgba(234, 34, 97, 0.05)",
            border: "1px solid rgba(234, 34, 97, 0.3)",
            borderRadius: 4,
            color: "var(--color-ruby)",
          }}
        >
          {shownError}
        </div>
      )}
      {!view ? (
        <p style={{ color: "var(--color-body)" }}>loading…</p>
      ) : (
        <>
          <label className="mb-4 flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={view.can_use_mcp}
              disabled={saving}
              onChange={(e) => setEnabled(e.target.checked)}
            />
            <span>
              <strong>can_use_mcp</strong> — master gate. When off, the
              runtime ignores every server below (defence-in-depth: the
              policy gate makes the tool registry unaware of MCP, even
              if servers are configured).
            </span>
          </label>

          {serverEntries.length === 0 ? (
            <p
              className="mb-4 text-sm"
              style={{ color: "var(--color-body)" }}
            >
              No servers configured yet.{" "}
              {view.available_binaries.length === 0
                ? "No binaries detected at /usr/share/havn/mcp-servers/."
                : `${view.available_binaries.length} binary/-ies detected on host.`}
            </p>
          ) : (
            <ul className="mb-4 grid gap-2 text-sm">
              {serverEntries.map(([name, cfg]) => (
                <McpServerRow
                  key={name}
                  name={name}
                  cfg={cfg}
                  view={view}
                  saving={saving}
                  onToggle={() => toggleServerEnabled(name)}
                  onEdit={() => editServer(name)}
                  onRemove={() => removeServer(name)}
                  onConnect={() => connect(name)}
                  onDisconnect={() => disconnect(name)}
                  onAllow={allowHost}
                />
              ))}
            </ul>
          )}

          <details className="mt-2" ref={form}>
            <summary
              className="cursor-pointer text-sm"
              style={{ color: "var(--color-stripe-purple)" }}
            >
              {editing ? `edit ${editing}` : "add a server"}
            </summary>
            <form
              onSubmit={addServer}
              className="mt-3 grid gap-3 px-3 py-3"
              style={{
                background: "var(--color-surface-muted)",
                borderRadius: 4,
              }}
            >
              <Field
                label="name"
                hint="Your alias. Becomes the prefix in mcp__<name>__<tool>; must be unique within this agent."
              >
                <input
                  type="text"
                  value={draftName}
                  onChange={(e) => setDraftName(e.target.value)}
                  className="input font-mono"
                  placeholder="e.g. filesystem"
                />
              </Field>
              <Field
                label="kind"
                hint="A binary the operator installed, run in the agent's sandbox, or a server at a URL."
              >
                <select
                  value={kind}
                  onChange={(e) => setKind(e.target.value as "stdio" | "remote")}
                  className="input"
                >
                  <option value="stdio">stdio binary</option>
                  <option value="remote" disabled={!view.remote.allowed}>
                    remote URL{view.remote.allowed ? "" : " (not allowed by the operator)"}
                  </option>
                </select>
              </Field>
              {kind === "stdio" ? (
                <>
                  <Field
                    label="binary"
                    hint={
                      view.available_binaries.length === 0
                        ? "No binaries detected. Install one at /usr/share/havn/mcp-servers/<name> on the host before configuring."
                        : "File name under /usr/share/havn/mcp-servers/ — never a path."
                    }
                  >
                    <select
                      value={draftBinary}
                      onChange={(e) => setDraftBinary(e.target.value)}
                      className="input font-mono"
                      disabled={view.available_binaries.length === 0}
                    >
                      <option value="">—</option>
                      {view.available_binaries.map((b) => (
                        <option key={b} value={b}>
                          {b}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field
                    label="args"
                    hint="Space-separated. Leave empty for none. Quoting / shell expansion is NOT supported — args go straight to execve."
                  >
                    <input
                      type="text"
                      value={draftArgs}
                      onChange={(e) => setDraftArgs(e.target.value)}
                      className="input font-mono"
                      placeholder="--root /workspace/data"
                    />
                  </Field>
                  <Field
                    label="extra_paths_rw"
                    hint="Newline-separated host paths the server may read+write. Unioned into the agent's Landlock allowlist. Typical: /workspace/data."
                  >
                    <textarea
                      value={draftPathsRw}
                      onChange={(e) => setDraftPathsRw(e.target.value)}
                      className="input font-mono"
                      rows={2}
                      style={{ minHeight: 50, fontSize: 12 }}
                    />
                  </Field>
                  <Field
                    label="extra_paths_ro"
                    hint="Newline-separated host paths the server may read but not write."
                  >
                    <textarea
                      value={draftPathsRo}
                      onChange={(e) => setDraftPathsRo(e.target.value)}
                      className="input font-mono"
                      rows={2}
                      style={{ minHeight: 50, fontSize: 12 }}
                    />
                  </Field>
                </>
              ) : (
                <>
                  <Field
                    label="URL"
                    hint={
                      view.remote.hosts.length > 0
                        ? `The server's MCP endpoint. The operator allows these hosts only: ${view.remote.hosts.join(", ")}.`
                        : "The server's MCP endpoint, such as https://mcp.example.com/mcp. Through the egress proxy, on port 443 (https) or 80 (http)."
                    }
                  >
                    <input
                      type="url"
                      value={draftUrl}
                      onChange={(e) => setDraftUrl(e.target.value)}
                      className="input font-mono"
                      placeholder="https://mcp.example.com/mcp"
                    />
                  </Field>
                  <Field
                    label="transport"
                    hint="auto tries Streamable HTTP, then the older HTTP+SSE transport; pick one when the server speaks only that."
                  >
                    <select
                      value={draftTransport}
                      onChange={(e) => setDraftTransport(e.target.value as McpTransport)}
                      className="input"
                    >
                      <option value="auto">auto</option>
                      <option value="streamable_http">Streamable HTTP</option>
                      <option value="sse">HTTP+SSE</option>
                    </select>
                  </Field>
                  <Field
                    label="headers"
                    hint="One Name: value a line, sent with every request. A value secret:<name> is one of this agent's secrets (see Secrets); type keys there, not here."
                  >
                    <textarea
                      value={draftHeaders}
                      onChange={(e) => setDraftHeaders(e.target.value)}
                      className="input font-mono"
                      rows={2}
                      style={{ minHeight: 50, fontSize: 12 }}
                      placeholder="X-Api-Key: secret:example"
                    />
                  </Field>
                  <Field
                    label="authorization"
                    hint="A bearer token, or OAuth: you connect the server here once it is saved, and the gateway keeps and refreshes its tokens."
                  >
                    <select
                      value={draftAuth}
                      onChange={(e) => setDraftAuth(e.target.value as McpAuth["type"])}
                      className="input"
                    >
                      <option value="none">none</option>
                      <option value="bearer">bearer token</option>
                      <option value="oauth">OAuth</option>
                    </select>
                  </Field>
                  {draftAuth === "bearer" && (
                    <Field
                      label="token"
                      hint="Sent as Authorization: Bearer <token>. Best secret:<name>, one of this agent's secrets."
                    >
                      <input
                        type="text"
                        value={draftToken}
                        onChange={(e) => setDraftToken(e.target.value)}
                        className="input font-mono"
                        placeholder="secret:linear"
                        autoComplete="off"
                      />
                    </Field>
                  )}
                  {draftAuth === "oauth" && (
                    <>
                      <Field
                        label="client id"
                        hint="Leave empty when the server registers clients itself (most do). Otherwise the id of an app you registered with the provider, with this redirect URL: the dashboard's address followed by /api/mcp/oauth/callback."
                      >
                        <input
                          type="text"
                          value={draftClientId}
                          onChange={(e) => setDraftClientId(e.target.value)}
                          className="input font-mono"
                          autoComplete="off"
                        />
                      </Field>
                      <Field
                        label="client secret"
                        hint="Only with a client id whose app has one; best secret:<name>."
                      >
                        <input
                          type="text"
                          value={draftClientSecret}
                          onChange={(e) => setDraftClientSecret(e.target.value)}
                          className="input font-mono"
                          placeholder="secret:example-client"
                          autoComplete="off"
                        />
                      </Field>
                      <Field
                        label="scopes"
                        hint="Space-separated; empty asks for those the server names."
                      >
                        <input
                          type="text"
                          value={draftScopes}
                          onChange={(e) => setDraftScopes(e.target.value)}
                          className="input font-mono"
                        />
                      </Field>
                    </>
                  )}
                  {literal.length > 0 && (
                    <p className="text-xs" style={{ color: "var(--color-ruby)" }}>
                      {literal.join(", ")} looks like a key typed in as text. It is stored in the
                      agent&apos;s settings as it is, where the settings page and the API show it.
                      Set it as a secret in the Secrets section and write secret:&lt;name&gt; here instead.
                    </p>
                  )}
                  {plainHttp && (
                    <p className="text-xs" style={{ color: "var(--color-ruby)" }}>
                      This URL is plain http: the headers and token cross the network unencrypted.
                    </p>
                  )}
                </>
              )}
              <Field
                label="timeout_seconds"
                hint="How long one tool call may run before it returns an error to the agent."
              >
                <input
                  type="number"
                  min={1}
                  value={draftTimeout}
                  onChange={(e) => setDraftTimeout(Math.max(1, Number(e.target.value) || 1))}
                  className="input font-mono"
                />
              </Field>
              <div className="flex items-center gap-2">
                <button
                  type="submit"
                  className="btn-primary"
                  disabled={saving}
                >
                  {saving ? "saving…" : editing ? "save server" : "add server"}
                </button>
                {editing && (
                  <button type="button" className="text-xs" onClick={resetForm}>
                    cancel
                  </button>
                )}
                {justSaved && (
                  <span
                    className="ml-2 text-xs"
                    style={{ color: "var(--color-success-text)" }}
                  >
                    saved
                  </span>
                )}
              </div>
            </form>
          </details>
        </>
      )}
    </section>
  );
}

/** One server of the MCP section: what it is, how it runs, and its OAuth. */
function McpServerRow({
  name,
  cfg,
  view,
  saving,
  onToggle,
  onEdit,
  onRemove,
  onConnect,
  onDisconnect,
  onAllow,
}: {
  name: string;
  cfg: McpServerConfig;
  view: McpView;
  saving: boolean;
  onToggle: () => void;
  onEdit: () => void;
  onRemove: () => void;
  onConnect: () => void;
  onDisconnect: () => void;
  onAllow: (host: string) => void;
}) {
  const muted = { fontSize: 12, color: "var(--color-body)" };
  const bad = { fontSize: 12, color: "var(--color-ruby)" };
  const link = {
    background: "none",
    border: "none",
    cursor: saving ? "not-allowed" : "pointer",
    padding: 0,
  };
  const status = view.status?.find((s) => s.name === name);
  const host = cfg.url ? hostOf(cfg.url) : null;
  const reach = view.reach[name];
  const oauth = cfg.auth?.type === "oauth" ? view.oauth[name] : undefined;
  const oauthCurrent = oauth && oauth.url === cfg.url && !oauth.error;
  return (
    <li
      className="grid gap-1 py-2"
      style={{ borderTop: "1px solid var(--color-border)" }}
    >
      <div className="flex flex-wrap items-center gap-3">
        <code className="font-mono">{name}</code>
        <span style={muted}>{cfg.url ? "remote" : "stdio"}</span>
        <label className="flex items-center gap-1" style={muted}>
          <input
            type="checkbox"
            checked={cfg.enabled}
            disabled={saving}
            onChange={onToggle}
          />
          enabled
        </label>
        <button type="button" onClick={onEdit} disabled={saving} className="text-xs" style={link}>
          edit
        </button>
        <button
          type="button"
          onClick={onRemove}
          disabled={saving}
          className="text-xs"
          style={{ ...link, color: "var(--color-ruby)" }}
        >
          remove
        </button>
      </div>
      {cfg.url ? (
        <div style={muted}>
          <code className="font-mono">{cfg.url}</code>
          {" · "}
          {cfg.transport === "sse"
            ? "HTTP+SSE"
            : cfg.transport === "streamable_http"
              ? "Streamable HTTP"
              : "auto"}
          {" · "}
          {cfg.auth?.type === "bearer"
            ? "bearer token"
            : cfg.auth?.type === "oauth"
              ? "OAuth"
              : "no authorization"}
          {Object.keys(cfg.headers ?? {}).length > 0 &&
            ` · headers ${Object.keys(cfg.headers ?? {}).join(", ")}`}
        </div>
      ) : (
        <div style={muted}>
          <code className="font-mono">{cfg.binary}</code>
          {cfg.args.length > 0 && ` ${cfg.args.join(" ")}`}
          {(cfg.extra_paths_rw.length > 0 || cfg.extra_paths_ro.length > 0) &&
            ` · ${cfg.extra_paths_rw.length} rw / ${cfg.extra_paths_ro.length} ro paths`}
        </div>
      )}
      {view.refused[name] && <div style={bad}>Does not run as set here: {view.refused[name]}.</div>}
      {host && reach === "none" && (
        <div style={bad}>This agent has no network access, so it cannot reach {host}.</div>
      )}
      {host && reach === "blocked" && <div style={bad}>{host} is on this agent&apos;s blocked domains.</div>}
      {host && reach === "ask" && (
        <div style={muted}>
          {host} is not on this agent&apos;s allowed domains: you are asked in the chat when the agent
          connects.{" "}
          <button
            type="button"
            className="text-xs underline"
            style={link}
            onClick={() => onAllow(host)}
          >
            allow {host}
          </button>
        </div>
      )}
      {cfg.auth?.type === "oauth" && (
        <div className="flex flex-wrap items-center gap-2" style={muted}>
          {oauthCurrent ? (
            <>
              <span style={{ color: "var(--color-success-text)" }}>OAuth connected</span>
              {oauth.expires_at && <span>token refreshed before {new Date(oauth.expires_at).toLocaleString()}</span>}
              <button type="button" className="text-xs underline" style={link} onClick={onDisconnect}>
                disconnect
              </button>
            </>
          ) : (
            <>
              <span>
                {oauth?.error
                  ? `OAuth: ${oauth.error}`
                  : oauth
                    ? "OAuth was connected for another URL"
                    : "OAuth not connected"}
              </span>
              <button
                type="button"
                className="text-xs underline"
                style={link}
                onClick={onConnect}
                disabled={saving || Boolean(view.refused[name])}
              >
                connect
              </button>
              {oauth && (
                <button type="button" className="text-xs underline" style={link} onClick={onDisconnect}>
                  forget
                </button>
              )}
            </>
          )}
        </div>
      )}
      {cfg.enabled && view.can_use_mcp && (
        <div style={status?.error ? bad : muted}>
          {!view.status
            ? "The agent is not running; the server starts with it."
            : !status
              ? "Not running: added or changed since the agent started."
              : status.connected
                ? `Up, ${status.tools?.length ?? 0} tools${status.tools?.length ? `: ${status.tools.join(", ")}` : ""}${status.error ? `. Since: ${status.error}` : ""}`
                : `Did not start: ${status.error ?? "unknown"}`}
        </div>
      )}
    </li>
  );
}

/** Whether `url` is an https URL. */
function isHttpsUrl(url: string): boolean {
  try {
    return new URL(url).protocol === "https:";
  } catch {
    return false;
  }
}

/** The host of an http(s) URL, or null. */
function hostOf(url: string): string | null {
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return null;
    return parsed.hostname || null;
  } catch {
    return null;
  }
}

/** Headers as the editor shows them: one `Name: value` a line. */
function headersText(headers: Record<string, string>): string {
  return Object.entries(headers)
    .map(([name, value]) => `${name}: ${value}`)
    .join("\n");
}

/** `Name: value` lines as headers, or why they are not. */
function parseHeaders(text: string): Record<string, string> | string {
  const headers: Record<string, string> = {};
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line) continue;
    const at = line.indexOf(":");
    if (at <= 0) return `"${line}" is not Name: value`;
    headers[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return headers;
}

/** The headers of lines that parse, for the warning while typing. */
function parseHeadersLoose(text: string): Record<string, string> {
  const parsed = parseHeaders(text);
  return typeof parsed === "string" ? {} : parsed;
}

/** A value typed in as text that looks like a key rather than `secret:<name>`. */
function looksLikeSecret(value: string): boolean {
  const text = value.trim();
  if (!text || text.startsWith("secret:")) return false;
  const word = text.split(/\s+/).pop() ?? "";
  return word.length >= 16 && /[A-Za-z]/.test(word) && /[0-9]/.test(word);
}

/** The shell environment as the editor shows it: one `NAME=value` a line. */
function envText(env: Record<string, string>): string {
  return Object.entries(env)
    .map(([name, value]) => `${name}=${value}`)
    .join("\n");
}

/** `NAME=value` lines as a shell environment; blank lines are skipped. */
function parseEnv(text: string): Record<string, string> | string {
  const env: Record<string, string> = {};
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line) continue;
    const at = line.indexOf("=");
    if (at <= 0) return `"${line}" is not NAME=value`;
    env[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return env;
}

/**
 * The agent's secrets (issue #233): set and remove them, answer the ones the
 * agent asked for, and give shell commands variables. No value is ever
 * shown again, here or to the agent's model.
 */
function SecretsEditor({ agentId }: { agentId: string }) {
  const [view, setView] = useState<SecretsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // What is typed for each secret, by name; "" for the new one.
  const [values, setValues] = useState<Record<string, string>>({});
  // For a requested secret: give it as the variable the agent asked for.
  const [asVariable, setAsVariable] = useState<Record<string, boolean>>({});
  const [name, setName] = useState("");
  const [variable, setVariable] = useState("");
  const [envDraft, setEnvDraft] = useState("");
  const [savedEnv, flashEnv] = useFlash();
  // The hosts typed for each secret, by name, while not saved.
  const [hostDrafts, setHostDrafts] = useState<Record<string, string>>({});
  // The places typed for each secret, by name, while not saved.
  const [placeDrafts, setPlaceDrafts] = useState<Record<string, string>>({});
  useEffect(() => {
    let cancelled = false;
    api.secrets.list(agentId).then(
      (v) => {
        if (cancelled) return;
        setView(v);
        setEnvDraft(envText(v.shell_env));
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [agentId]);
  async function act(work: () => Promise<SecretsView>, savesEnv = false): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      const before = view ? envText(view.shell_env) : "";
      const next = await work();
      setView(next);
      // Edits not saved yet stay; the saved environment replaces a draft
      // that had none.
      setEnvDraft((draft) => (savesEnv || draft === before ? envText(next.shell_env) : draft));
      return true;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }
  function typed(key: string, value: string) {
    setValues((all) => ({ ...all, [key]: value }));
  }
  async function set(secret: string, key: string, env?: string) {
    const value = values[key] ?? "";
    const ok = await act(() => api.secrets.set(agentId, secret, value, env));
    // The value is not kept in the page once sent.
    typed(key, "");
    return ok;
  }
  async function protect(on: boolean) {
    setBusy(true);
    setError(null);
    try {
      await api.agents.patch(agentId, { config: { protect_secrets: on } });
      setView(await api.secrets.list(agentId));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  async function saveHosts(secret: string, text: string) {
    const hosts = text
      .split(/[\s,]+/)
      .map((h) => h.trim())
      .filter(Boolean);
    const ok = await act(() => api.secrets.setHosts(agentId, secret, hosts));
    if (ok) {
      setHostDrafts((all) => {
        const next = { ...all };
        delete next[secret];
        return next;
      });
    }
  }
  async function savePlaces(secret: string, text: string) {
    const places = text
      .split(",")
      .map((p) => p.trim())
      .filter(Boolean);
    const ok = await act(() => api.secrets.setPlaces(agentId, secret, places));
    if (ok) {
      setPlaceDrafts((all) => {
        const next = { ...all };
        delete next[secret];
        return next;
      });
    }
  }
  if (!view) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  const muted = { color: "var(--color-body)" };
  const requested = view.secrets.filter((s) => !s.set);
  const kept = view.secrets.filter((s) => s.set);
  const protection = view.protection;
  const pending = protection.running !== undefined && protection.running !== protection.on;
  const shellEnv = parseEnv(envDraft);
  const valueInput = (key: string, label: string) => (
    <input
      type="password"
      className="input"
      style={{ maxWidth: 320 }}
      autoComplete="new-password"
      spellCheck={false}
      placeholder="value"
      aria-label={label}
      value={values[key] ?? ""}
      disabled={busy || !view.encrypts}
      onChange={(e) => typed(key, e.target.value)}
    />
  );
  return (
    <>
      <section className="mt-10 card px-4 py-4" aria-labelledby="secrets-title">
        <h3 id="secrets-title" className="display-h3 mb-2">
          secrets for tools
        </h3>
        <p className="mb-2 text-sm" style={muted}>
          Tokens and keys the agent&apos;s tools use. Shell commands get a secret as the variable you give it
          below; an MCP server through <span className="font-mono">secret:&lt;name&gt;</span> in its env, from the
          agent&apos;s next start. Values are encrypted with the gateway&apos;s key and never shown again, here or
          in a chat: in what a tool prints, the agent&apos;s model sees{" "}
          <span className="font-mono">[secret:&lt;name&gt;]</span> in place of a value (values under{" "}
          {view.min_redacted_chars} characters are not replaced; spaces around a value are dropped).{" "}
          {protection.on
            ? "Protected, the agent holds a placeholder for each secret, never the value: the egress proxy puts the value in only in HTTPS requests to the hosts you bind the secret to (named in full), and only where a credential goes: the Authorization header, a header that carries keys (such as X-Api-Key) or a query parameter such as api_key, as all of its value; or only where you say, beside its hosts: authorization (after its scheme), header <name>, query <name> or path <pattern> (the path from its start, {} where the value goes, as /bot{}/), separated by commas. A request with the placeholder anywhere else is refused, and a body is never touched."
            : "The agent can still use the value it is given, and send it where it can reach: give a secret only to an agent you trust with it, or protect them."}
        </p>
        <label className="mb-1 inline-flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={protection.on}
            disabled={busy || protection.for_every_agent}
            onChange={(e) => void protect(e.target.checked)}
          />
          protect this agent&apos;s secrets
        </label>
        {protection.for_every_agent && (
          <p className="mb-2 text-xs" style={muted}>
            On for every agent on this gateway (gateway settings).
          </p>
        )}
        {pending && (
          <p className="mb-2 text-xs" style={{ color: "var(--color-ruby)" }}>
            The running agent started with its secrets {protection.running ? "protected" : "not protected"}: this
            applies from its next start.
          </p>
        )}
        {protection.on && !protection.available && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            The egress proxy does not run on this gateway, or has no CA: protected, no secret, nor a remote MCP
            server&apos;s OAuth token, reaches any host.
          </p>
        )}
        {protection.on && (
          <p className="mb-2 text-xs" style={muted}>
            Protected, the agent&apos;s network goes through the egress proxy, which asks you about each new domain. A
            tool that checks a token itself, without sending it, cannot use a placeholder.
          </p>
        )}
        {!view.encrypts && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            Secrets cannot be set: the gateway has no HAVN_AGE_KEY.
          </p>
        )}
        {view.refused_mcp_servers.length > 0 && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            Not started:{" "}
            <span className="font-mono">{view.refused_mcp_servers.join(", ")}</span>. Their env refers to secrets,
            and they run with settings your role supplies (which a team admin writes), not this agent&apos;s own, so
            they do not get your secrets. Define the server in this agent&apos;s MCP settings to give it one.
          </p>
        )}
        {error && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            {error}
          </p>
        )}
        {requested.length > 0 && (
          <div className="mb-4">
            <h4 className="mb-1 text-sm font-semibold">asked for by the agent</h4>
            <p className="mb-2 text-xs" style={muted}>
              Anyone who can chat with the agent, or what it reads (a web page, a file), can lead it to ask. Enter a
              value only for a request you expected.
            </p>
            <ul className="flex flex-col gap-3 text-sm">
              {requested.map((secret) => {
                const asked = secret.requested;
                const env = asked?.env;
                const give = env !== undefined && (asVariable[secret.name] ?? false);
                return (
                  <li key={secret.name}>
                    <div>
                      <span className="font-mono">{secret.name}</span>{" "}
                      <span className="text-xs" style={muted}>
                        asked {asked ? new Date(asked.at).toLocaleString() : ""}
                        {asked && asked.again > 0
                          ? ` · asked again ${asked.again} ${asked.again === 1 ? "time" : "times"}`
                          : ""}
                      </span>
                    </div>
                    {asked && (
                      <div
                        className="text-xs"
                        style={asked.by_owner ? muted : { color: "var(--color-ruby)" }}
                      >
                        {asked.by_owner
                          ? `While answering you${asked.asked_in ? `, in ${asked.asked_in === "web chat" ? "your web chat" : asked.asked_in}` : ""}.`
                          : asked.asked_by || asked.asked_in
                            ? `While answering someone else: ${asked.asked_by ?? "unknown"}${
                                asked.asked_in ? `, in ${asked.asked_in}` : ""
                              }.`
                            : "In a scheduled task or a heartbeat, not in a chat."}
                      </div>
                    )}
                    {asked && <div className="text-xs wrap-anywhere">The agent&apos;s reason: {asked.reason}</div>}
                    <div className="mt-1 flex flex-wrap items-center gap-2">
                      {valueInput(secret.name, `value of ${secret.name}`)}
                      {env !== undefined && (
                        <label className="inline-flex items-center gap-1 text-xs">
                          <input
                            type="checkbox"
                            checked={give}
                            disabled={busy}
                            onChange={(e) => setAsVariable((all) => ({ ...all, [secret.name]: e.target.checked }))}
                          />
                          shell commands get it as <span className="font-mono">${env}</span>
                        </label>
                      )}
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy || !view.encrypts || !(values[secret.name] ?? "").trim()}
                        onClick={() => void set(secret.name, secret.name, give ? env : undefined)}
                      >
                        set
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy}
                        onClick={() => void act(() => api.secrets.remove(agentId, secret.name))}
                      >
                        dismiss
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          </div>
        )}
        {kept.length === 0 ? (
          <p className="mb-3 text-sm" style={muted}>
            No secrets set.
          </p>
        ) : (
          <ul className="mb-4 flex flex-col gap-3 text-sm">
            {kept.map((secret) => (
              <li key={secret.name}>
                <div>
                  <span className="font-mono">{secret.name}</span>{" "}
                  <span className="text-xs" style={muted}>
                    set {new Date(secret.updated_at).toLocaleString()}
                    {secret.variables.length > 0
                      ? ` · shell commands get it as ${secret.variables.map((v) => `$${v}`).join(", ")}`
                      : " · no shell variable gets it"}
                  </span>
                </div>
                {(protection.on || protection.running === true) && (
                  <div className="mt-1 flex flex-wrap items-center gap-2">
                    <input
                      className="input font-mono text-xs"
                      style={{ maxWidth: 320 }}
                      spellCheck={false}
                      placeholder="hosts, such as api.github.com"
                      aria-label={`hosts ${secret.name} is sent to`}
                      value={hostDrafts[secret.name] ?? secret.hosts.join(", ")}
                      disabled={busy}
                      onChange={(e) => setHostDrafts((all) => ({ ...all, [secret.name]: e.target.value }))}
                    />
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={busy || hostDrafts[secret.name] === undefined}
                      onClick={() => void saveHosts(secret.name, hostDrafts[secret.name] ?? "")}
                    >
                      save hosts
                    </button>
                    {secret.hosts.length === 0 && (
                      <span className="text-xs" style={{ color: "var(--color-ruby)" }}>
                        bound to no host: the agent cannot use it
                      </span>
                    )}
                  </div>
                )}
                {(protection.on || protection.running === true) && (
                  <div className="mt-1 flex flex-wrap items-center gap-2">
                    <input
                      className="input font-mono text-xs"
                      style={{ maxWidth: 320 }}
                      spellCheck={false}
                      placeholder="where a credential goes"
                      aria-label={`where in a request ${secret.name} goes`}
                      value={placeDrafts[secret.name] ?? secret.places.join(", ")}
                      disabled={busy}
                      onChange={(e) => setPlaceDrafts((all) => ({ ...all, [secret.name]: e.target.value }))}
                    />
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={busy || placeDrafts[secret.name] === undefined}
                      onClick={() => void savePlaces(secret.name, placeDrafts[secret.name] ?? "")}
                    >
                      save places
                    </button>
                  </div>
                )}
                <div className="mt-1 flex flex-wrap items-center gap-2">
                  {valueInput(secret.name, `new value of ${secret.name}`)}
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy || !view.encrypts || !(values[secret.name] ?? "").trim()}
                    onClick={() => void set(secret.name, secret.name)}
                  >
                    replace
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy}
                    onClick={async () => {
                      if (
                        await confirmed({
                          title: `Remove the secret ${secret.name}?`,
                          body: "Shell commands lose it at once, MCP servers at the agent's next start. What the agent already did with it cannot be undone.",
                          action: "remove",
                          danger: true,
                        })
                      ) {
                        void act(() => api.secrets.remove(agentId, secret.name));
                      }
                    }}
                  >
                    remove
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <input
            className="input"
            style={{ maxWidth: 200 }}
            placeholder="name, such as github"
            aria-label="name of a new secret"
            value={name}
            disabled={busy || !view.encrypts}
            onChange={(e) => setName(e.target.value)}
          />
          {valueInput("", "value of the new secret")}
          <input
            className="input font-mono"
            style={{ maxWidth: 260 }}
            placeholder="variable, such as GH_TOKEN"
            aria-label="shell variable for the new secret (optional)"
            value={variable}
            disabled={busy || !view.encrypts}
            onChange={(e) => setVariable(e.target.value)}
          />
          <button
            type="button"
            className="btn-ghost"
            disabled={busy || !view.encrypts || !name.trim() || !(values[""] ?? "").trim()}
            onClick={() =>
              void set(name.trim(), "", variable.trim() || undefined).then((ok) => {
                if (ok) {
                  setName("");
                  setVariable("");
                }
              })
            }
          >
            set
          </button>
        </div>
        <p className="mt-1 text-xs" style={muted}>
          A name has letters, digits, <span className="font-mono">_</span>, <span className="font-mono">-</span> and{" "}
          <span className="font-mono">.</span>. The variable is optional; you can also map one below.
        </p>
      </section>

      <section className="mt-10 card px-4 py-4" aria-labelledby="shell-env-title">
        <h3 id="shell-env-title" className="display-h3 mb-2">
          shell environment
        </h3>
        <p className="mb-3 text-sm" style={muted}>
          Variables every shell command of the agent gets, one <span className="font-mono">NAME=value</span> a line.
          A value <span className="font-mono">secret:&lt;name&gt;</span> is that secret; one not set leaves the
          variable out. Other values are kept as you write them, in the agent&apos;s settings, so put anything
          sensitive in a secret. Applies to the next command, also of a running agent.
        </p>
        <textarea
          className="input w-full font-mono text-xs"
          rows={4}
          value={envDraft}
          disabled={busy}
          spellCheck={false}
          placeholder="GH_TOKEN=secret:github"
          onChange={(e) => setEnvDraft(e.target.value)}
          aria-label="shell environment"
        />
        {typeof shellEnv === "string" && (
          <p className="mt-1 text-xs" role="alert" style={{ color: "var(--color-ruby)" }}>
            {shellEnv}
          </p>
        )}
        <div className="mt-2 flex items-center gap-3">
          <button
            type="button"
            className="btn-ghost"
            disabled={busy || typeof shellEnv === "string" || envDraft === envText(view.shell_env)}
            onClick={() => {
              if (typeof shellEnv === "string") return;
              void act(() => api.secrets.setShellEnv(agentId, shellEnv), true).then((ok) => {
                if (ok) flashEnv();
              });
            }}
          >
            save
          </button>
          <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
            {savedEnv ? "saved" : ""}
          </span>
        </div>
      </section>
    </>
  );
}

/** Newline-separated path list parser. Trims, drops empties. */
function splitPaths(raw: string): string[] {
  return raw
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

/**
 * Retrieval-layer editor (spec §9.4 / §13). Lets an operator switch
 * the embedding provider at runtime — one config drives both typed
 * memory AND skill discovery (mirrors the backend, where both go
 * through the shared `HybridSource` pipeline).
 *
 * Persistence semantics, surfaced in the hint text (per Linux-service
 * convention — see spec §1.6 "infrastructure not SaaS"):
 *
 * - PATCH is **in-memory** — the gateway swaps an `Arc<ArcSwap>` so
 *   subsequent agent spawns Welcome with the new config.
 * - **Already-running** agents keep their snapshot (frozen-prompt
 *   invariant); restart them to pick up the change.
 * - The change is lost on **gateway restart** unless the operator
 *   also edits `~/.config/havn/config.toml` (the canonical source of
 *   truth — file-driven so IaC / backups / Linux-service expectations
 *   keep working).
 */
function embeddingForm(embedding: EmbeddingStatus) {
  const cfg = embedding.config as Record<string, unknown>;
  const oa = (cfg.openai as Record<string, unknown> | undefined) ?? {};
  const lo = (cfg.local as Record<string, unknown> | undefined) ?? {};
  const hr = (cfg.hrr as Record<string, unknown> | undefined) ?? {};
  const str = (v: unknown, fallback: string) => (typeof v === "string" ? v : fallback);
  const num = (v: unknown, fallback: string) => (typeof v === "number" ? String(v) : fallback);
  return {
    provider: embedding.provider,
    openaiModel: str(oa.model, "text-embedding-3-small"),
    openaiDimensions: num(oa.dimensions, "1536"),
    openaiApiKeyEnv: str(oa.api_key_env, "OPENAI_API_KEY"),
    openaiBaseUrl: str(oa.base_url, "https://api.openai.com/v1"),
    localModel: str(lo.model, "BAAI/bge-small-en-v1.5"),
    localDimensions: num(lo.dimensions, "384"),
    hrrDimensions: num(hr.dimensions, "1024"),
  };
}

function RetrievalEditor({
  embedding,
  onChange,
}: {
  embedding: EmbeddingStatus;
  onChange: (next: EmbeddingStatus) => void;
}) {
  const [initial] = useState(() => embeddingForm(embedding));
  const [provider, setProvider] = useState(initial.provider);
  const [openaiModel, setOpenaiModel] = useState(initial.openaiModel);
  const [openaiDimensions, setOpenaiDimensions] = useState(initial.openaiDimensions);
  const [openaiApiKeyEnv, setOpenaiApiKeyEnv] = useState(initial.openaiApiKeyEnv);
  const [openaiBaseUrl, setOpenaiBaseUrl] = useState(initial.openaiBaseUrl);
  const [localModel, setLocalModel] = useState(initial.localModel);
  const [localDimensions, setLocalDimensions] = useState(initial.localDimensions);
  const [hrrDimensions, setHrrDimensions] = useState(initial.hrrDimensions);

  const [saving, setSaving] = useState(false);
  const [justSaved, flashSaved] = useFlash();
  const [error, setError] = useState<string | null>(null);

  async function onSave() {
    setSaving(true);
    setError(null);
    try {
      const body: Record<string, unknown> = { provider };
      if (provider === "openai") {
        const dim = Number.parseInt(openaiDimensions, 10);
        if (!Number.isFinite(dim) || dim <= 0) {
          throw new Error("dimensions must be a positive integer");
        }
        body.openai = {
          model: openaiModel.trim() || "text-embedding-3-small",
          dimensions: dim,
          api_key_env: openaiApiKeyEnv.trim() || "OPENAI_API_KEY",
          base_url: openaiBaseUrl.trim() || "https://api.openai.com/v1",
        };
      } else if (provider === "local") {
        const dim = Number.parseInt(localDimensions, 10);
        if (!Number.isFinite(dim) || dim <= 0) {
          throw new Error("dimensions must be a positive integer");
        }
        body.local = {
          model: localModel.trim() || "BAAI/bge-small-en-v1.5",
          dimensions: dim,
        };
      } else if (provider === "hrr") {
        const dim = Number.parseInt(hrrDimensions, 10);
        if (!Number.isFinite(dim) || dim <= 0) {
          throw new Error("dimensions must be a positive integer");
        }
        body.hrr = { dimensions: dim };
      }
      const next = await api.patchEmbedding(
        body as { provider: string; [k: string]: unknown },
      );
      onChange(next);
      // Show what the gateway applied, not just what was typed.
      const applied = embeddingForm(next);
      setProvider(applied.provider);
      setOpenaiModel(applied.openaiModel);
      setOpenaiDimensions(applied.openaiDimensions);
      setOpenaiApiKeyEnv(applied.openaiApiKeyEnv);
      setOpenaiBaseUrl(applied.openaiBaseUrl);
      setLocalModel(applied.localModel);
      setLocalDimensions(applied.localDimensions);
      setHrrDimensions(applied.hrrDimensions);
      flashSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }


  return (
    <section className="mt-10 card px-4 py-4">
      <h3 className="display-h3 mb-2">retrieval layer</h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        Hybrid retrieval (vector + BM25 keyword) drives both typed
        memory and skill discovery — one config, both surfaces. Switch
        the provider here; the change applies to the{" "}
        <strong>next agent spawn</strong> immediately. Running agents keep
        the setting they started with; restart them to pick up the change. The override is held{" "}
        <strong>in-memory</strong>: a gateway restart reverts to the
        value in <code className="font-mono">~/.config/havn/config.toml</code>
        , the canonical source of truth — edit there too if you want
        the change to stick.
      </p>
      {!embedding ? (
        <p style={{ color: "var(--color-body)" }}>loading…</p>
      ) : (
        <>
          {error && (
            <div
              className="mb-3 px-3 py-2 text-sm"
              style={{
                background: "rgba(234, 34, 97, 0.05)",
                border: "1px solid rgba(234, 34, 97, 0.3)",
                borderRadius: 4,
                color: "var(--color-ruby)",
              }}
            >
              {error}
            </div>
          )}
          <div className="grid gap-4">
            <Field
              label="provider"
              hint="disabled = FTS5 keyword-only (the default). openai = remote semantic embeddings (recommended). local = fastembed-rs (requires --features local-embed at build time). hrr = pure-Rust deterministic bag-of-tokens (zero deps, weakest semantic recall)."
            >
              <select
                value={provider}
                onChange={(e) => setProvider(e.target.value)}
                className="input font-mono"
              >
                <option value="disabled">disabled</option>
                <option value="openai">openai</option>
                <option value="local">local</option>
                <option value="hrr">hrr</option>
              </select>
            </Field>

            {provider === "openai" && (
              <>
                <Field
                  label="model"
                  hint="text-embedding-3-small (1536d, $0.02/1M tokens) recommended. text-embedding-3-large (3072d) for higher quality at ~6× the cost."
                >
                  <input
                    type="text"
                    value={openaiModel}
                    onChange={(e) => setOpenaiModel(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
                <Field
                  label="dimensions"
                  hint="Output vector dim. text-embedding-3-* supports server-side dimensionality reduction — set this lower than the model's native dim to save storage."
                >
                  <input
                    type="number"
                    value={openaiDimensions}
                    onChange={(e) => setOpenaiDimensions(e.target.value)}
                    className="input font-mono"
                    min={1}
                  />
                </Field>
                <Field
                  label="api_key_env"
                  hint="Env var name on the gateway host whose value is the API key. Default OPENAI_API_KEY. The key value itself is never sent to the dashboard."
                >
                  <input
                    type="text"
                    value={openaiApiKeyEnv}
                    onChange={(e) => setOpenaiApiKeyEnv(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
                <Field
                  label="base_url"
                  hint="Default https://api.openai.com/v1. Override for Azure OpenAI / Together / vLLM / any OpenAI-compatible endpoint."
                >
                  <input
                    type="text"
                    value={openaiBaseUrl}
                    onChange={(e) => setOpenaiBaseUrl(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
              </>
            )}

            {provider === "local" && (
              <>
                <Field
                  label="model"
                  hint="Hugging Face id. Tested: BAAI/bge-small-en-v1.5 (384d), BAAI/bge-base-en-v1.5 (768d), BAAI/bge-large-en-v1.5 (1024d), nomic-ai/nomic-embed-text-v1.5 (768d), intfloat/multilingual-e5-small (384d). Requires the runtime built with --features local-embed."
                >
                  <input
                    type="text"
                    value={localModel}
                    onChange={(e) => setLocalModel(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
                <Field
                  label="dimensions"
                  hint="Must match the model's native dim — e.g. bge-small = 384, bge-base = 768."
                >
                  <input
                    type="number"
                    value={localDimensions}
                    onChange={(e) => setLocalDimensions(e.target.value)}
                    className="input font-mono"
                    min={1}
                  />
                </Field>
              </>
            )}

            {provider === "hrr" && (
              <Field
                label="dimensions"
                hint="1024 mirrors Hermes's HRR default and balances recall + cosine stability. HRR has no semantic recall — use only when openai/local are off the table (air-gapped, no model files allowed)."
              >
                <input
                  type="number"
                  value={hrrDimensions}
                  onChange={(e) => setHrrDimensions(e.target.value)}
                  className="input font-mono"
                  min={1}
                />
              </Field>
            )}

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onSave}
                disabled={saving}
                className="btn-primary"
                style={{
                  opacity: saving ? 0.5 : 1,
                  cursor: saving ? "not-allowed" : "pointer",
                }}
              >
                {saving ? "saving…" : "save"}
              </button>
              {justSaved && (
                <span
                  className="text-xs"
                  style={{ color: "var(--color-success-text)" }}
                >
                  swapped — affects next agent spawn
                </span>
              )}
              {embedding.hybrid_enabled ? (
                <span
                  className="pill ml-auto"
                  style={{
                    background: "rgba(83, 58, 253, 0.08)",
                    color: "var(--color-stripe-purple)",
                  }}
                  title={`Active: ${embedding.provider}`}
                >
                  hybrid on ({embedding.provider})
                </span>
              ) : (
                <span className="pill pill-stopped ml-auto">
                  keyword-only
                </span>
              )}
            </div>
          </div>
        </>
      )}
    </section>
  );
}

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint: string;
  children: React.ReactNode;
}) {
  const hintId = useId();
  // The control is described by the hint beside it.
  const control = isValidElement<{ "aria-describedby"?: string }>(children)
    ? cloneElement(children, { "aria-describedby": hintId })
    : children;
  return (
    <div className="grid gap-1.5">
      <label className="grid gap-1.5">
        <span
          className="text-sm"
          style={{ color: "var(--color-label)", fontWeight: 400 }}
        >
          {label}
        </span>
        {control}
      </label>
      <Hint id={hintId} text={hint} />
    </div>
  );
}

/** A setting's description: one line, and all of it on "more" when it is longer. */
function Hint({ id, text }: { id: string; text: string }) {
  const [all, setAll] = useState(false);
  const [long, setLong] = useState(false);
  const line = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    const el = line.current;
    if (!el) return;
    const measure = () => {
      if (!all) setLong(el.scrollHeight > el.clientHeight + 1);
    };
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, [all, text]);
  return (
    <span className="flex items-start gap-1 text-xs" style={{ color: "var(--color-body)" }}>
      <span ref={line} id={id} className={all ? undefined : "line-clamp-1"}>
        {text}
      </span>
      {long && (
        <button
          type="button"
          className="shrink-0 underline decoration-dotted underline-offset-2"
          aria-expanded={all}
          onClick={(e) => {
            e.preventDefault();
            setAll(!all);
          }}
        >
          {all ? "less" : "more"}
        </button>
      )}
    </span>
  );
}
