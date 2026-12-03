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
import { useFormatter, useTranslations } from "use-intl";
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

type Words = ReturnType<typeof useTranslations<"agentSettings">>;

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
  const t = useTranslations("agentSettings");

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
      setSaveError(t("page.nameEmpty"));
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
        title: t("page.deleteTitle", { name: agent.name }),
        body: t("page.deleteBody"),
        action: t("page.deleteAgent"),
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
        {t("loading")}
      </div>
    );
  }

  const running = agent.connected;
  const basicsSave = (
    <div className="grid gap-2">
      <div className="flex items-center gap-3">
        <button type="submit" className="btn-primary" disabled={busy}>
          {busy ? t("actions.saving") : t("actions.save")}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? t("page.savedNextStart") : ""}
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
          {t("page.backToChat")}
        </Link>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-3">
          <h1 className="display-h1">{agent.name}</h1>
          <span className={`pill ${running ? "pill-running" : agent.status === "error" ? "pill-error" : "pill-stopped"}`}>
            {running ? t("page.running") : agent.status === "error" ? t("page.failed") : t("page.stopped")}
          </span>
          <div className="flex w-full gap-2 sm:ml-auto sm:w-auto">
            <Link href={`/agent?id=${id}`} className="btn-ghost flex-1 text-center sm:flex-none">
              {t("page.openChat")}
            </Link>
            <button
              type="button"
              className="btn-quiet flex-1 sm:flex-none"
              disabled={switching}
              onClick={() => void toggleRunning()}
            >
              {switching
                ? running
                  ? t("page.stopping")
                  : t("page.starting")
                : running
                  ? t("page.stop")
                  : t("page.start")}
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
        <Tile size="s" icon={Cpu} label={t("sections.model")} onOpen={() => open("model")}>
          <span className="datum datum-words">{modelName(model || models?.effective_default || "", models, t)}</span>
          <span className="caption">
            {[providerOf(model || models?.effective_default || ""), model ? t("tiles.modelChosen") : t("tiles.modelDefault")]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </Tile>
        <Tile size="s" icon={Activity} label={t("sections.heartbeat")} onOpen={() => open("heartbeat")}>
          <span className="datum">
            {heartbeatMin.trim() || "30"}
            <span className="datum-unit">{t("tiles.minutes")}</span>
          </span>
          <span className="caption">{deliverLabel(heartbeatTo, t)}</span>
        </Tile>
        <Tile
          size="m"
          icon={Layers}
          label={t("sections.memory")}
          pill={
            (summary.dreaming?.proposals?.length ?? 0) > 0 ? (
              <span className="pill pill-attention">{t("tiles.needsYou")}</span>
            ) : undefined
          }
          onOpen={() => open("memory")}
        >
          <span className="datum">
            {summary.facts ?? "—"}
            <span className="datum-unit">{t("tiles.facts")}</span>
          </span>
          <span className="caption">
            {summary.dreaming === undefined
              ? ""
              : summary.dreaming.running
                ? t("tiles.dreamingNow")
                : summary.dreaming.last_ran_at
                ? changeCount(summary.dreaming) === 0
                  ? t("tiles.dreamingNothing", { ago: ago(summary.dreaming.last_ran_at, t) })
                  : t("tiles.dreamingChanges", {
                      ago: ago(summary.dreaming.last_ran_at, t),
                      count: changeCount(summary.dreaming),
                    })
                : t("tiles.dreamingNever")}
          </span>
        </Tile>
        <Tile size="m" icon={MessageSquare} label={t("sections.chatApps")} onOpen={() => open("chat-apps")}>
          {!linksKnown ? (
            <span className="datum">—</span>
          ) : linked.length > 0 ? (
            <>
              <span className="datum">
                {linked.length}
                <span className="datum-unit">{t("tiles.linkedToYou")}</span>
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
              <span className="datum datum-words">{t("tiles.noneLinked")}</span>
              <span className="caption">{t("tiles.pairHint")}</span>
            </>
          )}
        </Tile>
        <ScheduleTile jobs={summary.cron} onOpen={() => open("schedule")} />
        <Tile size="m" icon={FileText} label={t("sections.soul")} onOpen={() => open("soul")}>
          {summary.soul ? (
            <>
              <span className="datum datum-quote">“{summary.soul}”</span>
              <span className="caption">{t("tiles.soulCaption")}</span>
            </>
          ) : (
            <>
              <span className="datum datum-words">{t("tiles.soulEmpty")}</span>
              <span className="caption">{t("tiles.soulEmptyCaption")}</span>
            </>
          )}
        </Tile>
        <Tile
          size="s"
          icon={Lock}
          label={t("sections.secrets")}
          pill={
            secretsAsked(summary.secrets) > 0 ? <span className="pill pill-attention">{t("tiles.needsYou")}</span> : undefined
          }
          onOpen={() => open("secrets")}
        >
          <span className="datum">{summary.secrets?.secrets.filter((s) => s.set).length ?? "—"}</span>
          <span className="caption">
            {secretsAsked(summary.secrets) > 0
              ? t("tiles.secretsAsked", { count: secretsAsked(summary.secrets) })
              : t("tiles.secretsFor")}
          </span>
        </Tile>
        <Tile size="s" icon={Globe} label={t("sections.general")} onOpen={() => open("general")}>
          <span className="datum datum-words">{language === "zh" ? "中文" : "English"}</span>
          <span className="caption">
            {[
              summary.timezone ? zoneName(summary.timezone.timezone) : null,
              summary.titles ? t(summary.titles.enabled ? "tiles.chatTitlesOn" : "tiles.chatTitlesOff") : null,
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </Tile>
      </div>

      <h2 className="mb-2.5 mt-8 text-sm font-medium" style={{ color: "var(--color-label)" }}>
        {t("page.more")}
      </h2>
      <div className="row-list">
        <button type="button" className="row-link" aria-haspopup="dialog" onClick={() => open("webhooks")}>
          <Zap aria-hidden="true" />
          <span className="row-link-label">{t("sections.webhooks")}</span>
          <span className="row-link-value">{summary.webhooks ?? ""}</span>
          <ChevronRight aria-hidden="true" />
        </button>
        <button type="button" className="row-link" aria-haspopup="dialog" onClick={() => open("retrieval")}>
          <Search aria-hidden="true" />
          <span className="row-link-label">{t("sections.memorySearch")}</span>
          <span className="row-link-value">
            {embedding ? (embedding.hybrid_enabled ? t("page.keywordsAndMeaning") : t("page.keywords")) : ""}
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
            {t("page.deleteHeading")}
          </span>
          {t("page.deleteAbout")}
        </p>
        <button type="button" className="btn-danger" onClick={onDelete}>
          {t("page.deleteAgent")}
        </button>
      </div>

      <SettingsSheet id="general" title={t("sections.general")} icon={Globe} open={sheet === "general"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("general"); }} className="grid gap-6">
          <Field label={t("general.nameLabel")} hint={t("general.nameHint")}>
            <input
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              className="input"
              placeholder={t("general.namePlaceholder")}
              required
            />
          </Field>
          <Field
            label={t("general.languageLabel")}
            hint={t("general.languageHint")}
          >
            <select
              value={language}
              onChange={(e) => setLanguage(e.target.value === "zh" ? "zh" : "en")}
              className="input"
              style={{ maxWidth: 200 }}
            >
              {/* eslint-disable-next-line no-restricted-syntax -- a name, the same in every language */}
              <option value="en">English</option>
              <option value="zh">中文</option>
            </select>
          </Field>
          {basicsSave}
        </form>
        <TimezoneEditor />
        <TitlesEditor agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="model" title={t("sections.model")} icon={Cpu} open={sheet === "model"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("model"); }} className="grid gap-6">
          <Field
            label={t("model.label")}
            hint={t("model.hint")}
          >
            <select value={model} onChange={(e) => setModel(e.target.value)} className="input font-mono">
              <option value="">
                {models?.effective_default
                  ? t("model.gatewayDefaultNamed", { model: models.effective_default })
                  : t("model.gatewayDefault")}
              </option>
              {(models?.models ?? []).map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label ? `${m.label} (${m.id})` : m.id}
                </option>
              ))}
              {model && !models?.models.some((m) => m.id === model) && (
                <option value={model}>{t("model.notListed", { model })}</option>
              )}
            </select>
            <p className="mt-1.5 text-xs" style={{ color: "var(--color-body)" }}>
              <Link href="/models" className="underline">
                {t("model.manage")}
              </Link>
            </p>
          </Field>
          {basicsSave}
        </form>
      </SettingsSheet>

      <SettingsSheet id="heartbeat" title={t("sections.heartbeat")} icon={Activity} open={sheet === "heartbeat"} onClose={close}>
        <form onSubmit={(e) => { e.preventDefault(); void saveBasics("heartbeat"); }} className="grid gap-6">
          <Field
            label={t("heartbeat.intervalLabel")}
            hint={t("heartbeat.intervalHint")}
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
            label={t("heartbeat.toLabel")}
            hint={t("heartbeat.toHint")}
          >
            <select
              value={heartbeatTo}
              onChange={(e) => setHeartbeatTo(e.target.value)}
              className="input"
              style={{ maxWidth: 280 }}
            >
              <option value="last">{t("heartbeat.toLast")}</option>
              <option value="web">{t("heartbeat.toWeb")}</option>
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

      <SettingsSheet id="memory" title={t("sections.memory")} icon={Layers} open={sheet === "memory"} onClose={close}>
        <div className="row-list">
          <Link href={`/agent/memory?id=${id}`} className="row-link">
            <Layers aria-hidden="true" />
            <span className="row-link-label">{t("memory.openPage")}</span>
            <span className="row-link-value">
              {summary.facts !== undefined ? t("memory.facts", { count: summary.facts }) : ""}
            </span>
            <ChevronRight aria-hidden="true" />
          </Link>
        </div>
        <DreamingEditor key={running ? "running" : "stopped"} agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="soul" title={t("sections.soul")} icon={FileText} open={sheet === "soul"} onClose={close}>
        <BootstrapEditor agentId={id} only="system" />
      </SettingsSheet>

      <SettingsSheet id="schedule" title={t("sections.schedule")} icon={Clock} open={sheet === "schedule"} onClose={close}>
        <ScheduledTasks agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="chat-apps" title={t("sections.chatApps")} icon={MessageSquare} open={sheet === "chat-apps"} onClose={close}>
        <ChannelPairing agentId={id} />
        <BotAccess agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="tools" title={t("sections.tools")} icon={Shield} open={sheet === "tools"} onClose={close}>
        <ApprovalsEditor agentId={id} />
        <AccessEditor agentId={id} />
        <WebAccessEditor agentId={id} />
        <WorkspaceAccessEditor agentId={id} />
        <CapabilitiesEditor agentId={id} />
        <McpEditor key={running ? "running" : "stopped"} agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="secrets" title={t("sections.secrets")} icon={Lock} open={sheet === "secrets"} onClose={close}>
        <SecretsEditor agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="webhooks" title={t("sections.webhooks")} icon={Zap} open={sheet === "webhooks"} onClose={close}>
        <Webhooks agentId={id} />
      </SettingsSheet>

      <SettingsSheet id="retrieval" title={t("sections.memorySearch")} icon={Search} open={sheet === "retrieval"} onClose={close}>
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
function ago(iso: string, t: Words): string {
  const minutes = Math.round((Date.now() - new Date(iso).getTime()) / 60000);
  if (minutes < 1) return t("ago.justNow");
  if (minutes < 60) return t("ago.minutes", { minutes });
  const hours = Math.round(minutes / 60);
  if (hours < 48) return t("ago.hours", { hours });
  return t("ago.days", { days: Math.round(hours / 24) });
}

/** How many entries and pages the last dreaming pass changed. */
function changeCount(status: DreamingStatus): number {
  return (status.last_changes?.length ?? 0) + (status.last_page_changes?.length ?? 0);
}

/** A time zone as a person reads it: UTC for `Etc/UTC`, a city's name with spaces. */
function zoneName(zone: string): string {
  if (/^(Etc\/)?(UTC|GMT|UCT|Zulu|Universal)$/.test(zone)) return "UTC";
  return zone.replace(/_/g, " ");
}

/** A model's name without its provider: its label when the list has one. */
function modelName(id: string, models: ModelsView | null, t: Words): string {
  if (!id) return t("model.gatewayDefault");
  const listed = models?.models.find((m) => m.id === id);
  if (listed?.label) return listed.label;
  return id.includes(":") ? id.slice(id.indexOf(":") + 1) : id;
}

/** The provider a model id names, before its first `:`. */
function providerOf(id: string): string | null {
  return id.includes(":") ? id.slice(0, id.indexOf(":")) : null;
}

function deliverLabel(to: string, t: Words): string {
  if (to === "last") return t("heartbeat.deliverLast");
  if (to === "web") return t("heartbeat.deliverWeb");
  return t("heartbeat.deliverTo", { channel: to });
}

function secretsAsked(secrets: SecretsView | undefined): number {
  return secrets?.secrets.filter((s) => !s.set && s.requested).length ?? 0;
}

/** What the agent may do without asking, and what it asks about. */
function ToolsTile({ summary, onOpen }: { summary: Summary; onOpen: () => void }) {
  const t = useTranslations("agentSettings");
  // The role's tools ask first too.
  const asking = summary.approvals
    ? new Set([...summary.approvals.tools, ...summary.approvals.inherited]).size
    : undefined;
  const servers = summary.mcp ? Object.keys(summary.mcp.servers).length : undefined;
  const connected = summary.mcp?.status?.filter((s) => s.connected).length;
  const web = summary.web
    ? [summary.web.can_search_web && t("tiles.webSearch"), summary.web.can_fetch_web && t("tiles.webFetch")]
        .filter(Boolean)
        .join(", ") || t("actions.off")
    : "—";
  return (
    <Tile size="l" icon={Shield} label={t("sections.tools")} onOpen={onOpen}>
      {asking === undefined ? (
        <span className="datum">—</span>
      ) : asking > 0 ? (
        <span className="datum">
          {asking}
          <span className="datum-unit">{t("tiles.toolsAskFirst", { count: asking })}</span>
        </span>
      ) : (
        <span className="datum datum-words">{t("tiles.noToolAsks")}</span>
      )}
      <span className="caption">{asking ? t("tiles.toolsAsking") : t("tiles.toolsNotAsking")}</span>
      <span className="tile-facts">
        <span className="tile-fact">
          <span>{t("tiles.alwaysAllowed")}</span>
          <span>{summary.access === undefined ? "—" : t("tiles.rules", { count: summary.access })}</span>
        </span>
        <span className="tile-fact">
          <span>{t("tiles.web")}</span>
          <span>{web}</span>
        </span>
        <span className="tile-fact">
          <span>{t("tiles.mcpServers")}</span>
          <span>
            {servers === undefined
              ? "—"
              : servers === 0
                ? t("tiles.none")
                : connected !== undefined
                  ? t("tiles.connectedOf", { connected, servers })
                  : `${servers}`}
          </span>
        </span>
        <span className="tile-fact">
          <span>{t("tiles.subagents")}</span>
          <span>
            {summary.capabilities
              ? summary.capabilities.subagents.enabled
                ? t("actions.on")
                : t("actions.off")
              : "—"}
          </span>
        </span>
      </span>
    </Tile>
  );
}

/** When the next scheduled task runs. */
function ScheduleTile({ jobs, onOpen }: { jobs: CronJobView[] | undefined; onOpen: () => void }) {
  const t = useTranslations("agentSettings");
  const format = useFormatter();
  const next = (jobs ?? [])
    .filter((j) => j.enabled)
    .sort((a, b) => a.next_run_at.localeCompare(b.next_run_at))[0];
  return (
    <Tile size="m" icon={Clock} label={t("sections.schedule")} onOpen={onOpen}>
      {next ? (
        <>
          <span className="datum">
            {format.dateTime(new Date(next.next_run_at), {
              weekday: "short",
              hour: "2-digit",
              minute: "2-digit",
            })}
            <span className="datum-unit">{t("tiles.next")}</span>
          </span>
          <span className="caption">{t("tiles.tasksInAll", { name: next.name, count: jobs?.length ?? 0 })}</span>
        </>
      ) : (
        <>
          <span className="datum datum-words">{jobs === undefined ? "—" : t("tiles.noneScheduled")}</span>
          <span className="caption">{t("tiles.schedulesWhenAsked")}</span>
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
  const t = useTranslations("agentSettings");
  return <Sheet {...props} note={t("sections.note")} />;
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
  const t = useTranslations("agentSettings");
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
            {t("bootstrap.soulWarning")}
          </p>
          <BootstrapFileEditor
            title={t("bootstrap.soulTitle")}
            hint={t("bootstrap.soulHint")}
            value={system}
            onChange={setSystem}
            loaded={loaded?.system ?? ""}
            onSave={() => save("system", system)}
            saving={saving === "system"}
            justSaved={savedSystem}
          />
          <p className="text-xs" style={{ color: "var(--color-body)" }}>
            {t.rich("bootstrap.factsAbout", {
              link: (chunks) => (
                <Link
                  href={`/agent/memory?id=${agentId}`}
                  className="underline"
                  style={{ color: "var(--color-purple)" }}
                >
                  {chunks}
                </Link>
              ),
            })}
          </p>
        </>
      )}
      {only === "heartbeat" && (
        <BootstrapFileEditor
          title={t("bootstrap.heartbeatTitle")}
          hint={t("bootstrap.heartbeatHint")}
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
  const t = useTranslations("agentSettings");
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
          placeholder={t("bootstrap.empty")}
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
          {saving ? t("actions.saving") : t("actions.save")}
        </button>
        {justSaved && (
          <span
            className="text-xs"
            style={{ color: "var(--color-success-text)" }}
          >
            {t("actions.saved")}
          </span>
        )}
        {dirty && !saving && !justSaved && (
          <span className="text-xs" style={{ color: "var(--color-body)" }}>
            {t("actions.unsaved")}
          </span>
        )}
      </div>
    </div>
  );
}

/** How long an invite made here lasts, in hours. */
const INVITE_HOURS: number[] = [1, 24, 24 * 7, 24 * 30];

/**
 * Who can reach this agent's bots (issue #231): invite codes, the senders
 * let in, those turned away, and whether the owner is told about them.
 */
function BotAccess({ agentId }: { agentId: string }) {
  const t = useTranslations("agentSettings");
  const format = useFormatter();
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
  const when = (at: string) => format.dateTime(new Date(at), { dateStyle: "medium", timeStyle: "short" });
  if (view && view.accounts.length === 0) return null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="bot-access-title">
      <h3 id="bot-access-title" className="display-h3 mb-2">
        {t("botAccess.title")}
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        {t("botAccess.about")}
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
          {t("botAccess.notify")}
        </label>
      )}
      {made && (
        <div className="mb-4 rounded border px-3 py-2 text-sm" role="status">
          <div>
            {t.rich("botAccess.inviteMade", {
              channel: made.channel,
              account: made.account_id,
              value: made.code,
              code: (chunks) => <span className="font-mono text-base tracking-wider">{chunks}</span>,
            })}
          </div>
          {made.link && (
            <div className="wrap-anywhere">
              {t.rich("botAccess.inviteLink", {
                url: made.link,
                link: (chunks) => (
                  <a className="underline" href={made.link} target="_blank" rel="noreferrer">
                    {chunks}
                  </a>
                ),
              })}
            </div>
          )}
          <div className="text-xs" style={muted}>
            {t("botAccess.inviteWorks", { until: when(made.expires_at) })}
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
              {t("botAccess.turnedAway")}
            </h4>
            {account.refused.length === 0 ? (
              <p className="text-sm" style={muted}>
                {t("botAccess.noOne")}
              </p>
            ) : (
              <ul className="flex flex-col gap-2 text-sm">
                {account.refused.map((r) => (
                  <li key={r.sender_id}>
                    {r.group && (
                      <span className="text-xs uppercase">
                        {r.space ? t("botAccess.channel") : t("botAccess.group")}{" "}
                      </span>
                    )}
                    {r.title && <span>{r.title} </span>}
                    <span className="font-mono">{r.sender_id}</span>{" "}
                    <span className="text-xs" style={muted}>
                      {t("botAccess.refusedCount", { count: r.count, last: when(r.last_at) })}
                    </span>
                    {r.space && (
                      <div className="text-xs" style={muted}>
                        {r.space.title
                          ? t.rich("botAccess.inServerWithId", {
                              name: r.space.title,
                              id: r.space.id,
                              code: (chunks) => <span className="font-mono">{chunks}</span>,
                            })
                          : t("botAccess.inServer", { name: r.space.id })}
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
                              ? t("botAccess.groupsOff")
                              : t("botAccess.wholeServerTitle")
                          }
                          onClick={() => {
                            const space = r.space;
                            if (space) void run(() => api.channels.allow(agentId, who(space.id, true)));
                          }}
                        >
                          {t("botAccess.letInServer")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy || (r.group && account.group_policy === "off")}
                        title={r.group && account.group_policy === "off" ? t("botAccess.groupsOff") : undefined}
                        onClick={() => void run(() => api.channels.allow(agentId, who(r.sender_id, r.group)))}
                      >
                        {r.space ? t("botAccess.letInChannel") : t("actions.letIn")}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy}
                        onClick={() => void run(() => api.channels.forget(agentId, who(r.sender_id, r.group)))}
                      >
                        {t("actions.dismiss")}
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
              {t("botAccess.groupsHeading", { policy: account.group_policy })}
            </h4>
            {account.groups.some((g) => g.sees_all === false) && (
              <p className="text-sm" style={muted}>
                {t("botAccess.mentionsAbout")}
              </p>
            )}
            {account.allow_groups.length === 0 && account.groups.length === 0 ? (
              <p className="text-sm" style={muted}>
                {t("actions.noneYet")}
              </p>
            ) : (
              <ul className="flex flex-col gap-1 text-sm">
                {account.allow_groups.map((g) => (
                  <li key={`toml-group-${g}`}>
                    <span className="font-mono">{g}</span>{" "}
                    <span className="text-xs" style={muted}>
                      {t("botAccess.inConfigGroups")}
                    </span>
                  </li>
                ))}
                {account.groups.map((g) => (
                  <li key={`group-${g.group_id}`} className="flex flex-wrap items-center gap-2">
                    {g.space && (
                      <span className="pill pill-stopped" title={t("botAccess.serverTitle")}>
                        {t("botAccess.server")}
                      </span>
                    )}
                    <span className="font-mono">{g.group_id}</span>
                    {g.title && <span>{g.title}</span>}
                    {g.in_space && (
                      <span className="text-xs" style={muted}>
                        {t("botAccess.inServer", { name: g.in_space.title || g.in_space.id })}
                      </span>
                    )}
                    {g.sees_all === false && (
                      <span className="text-xs" style={muted}>
                        {t("botAccess.mentionsNoReach")}
                      </span>
                    )}
                    <span className="text-xs" style={muted}>
                      {g.source === "owner"
                        ? t("botAccess.groupByYou", { since: when(g.since) })
                        : account.group_policy === "open"
                          ? t("botAccess.groupWhileOpen", { since: when(g.since) })
                          : t("botAccess.groupNoLonger", { since: when(g.since) })}
                    </span>
                    <button
                      type="button"
                      className="btn-ghost"
                      disabled={busy}
                      onClick={() => void run(() => api.channels.remove(agentId, who(g.group_id, true)))}
                    >
                      {t("actions.remove")}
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
                {t("botAccess.privateChats")}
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
                        title: t("botAccess.anyoneTitle"),
                        body: t("botAccess.anyoneBody"),
                        action: t("botAccess.anyoneAction"),
                        danger: true,
                      }))
                    )
                      return;
                    void run(() => api.channels.policy(agentId, account, { dm_policy: next }));
                  }}
                >
                  <option value="allowlist">{t("botAccess.thoseLetIn")}</option>
                  <option value="open">{t("botAccess.anyone")}</option>
                </select>
              </label>
              <label className="flex items-center gap-1">
                {t("botAccess.groups")}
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
                        title: t("botAccess.everyGroupTitle"),
                        body: t("botAccess.everyGroupBody"),
                        action: t("botAccess.everyGroupAction"),
                        danger: true,
                      }))
                    )
                      return;
                    void run(() => api.channels.policy(agentId, account, { group_policy: next }));
                  }}
                >
                  <option value="off">{t("actions.off")}</option>
                  <option value="allowlist">{t("botAccess.thoseLetIn")}</option>
                  <option value="open">{t("botAccess.anyGroup")}</option>
                </select>
              </label>
              {!view?.editable && (
                <span className="text-xs" style={muted}>
                  {t("botAccess.setInConfig")}
                </span>
              )}
            </div>
            {account.dm_policy === "open" ? (
              <>
                <p className="text-sm" style={muted}>
                  {t("botAccess.open")}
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
                    aria-label={t("botAccess.inviteLastsLabel")}
                  >
                    {INVITE_HOURS.map((h) => (
                      <option key={h} value={h}>
                        {t("botAccess.inviteLasts", { hours: h })}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy}
                    onClick={() => void invite(account, hours[key] ?? 24)}
                  >
                    {t("botAccess.makeInvite")}
                  </button>
                </div>
                <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
                  <input
                    className="input font-mono"
                    style={{ maxWidth: 220 }}
                    placeholder={t("botAccess.senderPlaceholder")}
                    value={typed[key] ?? ""}
                    onChange={(e) => {
                      const value = e.target.value;
                      setTyped((was) => ({ ...was, [key]: value }));
                    }}
                  />
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy || !(typed[key] ?? "").trim()}
                    onClick={() =>
                      void run(() => api.channels.allow(agentId, who((typed[key] ?? "").trim()))).then((ok) => {
                        if (ok) setTyped((was) => ({ ...was, [key]: "" }));
                      })
                    }
                  >
                    {t("actions.letIn")}
                  </button>
                </div>

                {refusedBlock}

                <h5 className="mt-3 text-xs uppercase" style={muted}>
                  {t("actions.letIn")}
                </h5>
                {account.allow_from.length === 0 && account.allowed.length === 0 ? (
                  <p className="text-sm" style={muted}>
                    {t("botAccess.noOneYet")}
                  </p>
                ) : (
                  <ul className="flex flex-col gap-1 text-sm">
                    {account.allow_from.map((s) => (
                      <li key={`toml-${s}`}>
                        <span className="font-mono">{s}</span>{" "}
                        <span className="text-xs" style={muted}>
                          {t("botAccess.inConfigFrom")}
                        </span>
                      </li>
                    ))}
                    {account.allowed.map((a) => (
                      <li key={a.sender_id} className="flex flex-wrap items-center gap-2">
                        <span className="font-mono">{a.sender_id}</span>
                        <span className="text-xs" style={muted}>
                          {t("botAccess.allowedBy", {
                            who: a.yours ? "yours" : a.connected ? "connected" : "other",
                            how: a.by_code ? "code" : "owner",
                            since: when(a.since),
                          })}
                        </span>
                        {!a.yours && (
                          <button
                            type="button"
                            className="btn-ghost"
                            disabled={busy}
                            onClick={() => void run(() => api.channels.remove(agentId, who(a.sender_id)))}
                          >
                            {t("actions.remove")}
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
                      {t("botAccess.inviteCodes")}
                    </h5>
                    <ul className="flex flex-col gap-1 text-sm">
                      {account.invites.map((i) => (
                        <li key={i.id} className="flex flex-wrap items-center gap-2">
                          <span>{t("botAccess.inviteStatus", { status: i.status })}</span>
                          <span className="text-xs" style={muted}>
                            {t("botAccess.inviteInfo", {
                              made: when(i.created_at),
                              active: i.status === "active" ? "yes" : "no",
                              until: when(i.expires_at),
                              used: i.used_by ? "yes" : "no",
                              usedBy: i.used_by ?? "",
                            })}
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
                              {t("actions.revoke")}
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
  const t = useTranslations("agentSettings");
  const format = useFormatter();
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
        {t("pairing.title")}
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        {t("pairing.about")}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <button type="button" className="btn-ghost" disabled={busy} onClick={() => void connect()}>
        {codes ? t("pairing.makeNewCodes") : t("actions.connect")}
      </button>
      {codes && (
        <ul className="mt-3 grid gap-2 text-sm" aria-label={t("pairing.codes")}>
          {codes.map((c) => (
            <li key={`${c.channel}/${c.account_id}`} className="rounded border px-3 py-2" style={{ borderColor: "var(--color-hairline)" }}>
              <p className="font-mono text-xs" style={muted}>
                {c.channel} / {c.account_id}
              </p>
              {c.link ? (
                <p>
                  {t.rich("pairing.openLink", {
                    url: c.link,
                    link: (chunks) => (
                      <a href={c.link} target="_blank" rel="noreferrer" className="underline">
                        {chunks}
                      </a>
                    ),
                    code: (chunks) => <span className="font-mono">{chunks}</span>,
                  })}
                </p>
              ) : (
                <p>
                  {t.rich("pairing.sendStart", {
                    code: (chunks) => <span className="font-mono">{chunks}</span>,
                  })}
                </p>
              )}
              <p className="font-mono text-base tracking-wider" aria-label={t("pairing.code")}>
                {c.code}
              </p>
              <p className="text-xs" style={muted}>
                {Date.parse(c.expires_at) > now
                  ? t("pairing.worksUntil", { time: format.dateTime(new Date(c.expires_at), { timeStyle: "short" }) })
                  : t("pairing.expired")}
              </p>
            </li>
          ))}
        </ul>
      )}
      {links && links.length > 0 && (
        <div className="mt-4">
          <p className="mb-1 text-sm" style={muted}>
            {t("pairing.connectedTo")}
          </p>
          <ul className="grid gap-1 text-sm" aria-label={t("pairing.connectedAccounts")}>
            {links.map((l) => (
              <li key={`${l.channel}/${l.sender_id}`} className="flex flex-wrap items-center gap-3">
                <span className="font-mono">{l.sender_id}</span>
                <span style={muted}>{l.channel}</span>
                <button type="button" className="text-xs underline" onClick={() => void remove(l)}>
                  {t("actions.disconnect")}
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
  const t = useTranslations("agentSettings");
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
        {t("workspace.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t("workspace.about")}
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
        {t("workspace.toggle")}
      </label>
      {!view.gateway && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          {t("workspace.gatewayOff")}
        </p>
      )}
    </section>
  );
}

/** Whether a model titles the agent's new chats. */
function TitlesEditor({ agentId }: { agentId: string }) {
  const t = useTranslations("agentSettings");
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
        {t("titles.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {view.model
          ? t.rich("titles.aboutModel", {
              model: view.model,
              code: (chunks) => <span className="font-mono">{chunks}</span>,
            })
          : t("titles.aboutOwn")}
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
        {t("titles.toggle")}
      </label>
      {view.locked && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          {t("titles.locked")}
        </p>
      )}
    </section>
  );
}

/**
 * Dreaming (issue #336): how often the agent checks what it saved about you
 * against your own chats, correcting what you said differently since and
 * merging what is saved twice; each setting the gateway's unless set here.
 * Start one now, and read the last report.
 */
/** The dreaming status cannot be read as the agent is not running. */
const NOT_RUNNING = Symbol("not running");

function DreamingEditor({ agentId }: { agentId: string }) {
  const t = useTranslations("agentSettings");
  const format = useFormatter();
  // null: the gateway's.
  const [every, setEvery] = useState<number | null>(null);
  const [savedEvery, setSavedEvery] = useState<number | null>(null);
  const [idle, setIdle] = useState("");
  const [defaults, setDefaults] = useState<DreamingDefaultsView | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [status, setStatus] = useState<DreamingStatus | null>(null);
  // Why the status cannot be read: the gateway's words, or that the agent
  // is not running, said in the dashboard's language when shown.
  const [statusError, setStatusError] = useState<string | typeof NOT_RUNNING | null>(null);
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
    (): Promise<[DreamingStatus | null, string | typeof NOT_RUNNING | null]> =>
      api.memory.dreaming(agentId).then(
        (s): [DreamingStatus | null, null] => [s, null],
        (e: unknown): [null, string | typeof NOT_RUNNING] => [
          null,
          e instanceof ApiError && e.status === 409
            ? NOT_RUNNING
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
        setError(t("dreaming.idleInvalid"));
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
          ? t("dreaming.alreadyUndone", { key: c.key })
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
      if (!s.started) setError(t("dreaming.alreadyRunning"));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  // The listed choices, and the one saved if it is not listed.
  const choices = [...DREAMING_EVERY];
  for (const hours of [every, savedEvery]) {
    if (hours !== null && !choices.includes(hours)) choices.push(hours);
  }
  const off = (every ?? defaults?.every_hours) === 0;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="dreaming-title">
      <h3 id="dreaming-title" className="display-h3 mb-2">
        {t("dreaming.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t("dreaming.about")}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-end gap-4">
        <label className="grid gap-1 text-sm">
          {t("dreaming.howOften")}
          <select
            value={every === null ? "gateway" : String(every)}
            onChange={(e) => setEvery(e.target.value === "gateway" ? null : Number(e.target.value))}
            className="input"
            style={{ maxWidth: 240 }}
            disabled={!loaded}
          >
            <option value="gateway">
              {defaults
                ? t("dreaming.gatewayNamed", { every: t("dreaming.every", { hours: defaults.every_hours }) })
                : t("dreaming.gateway")}
            </option>
            {choices.map((hours) => (
              <option key={hours} value={hours}>
                {t("dreaming.every", { hours })}
              </option>
            ))}
          </select>
        </label>
        <label className="grid gap-1 text-sm">
          {t("dreaming.idleLabel")}
          <input
            type="number"
            min={0}
            max={10080}
            value={idle}
            onChange={(e) => setIdle(e.target.value)}
            placeholder={defaults ? String(defaults.idle_minutes) : t("dreaming.gateway")}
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
          {busy ? t("actions.saving") : t("actions.save")}
        </button>
        <button
          type="button"
          className="btn-ghost"
          disabled={!status || status.running}
          onClick={() => void runNow()}
        >
          {status?.running ? t("dreaming.running") : t("actions.runNow")}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? t("actions.saved") : ""}
        </span>
      </div>
      {statusError && (
        <p className="mt-3 text-xs" style={{ color: "var(--color-body)" }}>
          {statusError === NOT_RUNNING ? t("dreaming.notRunning") : statusError}
        </p>
      )}
      {status && (
        <div className="mt-3 text-sm">
          <p style={{ color: "var(--color-body)" }}>
            {status.last_ran_at
              ? t("dreaming.lastPass", {
                  time: format.dateTime(new Date(status.last_ran_at), { dateStyle: "medium", timeStyle: "short" }),
                })
              : t("dreaming.noPass")}
          </p>
          {!status.running && status.last_changes && status.last_changes.length > 0 && (
            <ul className="mt-2 grid gap-2" aria-label={t("dreaming.changes")}>
              {[...status.last_changes].reverse().map((c) => {
                // The entry it replaced, or added: one change each in a pass.
                const id = c.before ?? c.after ?? `${c.what}:${c.key}`;
                const action = t("dreaming.action", { what: c.what });
                const detail =
                  c.what === "marked_inferred" ? c.was : c.what === "added" ? c.now : `${c.was} → ${c.now}`;
                return (
                  <li key={id} className="break-words text-xs">
                    <span className="font-mono">{c.key}</span>{" "}
                    <span style={{ color: "var(--color-body)" }}>
                      {c.why
                        ? t("dreaming.changeWhy", { action, detail, why: c.why })
                        : t("dreaming.change", { action, detail })}
                    </span>{" "}
                    {c.before || c.what === "added" ? (
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={undone.has(id) || undoing !== null}
                        aria-label={t("dreaming.undoLabel", { action, key: c.key })}
                        onClick={() => void undo(id, c)}
                      >
                        {undone.has(id)
                          ? t("dreaming.undone")
                          : undoing === id
                            ? t("dreaming.undoing")
                            : t("dreaming.undo")}
                      </button>
                    ) : (
                      <span style={{ color: "var(--color-body)" }}>{t("dreaming.saveAgain")}</span>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          {(status.proposals?.length ?? 0) > 0 && (
            <div className="mt-4 grid gap-3" aria-label={t("dreaming.proposals")}>
              <p className="font-medium" style={{ color: "var(--color-heading)" }}>
                {t("dreaming.proposalsHeading")}
              </p>
              <p className="text-xs" style={{ color: "var(--color-body)" }}>
                {t("dreaming.proposalsAbout")}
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
                    {t.rich("dreaming.youSaid", { said: p.said, q: (chunks) => <q>{chunks}</q> })}
                  </p>
                  {p.file === "SOUL.md" && (
                    <p style={{ color: "var(--color-attention-text)" }}>{t("dreaming.soulWarning")}</p>
                  )}
                  {p.file === "HEARTBEAT.md" && !p.old && (
                    <p style={{ color: "var(--color-attention-text)" }}>{t("dreaming.heartbeatStarts")}</p>
                  )}
                  <div className="grid gap-2 sm:grid-cols-2">
                    <div className="min-w-0">
                      <p className="mb-1" style={{ color: "var(--color-label)" }}>
                        {t("dreaming.now")}
                      </p>
                      <pre
                        className="whitespace-pre-wrap break-words rounded p-2"
                        style={{ background: "rgba(234, 34, 97, 0.05)" }}
                      >
                        {p.old || t("dreaming.addedAtEnd")}
                      </pre>
                    </div>
                    <div className="min-w-0">
                      <p className="mb-1" style={{ color: "var(--color-label)" }}>
                        {t("dreaming.proposed")}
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
                      {deciding === p.id ? t("dreaming.applying") : t("dreaming.approve")}
                    </button>
                    <button
                      type="button"
                      className="btn-quiet"
                      disabled={deciding !== null || status.running}
                      onClick={() => void decide(p, false)}
                    >
                      {t("dreaming.decline")}
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
          {status.last_report && (
            <details className="mt-2">
              <summary className="cursor-pointer">{t("dreaming.lastReport")}</summary>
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
  const t = useTranslations("agentSettings");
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
        {t("access.title")}
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        {t("access.about")}
      </p>
      <div className="mb-4 text-sm">
        <div className="mb-1">{t("access.allowEvery")}</div>
        <div className="flex flex-wrap items-start gap-2">
          <select
            className="input"
            style={{ maxWidth: 200 }}
            value={everyTool}
            onChange={(e) => setEveryTool(e.target.value)}
            aria-label={t("access.toolLabel")}
          >
            {READING_TOOLS.map((tool) => (
              <option key={tool} value={tool}>
                {tool}
              </option>
            ))}
          </select>
          <input
            className="input"
            style={{ flex: "1 1 220px" }}
            maxLength={1000}
            placeholder={t("access.rulePlaceholder")}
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
            {t("access.allowEverywhere")}
          </button>
        </div>
        {allowedEverywhere && (
          <div className="mt-1 text-xs" style={muted}>
            {t("access.alreadyEverywhere")}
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
          {t("actions.noneYet")}
        </p>
      ) : (
        <ul className="flex flex-col gap-3">
          {allowed.map((a) => {
            const key = accessKey(a);
            return (
              <li key={key} className="text-sm">
                <div className="font-mono wrap-anywhere">
                  {a.scope === EVERY_CONVERSATION
                    ? t("access.everyConversation")
                    : a.channel
                      ? `${a.channel} · ${a.account} · ${a.sender}`
                      : a.scope}
                </div>
                <div className="text-xs wrap-anywhere" style={muted}>
                  {a.input
                    ? t.rich("access.onlyWith", {
                        tool: a.tool,
                        input: a.input,
                        code: (chunks) => <span className="font-mono">{chunks}</span>,
                      })
                    : t.rich("access.results", {
                        tool: a.tool,
                        code: (chunks) => <span className="font-mono">{chunks}</span>,
                      })}
                </div>
                <textarea
                  className="input mt-1 w-full"
                  rows={2}
                  maxLength={1000}
                  placeholder={t("access.ruleHerePlaceholder")}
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
                    {t("access.saveRule")}
                  </button>
                  <button type="button" className="btn-ghost" disabled={saving} onClick={() => void save(a, null)}>
                    {t("actions.revoke")}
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
  const t = useTranslations("agentSettings");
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
      label: t("capabilities.subagentsLabel"),
      about: t("capabilities.subagentsAbout"),
      locked: t("capabilities.subagentsLocked"),
    },
    {
      key: "agent_queries",
      label: t("capabilities.queriesLabel"),
      about: t("capabilities.queriesAbout"),
      locked: t("capabilities.queriesLocked"),
    },
  ];
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="capabilities-title">
      <h3 id="capabilities-title" className="display-h3 mb-2">
        {t("capabilities.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t("capabilities.nextStart")}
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
  const t = useTranslations("agentSettings");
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
        .map((name) => name.trim())
        .filter((name) => name.length > 0);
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
        {t("approvals.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t.rich("approvals.about", {
          code: (chunks) => <code className="font-mono">{chunks}</code>,
        })}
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
        aria-label={t("approvals.label")}
      />
      {view.inherited.length > 0 && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          {t.rich("approvals.fromRole", {
            tools: view.inherited.join(", "),
            code: (chunks) => <span className="font-mono">{chunks}</span>,
          })}
        </p>
      )}
      <div className="mt-2">
        <button
          type="button"
          className="btn-ghost"
          disabled={saving || text === view.tools.join("\n")}
          onClick={save}
        >
          {t("actions.save")}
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
  const t = useTranslations("agentSettings");
  const format = useFormatter();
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
        {t("schedule.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t("schedule.about")}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {jobs.length === 0 ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("schedule.none")}
        </p>
      ) : (
        <ul className="grid gap-3 text-sm">
          {jobs.map((job) => (
            <li key={job.id} className="flex flex-wrap items-start justify-between gap-2">
              <div className="min-w-0">
                <strong>{job.name}</strong>{" "}
                <span style={{ color: "var(--color-body)" }}>{job.summary}</span>
                <div className="text-xs" style={{ color: "var(--color-body)" }}>
                  {t("schedule.status", {
                    state: job.enabled
                      ? "next"
                      : job.summary.startsWith("once") && new Date(job.next_run_at) <= new Date()
                        ? "done"
                        : "paused",
                    time: format.dateTime(new Date(job.next_run_at), { dateStyle: "medium", timeStyle: "short" }),
                    last: job.last_run ? (job.last_run.error ? "failed" : "ran") : "none",
                    error: job.last_run?.error ?? "",
                    lastTime: job.last_run
                      ? format.dateTime(new Date(job.last_run.started_at), { dateStyle: "medium", timeStyle: "short" })
                      : "",
                  })}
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
                  title={t("schedule.runNowTitle")}
                  onClick={() => act(() => api.cron.runNow(agentId, job.id))}
                >
                  {t("actions.runNow")}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  onClick={() => act(() => api.cron.setEnabled(agentId, job.id, !job.enabled))}
                >
                  {job.enabled ? t("schedule.pause") : t("schedule.resume")}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={busy}
                  onClick={() => act(() => api.cron.remove(agentId, job.id))}
                >
                  {t("actions.delete")}
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** An agent's webhooks (issue #236): addresses outside systems call. */
function Webhooks({ agentId }: { agentId: string }) {
  const t = useTranslations("agentSettings");
  const format = useFormatter();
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
  // Where a webhook's results go, as its select names them.
  const options: [string, string][] = [
    ["web", t("webhooks.deliverWeb")],
    ["last", t("webhooks.deliverLast")],
    ...channels.map((c): [string, string] => [c, t("webhooks.deliverChannel", { channel: c })]),
  ];
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  if (!hooks) return error ? <p className="mt-10 text-sm" role="alert">{error}</p> : null;
  return (
    <section className="mt-10 card px-4 py-4" aria-labelledby="webhooks-title">
      <h3 id="webhooks-title" className="display-h3 mb-2">
        {t("webhooks.title")}
      </h3>
      <p className="mb-3 text-sm" style={muted}>
        {t.rich("webhooks.about", {
          code: (chunks) => <span className="font-mono">{chunks}</span>,
        })}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {made && (
        <div className="mb-4 rounded border px-3 py-2 text-sm" role="status">
          <div>
            {t.rich("webhooks.made", {
              name: made.name,
              path: made.path,
              code: (chunks) => <span className="font-mono">{chunks}</span>,
              call: (chunks) => <span className="font-mono wrap-anywhere">{chunks}</span>,
            })}
          </div>
          <div>
            {t.rich("webhooks.secret", {
              secret: made.secret ?? "",
              code: (chunks) => <span className="font-mono wrap-anywhere">{chunks}</span>,
            })}
          </div>
          <div className="text-xs" style={muted}>
            {t("webhooks.example")}{" "}
            {/* eslint-disable no-restricted-syntax -- a command, as it is typed */}
            <span className="font-mono wrap-anywhere">
              curl -X POST -H &quot;Authorization: Bearer {made.secret}&quot; --data &quot;hello&quot; http://
              {"<listen>"}
              {made.path}
            </span>
            {/* eslint-enable no-restricted-syntax */}
          </div>
        </div>
      )}
      <div className="mb-4 flex flex-col gap-2 text-sm">
        <div className="flex flex-wrap items-center gap-2">
          <input
            className="input"
            style={{ maxWidth: 200 }}
            placeholder={t("webhooks.namePlaceholder")}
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
          placeholder={t("webhooks.instructionsPlaceholder")}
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
            {t("webhooks.make")}
          </button>
        </div>
      </div>
      {hooks.length === 0 ? (
        <p className="text-sm" style={muted}>
          {t("actions.noneYet")}
        </p>
      ) : (
        <ul className="flex flex-col gap-3 text-sm">
          {hooks.map((hook) => (
            <li key={hook.id}>
              <div>
                <span className="font-mono">{hook.name}</span>{" "}
                {/* eslint-disable-next-line no-restricted-syntax -- a command, as it is typed */}
                <span className="text-xs" style={muted}>
                  POST {hook.path} ·{" "}
                  {hook.last_called_at
                    ? t("webhooks.called", {
                        count: hook.calls,
                        last: format.dateTime(new Date(hook.last_called_at), {
                          dateStyle: "medium",
                          timeStyle: "short",
                        }),
                      })
                    : t("webhooks.notCalled")}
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
                  aria-label={t("webhooks.deliverLabel")}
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
                        title: t("webhooks.deleteTitle"),
                        body: t("webhooks.deleteBody", { name: hook.name }),
                        action: t("actions.delete"),
                        danger: true,
                      })
                    ) {
                      void act(() => api.webhooks.remove(agentId, hook.id)).then((ok) => {
                        if (ok && made?.id === hook.id) setMade(null);
                      });
                    }
                  }}
                >
                  {t("actions.delete")}
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {origin && (
        <p className="mt-3 text-xs" style={muted}>
          {t("webhooks.pathNote", { origin })}
        </p>
      )}
    </section>
  );
}

/** The caller's time zone, which all their agents tell the time in. */
function TimezoneEditor() {
  const t = useTranslations("agentSettings");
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
        {t("timezone.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {view.chosen ? t("timezone.about") : t("timezone.aboutNotSet", { zone: view.host })}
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
          aria-label={t("timezone.label")}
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
          {t("actions.save")}
        </button>
        {browser && browser !== view.timezone && (
          <button
            type="button"
            className="btn-ghost"
            disabled={saving}
            onClick={() => save(browser)}
          >
            {t("timezone.useBrowser", { zone: browser })}
          </button>
        )}
        {view.chosen && (
          <button
            type="button"
            className="btn-ghost"
            disabled={saving}
            onClick={() => save(null)}
          >
            {t("timezone.useGateway")}
          </button>
        )}
      </div>
    </section>
  );
}

// Web search and network egress, two switches in the agent's policy.
function WebAccessEditor({ agentId }: { agentId: string }) {
  const t = useTranslations("agentSettings");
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
        {t("web.title")}
      </h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t("web.nextStart")}
        <span className="ml-2" style={{ color: "var(--color-success-text)" }} role="status">
          {justSaved ? t("actions.saved") : ""}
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
        !error && <p style={{ color: "var(--color-body)" }}>{t("loading")}</p>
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
              {t.rich("web.search", { b: (chunks) => <strong>{chunks}</strong> })}
              {view.search_backend
                ? t("web.searchBackend", { backend: view.search_backend })
                : t.rich("web.noBackend", {
                    link: (chunks) => (
                      <Link href="/credentials" className="underline" style={{ color: "var(--color-stripe-purple)" }}>
                        {chunks}
                      </Link>
                    ),
                  })}
              {!view.search_permitted && t("web.roleDenies")}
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
              {t.rich("web.fetch", { b: (chunks) => <strong>{chunks}</strong> })}
              {!view.fetch_permitted && t("web.roleDenies")}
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
              {t.rich("web.transcribe", { b: (chunks) => <strong>{chunks}</strong> })}
              {!view.transcription && t("web.noTranscription")}
              {!view.transcribe_permitted && t("web.roleDenies")}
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
              {t.rich("web.video", { b: (chunks) => <strong>{chunks}</strong> })}
              {!view.video && t("web.noVideo")}
              {!view.watch_video_permitted && t("web.roleDenies")}
            </span>
          </label>
          <label className="grid gap-1 text-sm">
            <span>
              {t.rich("web.egress", { b: (chunks) => <strong>{chunks}</strong> })}
              {!view.egress_permitted && t("web.roleDenies")}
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
              <option value="off">{t("actions.off")}</option>
              <option value="allowlist">{t("web.egressAllowlist")}</option>
              <option value="all">{t("web.egressAll")}</option>
            </select>
          </label>
          <DomainLists
            key={`${view.allowed_domains.join(",")}|${view.blocked_domains.join(",")}`}
            title={t("web.thisAgent")}
            allowed={view.allowed_domains}
            blocked={view.blocked_domains}
            inheritedAllowed={view.inherited_allowed_domains}
            inheritedBlocked={view.inherited_blocked_domains}
            inheritedLabel={t("web.fromAll")}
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
  const t = useTranslations("agentSettings");
  const [allowedText, setAllowedText] = useState(allowed.join("\n"));
  const [blockedText, setBlockedText] = useState(blocked.join("\n"));
  const changed =
    parseDomains(allowedText).join("\n") !== allowed.join("\n") ||
    parseDomains(blockedText).join("\n") !== blocked.join("\n");
  const inherited = (list: string[]) =>
    list.length > 0 && (
      <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
        {t.rich("domains.also", {
          from: inheritedLabel,
          list: list.join(", "),
          code: (chunks) => <span className="font-mono">{chunks}</span>,
        })}
      </p>
    );
  return (
    <fieldset className="grid gap-2 text-sm">
      <legend className="mb-1">
        {t.rich("domains.legend", { title, b: (chunks) => <strong>{chunks}</strong> })}
      </legend>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="grid gap-1">
          <span>{t("domains.allowed")}</span>
          <textarea
            className="input font-mono text-xs"
            rows={4}
            value={allowedText}
            disabled={saving}
            onChange={(e) => setAllowedText(e.target.value)}
            // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
            placeholder="docs.example.com"
          />
          {inherited(inheritedAllowed)}
        </label>
        <label className="grid gap-1">
          <span>{t("domains.blocked")}</span>
          <textarea
            className="input font-mono text-xs"
            rows={4}
            value={blockedText}
            disabled={saving}
            onChange={(e) => setBlockedText(e.target.value)}
            // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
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
          {t("domains.save")}
        </button>
      </div>
    </fieldset>
  );
}

/** The caller's own domain lists, added to every agent they own. */
function MyDomainsEditor({ onSaved }: { onSaved: () => void }) {
  const t = useTranslations("agentSettings");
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
        title={t("web.allAgents")}
        allowed={view.allowed_domains}
        blocked={view.blocked_domains}
        inheritedAllowed={view.admin_allowed_domains}
        inheritedBlocked={view.admin_blocked_domains}
        inheritedLabel={t("web.fromRole")}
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
  const t = useTranslations("agentSettings");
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
      ? t("mcp.connected", { server: backServer })
      : null;
  const shownError =
    error ?? (backServer && backFailed ? t("mcp.connectFailed", { server: backServer, error: backFailed }) : null);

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
      setError(t("mcp.nameRequired"));
      return;
    }
    if (trimmed !== editing && view.servers[trimmed]) {
      setError(t("mcp.nameExists", { name: trimmed }));
      return;
    }
    const kept = editing ? view.servers[editing] : undefined;
    let cfg: McpServerConfig;
    if (kind === "stdio") {
      if (!draftBinary) {
        setError(t("mcp.pickBinary"));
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
        setError(t("mcp.badUrl"));
        return;
      }
      const headers = parseHeaders(draftHeaders, t);
      if (typeof headers === "string") {
        setError(headers);
        return;
      }
      let auth: McpAuth = { type: "none" };
      if (draftAuth === "bearer") {
        if (!draftToken.trim()) {
          setError(t("mcp.bearerRequired", { ref: "secret:<name>" }));
          return;
        }
        auth = { type: "bearer", token: draftToken.trim() };
      } else if (draftAuth === "oauth") {
        if (!url.startsWith("https://")) {
          setError(t("mcp.oauthHttps"));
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
        setError(t("mcp.authNotHttps"));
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
        title: t("mcp.disconnectTitle", { name }),
        body: t("mcp.disconnectBody"),
        action: t("actions.disconnect"),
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
    ...Object.entries(parseHeadersLoose(draftHeaders, t))
      .filter(([, v]) => looksLikeSecret(v))
      .map(([k]) => t("mcp.literalHeader", { name: k })),
    ...(draftAuth === "bearer" && looksLikeSecret(draftToken) ? [t("mcp.literalBearer")] : []),
    ...(draftAuth === "oauth" && looksLikeSecret(draftClientSecret) ? [t("mcp.literalClientSecret")] : []),
  ];
  const plainHttp =
    draftUrl.trim().startsWith("http://") && (draftAuth !== "none" || draftHeaders.trim() !== "");

  return (
    <section className="mt-10 card px-4 py-4">
      <h3 className="display-h3 mb-2">{t("mcp.title")}</h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t.rich("mcp.about", {
          pattern: "mcp__<server>__<tool>",
          code: (chunks) => <code className="font-mono">{chunks}</code>,
        })}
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
        <p style={{ color: "var(--color-body)" }}>{t("loading")}</p>
      ) : (
        <>
          <label className="mb-4 flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={view.can_use_mcp}
              disabled={saving}
              onChange={(e) => setEnabled(e.target.checked)}
            />
            <span>{t.rich("mcp.gate", { b: (chunks) => <strong>{chunks}</strong> })}</span>
          </label>

          {serverEntries.length === 0 ? (
            <p
              className="mb-4 text-sm"
              style={{ color: "var(--color-body)" }}
            >
              {view.available_binaries.length === 0
                ? t("mcp.noServers")
                : t("mcp.noServersBinaries", { count: view.available_binaries.length })}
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
              {editing ? t("mcp.editing", { name: editing }) : t("mcp.add")}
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
                label={t("mcp.nameLabel")}
                hint={t("mcp.nameHint", { pattern: "mcp__<name>__<tool>" })}
              >
                <input
                  type="text"
                  value={draftName}
                  onChange={(e) => setDraftName(e.target.value)}
                  className="input font-mono"
                  placeholder={t("mcp.namePlaceholder")}
                />
              </Field>
              <Field
                label={t("mcp.kindLabel")}
                hint={t("mcp.kindHint")}
              >
                <select
                  value={kind}
                  onChange={(e) => setKind(e.target.value as "stdio" | "remote")}
                  className="input"
                >
                  <option value="stdio">{t("mcp.kindStdio")}</option>
                  <option value="remote" disabled={!view.remote.allowed}>
                    {view.remote.allowed ? t("mcp.kindRemote") : t("mcp.kindRemoteRefused")}
                  </option>
                </select>
              </Field>
              {kind === "stdio" ? (
                <>
                  <Field
                    label={t("mcp.binaryLabel")}
                    hint={
                      view.available_binaries.length === 0
                        ? t("mcp.binaryNone", { path: "/usr/share/havn/mcp-servers/<name>" })
                        : t("mcp.binaryHint")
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
                    hint={t("mcp.argsHint")}
                  >
                    <input
                      type="text"
                      value={draftArgs}
                      onChange={(e) => setDraftArgs(e.target.value)}
                      className="input font-mono"
                      // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                      placeholder="--root /workspace/data"
                    />
                  </Field>
                  <Field
                    label="extra_paths_rw"
                    hint={t("mcp.rwHint")}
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
                    hint={t("mcp.roHint")}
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
                        ? t("mcp.urlHintHosts", { hosts: view.remote.hosts.join(", ") })
                        : t("mcp.urlHint")
                    }
                  >
                    <input
                      type="url"
                      value={draftUrl}
                      onChange={(e) => setDraftUrl(e.target.value)}
                      className="input font-mono"
                      // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                      placeholder="https://mcp.example.com/mcp"
                    />
                  </Field>
                  <Field
                    label={t("mcp.transportLabel")}
                    hint={t("mcp.transportHint")}
                  >
                    <select
                      value={draftTransport}
                      onChange={(e) => setDraftTransport(e.target.value as McpTransport)}
                      className="input"
                    >
                      <option value="auto">{t("mcp.transportAuto")}</option>
                      {/* eslint-disable-next-line no-restricted-syntax -- a name, the same in every language */}
                      <option value="streamable_http">Streamable HTTP</option>
                      {/* eslint-disable-next-line no-restricted-syntax -- a name, the same in every language */}
                      <option value="sse">HTTP+SSE</option>
                    </select>
                  </Field>
                  <Field
                    label={t("mcp.headersLabel")}
                    hint={t("mcp.headersHint", { ref: "secret:<name>" })}
                  >
                    <textarea
                      value={draftHeaders}
                      onChange={(e) => setDraftHeaders(e.target.value)}
                      className="input font-mono"
                      rows={2}
                      style={{ minHeight: 50, fontSize: 12 }}
                      // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                      placeholder="X-Api-Key: secret:example"
                    />
                  </Field>
                  <Field
                    label={t("mcp.authLabel")}
                    hint={t("mcp.authHint")}
                  >
                    <select
                      value={draftAuth}
                      onChange={(e) => setDraftAuth(e.target.value as McpAuth["type"])}
                      className="input"
                    >
                      <option value="none">{t("mcp.authNone")}</option>
                      <option value="bearer">{t("mcp.authBearer")}</option>
                      {/* eslint-disable-next-line no-restricted-syntax -- a name, the same in every language */}
                      <option value="oauth">OAuth</option>
                    </select>
                  </Field>
                  {draftAuth === "bearer" && (
                    <Field
                      label={t("mcp.tokenLabel")}
                      hint={t("mcp.tokenHint", { header: "Authorization: Bearer <token>", ref: "secret:<name>" })}
                    >
                      <input
                        type="text"
                        value={draftToken}
                        onChange={(e) => setDraftToken(e.target.value)}
                        className="input font-mono"
                        // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                        placeholder="secret:linear"
                        autoComplete="off"
                      />
                    </Field>
                  )}
                  {draftAuth === "oauth" && (
                    <>
                      <Field
                        label={t("mcp.clientIdLabel")}
                        hint={t("mcp.clientIdHint")}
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
                        label={t("mcp.clientSecretLabel")}
                        hint={t("mcp.clientSecretHint", { ref: "secret:<name>" })}
                      >
                        <input
                          type="text"
                          value={draftClientSecret}
                          onChange={(e) => setDraftClientSecret(e.target.value)}
                          className="input font-mono"
                          // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                          placeholder="secret:example-client"
                          autoComplete="off"
                        />
                      </Field>
                      <Field
                        label={t("mcp.scopesLabel")}
                        hint={t("mcp.scopesHint")}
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
                      {t("mcp.literalWarning", { fields: literal.join(", "), ref: "secret:<name>" })}
                    </p>
                  )}
                  {plainHttp && (
                    <p className="text-xs" style={{ color: "var(--color-ruby)" }}>
                      {t("mcp.plainHttp")}
                    </p>
                  )}
                </>
              )}
              <Field
                label="timeout_seconds"
                hint={t("mcp.timeoutHint")}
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
                  {saving ? t("actions.saving") : editing ? t("mcp.saveServer") : t("mcp.addServer")}
                </button>
                {editing && (
                  <button type="button" className="text-xs" onClick={resetForm}>
                    {t("actions.cancel")}
                  </button>
                )}
                {justSaved && (
                  <span
                    className="ml-2 text-xs"
                    style={{ color: "var(--color-success-text)" }}
                  >
                    {t("actions.saved")}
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
  const t = useTranslations("agentSettings");
  const format = useFormatter();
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
        <span style={muted}>{cfg.url ? t("mcpServer.remote") : "stdio"}</span>
        <label className="flex items-center gap-1" style={muted}>
          <input
            type="checkbox"
            checked={cfg.enabled}
            disabled={saving}
            onChange={onToggle}
          />
          {t("mcpServer.enabled")}
        </label>
        <button type="button" onClick={onEdit} disabled={saving} className="text-xs" style={link}>
          {t("actions.edit")}
        </button>
        <button
          type="button"
          onClick={onRemove}
          disabled={saving}
          className="text-xs"
          style={{ ...link, color: "var(--color-ruby)" }}
        >
          {t("actions.remove")}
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
              : t("mcp.transportAuto")}
          {" · "}
          {cfg.auth?.type === "bearer"
            ? t("mcp.authBearer")
            : cfg.auth?.type === "oauth"
              ? "OAuth"
              : t("mcpServer.noAuth")}
          {Object.keys(cfg.headers ?? {}).length > 0 &&
            ` · ${t("mcpServer.headers", { names: Object.keys(cfg.headers ?? {}).join(", ") })}`}
        </div>
      ) : (
        <div style={muted}>
          <code className="font-mono">{cfg.binary}</code>
          {cfg.args.length > 0 && ` ${cfg.args.join(" ")}`}
          {(cfg.extra_paths_rw.length > 0 || cfg.extra_paths_ro.length > 0) &&
            ` · ${t("mcpServer.paths", { rw: cfg.extra_paths_rw.length, ro: cfg.extra_paths_ro.length })}`}
        </div>
      )}
      {view.refused[name] && <div style={bad}>{t("mcpServer.refused", { reason: view.refused[name] })}</div>}
      {host && reach === "none" && <div style={bad}>{t("mcpServer.noNetwork", { host })}</div>}
      {host && reach === "blocked" && <div style={bad}>{t("mcpServer.blocked", { host })}</div>}
      {host && reach === "ask" && (
        <div style={muted}>
          {t("mcpServer.ask", { host })}{" "}
          <button
            type="button"
            className="text-xs underline"
            style={link}
            onClick={() => onAllow(host)}
          >
            {t("mcpServer.allow", { host })}
          </button>
        </div>
      )}
      {cfg.auth?.type === "oauth" && (
        <div className="flex flex-wrap items-center gap-2" style={muted}>
          {oauthCurrent ? (
            <>
              <span style={{ color: "var(--color-success-text)" }}>{t("mcpServer.oauthConnected")}</span>
              {oauth.expires_at && (
                <span>
                  {t("mcpServer.refreshed", {
                    time: format.dateTime(new Date(oauth.expires_at), { dateStyle: "medium", timeStyle: "short" }),
                  })}
                </span>
              )}
              <button type="button" className="text-xs underline" style={link} onClick={onDisconnect}>
                {t("actions.disconnect")}
              </button>
            </>
          ) : (
            <>
              <span>
                {oauth?.error
                  ? t("mcpServer.oauthError", { error: oauth.error })
                  : oauth
                    ? t("mcpServer.oauthOtherUrl")
                    : t("mcpServer.oauthNot")}
              </span>
              <button
                type="button"
                className="text-xs underline"
                style={link}
                onClick={onConnect}
                disabled={saving || Boolean(view.refused[name])}
              >
                {t("actions.connect")}
              </button>
              {oauth && (
                <button type="button" className="text-xs underline" style={link} onClick={onDisconnect}>
                  {t("mcpServer.forget")}
                </button>
              )}
            </>
          )}
        </div>
      )}
      {cfg.enabled && view.can_use_mcp && (
        <div style={status?.error ? bad : muted}>
          {!view.status
            ? t("mcpServer.agentStopped")
            : !status
              ? t("mcpServer.notRunning")
              : status.connected
                ? t("mcpServer.up", {
                    count: status.tools?.length ?? 0,
                    listed: status.tools?.length ? "yes" : "no",
                    tools: status.tools?.join(", ") ?? "",
                    failed: status.error ? "yes" : "no",
                    error: status.error ?? "",
                  })
                : t("mcpServer.didNotStart", { error: status.error ?? t("mcpServer.unknown") })}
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
function parseHeaders(text: string, t: Words): Record<string, string> | string {
  const headers: Record<string, string> = {};
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line) continue;
    const at = line.indexOf(":");
    if (at <= 0) return t("secrets.headerBad", { line });
    headers[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  return headers;
}

/** The headers of lines that parse, for the warning while typing. */
function parseHeadersLoose(text: string, t: Words): Record<string, string> {
  const parsed = parseHeaders(text, t);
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
function parseEnv(text: string, t: Words): Record<string, string> | string {
  const env: Record<string, string> = {};
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line) continue;
    const at = line.indexOf("=");
    if (at <= 0) return t("secrets.envBad", { line });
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
  const t = useTranslations("agentSettings");
  const format = useFormatter();
  const when = (at: string) => format.dateTime(new Date(at), { dateStyle: "medium", timeStyle: "short" });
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
  const shellEnv = parseEnv(envDraft, t);
  const valueInput = (key: string, label: string) => (
    <input
      type="password"
      className="input"
      style={{ maxWidth: 320 }}
      autoComplete="new-password"
      spellCheck={false}
      placeholder={t("secrets.value")}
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
          {t("secrets.title")}
        </h3>
        <p className="mb-2 text-sm" style={muted}>
          {t.rich("secrets.about", {
            ref: "secret:<name>",
            shown: "[secret:<name>]",
            min: view.min_redacted_chars,
            code: (chunks) => <span className="font-mono">{chunks}</span>,
          })}
          {protection.on
            ? t("secrets.protectedAbout", {
                name: "<name>",
                pattern: "<pattern>",
                braces: "{}",
                example: "/bot{}/",
              })
            : t("secrets.unprotectedAbout")}
        </p>
        <label className="mb-1 inline-flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={protection.on}
            disabled={busy || protection.for_every_agent}
            onChange={(e) => void protect(e.target.checked)}
          />
          {t("secrets.protect")}
        </label>
        {protection.for_every_agent && (
          <p className="mb-2 text-xs" style={muted}>
            {t("secrets.everyAgent")}
          </p>
        )}
        {pending && (
          <p className="mb-2 text-xs" style={{ color: "var(--color-ruby)" }}>
            {t("secrets.pending", { state: protection.running ? "on" : "off" })}
          </p>
        )}
        {protection.on && !protection.available && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            {t("secrets.noProxy")}
          </p>
        )}
        {protection.on && (
          <p className="mb-2 text-xs" style={muted}>
            {t("secrets.protectedNetwork")}
          </p>
        )}
        {!view.encrypts && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            {t("secrets.noKey")}
          </p>
        )}
        {view.refused_mcp_servers.length > 0 && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            {t.rich("secrets.refusedMcp", {
              servers: view.refused_mcp_servers.join(", "),
              code: (chunks) => <span className="font-mono">{chunks}</span>,
            })}
          </p>
        )}
        {error && (
          <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
            {error}
          </p>
        )}
        {requested.length > 0 && (
          <div className="mb-4">
            <h4 className="mb-1 text-sm font-semibold">{t("secrets.askedHeading")}</h4>
            <p className="mb-2 text-xs" style={muted}>
              {t("secrets.askedAbout")}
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
                        {t("secrets.asked", { at: asked ? when(asked.at) : "", again: asked?.again ?? 0 })}
                      </span>
                    </div>
                    {asked && (
                      <div
                        className="text-xs"
                        style={asked.by_owner ? muted : { color: "var(--color-ruby)" }}
                      >
                        {asked.by_owner
                          ? asked.asked_in
                            ? asked.asked_in === "web chat"
                              ? t("secrets.answeringYouWeb")
                              : t("secrets.answeringYouIn", { place: asked.asked_in })
                            : t("secrets.answeringYou")
                          : asked.asked_by || asked.asked_in
                            ? asked.asked_in
                              ? t("secrets.answeringOtherIn", {
                                  who: asked.asked_by ?? t("secrets.unknown"),
                                  place: asked.asked_in,
                                })
                              : t("secrets.answeringOther", { who: asked.asked_by ?? t("secrets.unknown") })
                            : t("secrets.notInChat")}
                      </div>
                    )}
                    {asked && (
                      <div className="text-xs wrap-anywhere">{t("secrets.reason", { reason: asked.reason })}</div>
                    )}
                    <div className="mt-1 flex flex-wrap items-center gap-2">
                      {valueInput(secret.name, t("secrets.valueOf", { name: secret.name }))}
                      {env !== undefined && (
                        <label className="inline-flex items-center gap-1 text-xs">
                          <input
                            type="checkbox"
                            checked={give}
                            disabled={busy}
                            onChange={(e) => setAsVariable((all) => ({ ...all, [secret.name]: e.target.checked }))}
                          />
                          {t.rich("secrets.asVariable", {
                            env,
                            code: (chunks) => <span className="font-mono">{chunks}</span>,
                          })}
                        </label>
                      )}
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy || !view.encrypts || !(values[secret.name] ?? "").trim()}
                        onClick={() => void set(secret.name, secret.name, give ? env : undefined)}
                      >
                        {t("actions.set")}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        disabled={busy}
                        onClick={() => void act(() => api.secrets.remove(agentId, secret.name))}
                      >
                        {t("actions.dismiss")}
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
            {t("secrets.none")}
          </p>
        ) : (
          <ul className="mb-4 flex flex-col gap-3 text-sm">
            {kept.map((secret) => (
              <li key={secret.name}>
                <div>
                  <span className="font-mono">{secret.name}</span>{" "}
                  <span className="text-xs" style={muted}>
                    {secret.variables.length > 0
                      ? t("secrets.setWithVariables", {
                          at: when(secret.updated_at),
                          variables: secret.variables.map((v) => `$${v}`).join(", "),
                        })
                      : t("secrets.setNoVariable", { at: when(secret.updated_at) })}
                  </span>
                </div>
                {(protection.on || protection.running === true) && (
                  <div className="mt-1 flex flex-wrap items-center gap-2">
                    <input
                      className="input font-mono text-xs"
                      style={{ maxWidth: 320 }}
                      spellCheck={false}
                      placeholder={t("secrets.hostsPlaceholder")}
                      aria-label={t("secrets.hostsLabel", { name: secret.name })}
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
                      {t("secrets.saveHosts")}
                    </button>
                    {secret.hosts.length === 0 && (
                      <span className="text-xs" style={{ color: "var(--color-ruby)" }}>
                        {t("secrets.noHost")}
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
                      placeholder={t("secrets.placesPlaceholder")}
                      aria-label={t("secrets.placesLabel", { name: secret.name })}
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
                      {t("secrets.savePlaces")}
                    </button>
                  </div>
                )}
                <div className="mt-1 flex flex-wrap items-center gap-2">
                  {valueInput(secret.name, t("secrets.newValueOf", { name: secret.name }))}
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy || !view.encrypts || !(values[secret.name] ?? "").trim()}
                    onClick={() => void set(secret.name, secret.name)}
                  >
                    {t("actions.replace")}
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={busy}
                    onClick={async () => {
                      if (
                        await confirmed({
                          title: t("secrets.removeTitle", { name: secret.name }),
                          body: t("secrets.removeBody"),
                          action: t("actions.remove"),
                          danger: true,
                        })
                      ) {
                        void act(() => api.secrets.remove(agentId, secret.name));
                      }
                    }}
                  >
                    {t("actions.remove")}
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
            placeholder={t("secrets.namePlaceholder")}
            aria-label={t("secrets.nameLabel")}
            value={name}
            disabled={busy || !view.encrypts}
            onChange={(e) => setName(e.target.value)}
          />
          {valueInput("", t("secrets.newValue"))}
          <input
            className="input font-mono"
            style={{ maxWidth: 260 }}
            placeholder={t("secrets.variablePlaceholder")}
            aria-label={t("secrets.variableLabel")}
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
            {t("actions.set")}
          </button>
        </div>
        <p className="mt-1 text-xs" style={muted}>
          {t.rich("secrets.nameRules", { code: (chunks) => <span className="font-mono">{chunks}</span> })}
        </p>
      </section>

      <section className="mt-10 card px-4 py-4" aria-labelledby="shell-env-title">
        <h3 id="shell-env-title" className="display-h3 mb-2">
          {t("secrets.shellTitle")}
        </h3>
        <p className="mb-3 text-sm" style={muted}>
          {t.rich("secrets.shellAbout", {
            ref: "secret:<name>",
            code: (chunks) => <span className="font-mono">{chunks}</span>,
          })}
        </p>
        <textarea
          className="input w-full font-mono text-xs"
          rows={4}
          value={envDraft}
          disabled={busy}
          spellCheck={false}
          // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
          placeholder="GH_TOKEN=secret:github"
          onChange={(e) => setEnvDraft(e.target.value)}
          aria-label={t("secrets.shellTitle")}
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
            {t("actions.save")}
          </button>
          <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
            {savedEnv ? t("actions.saved") : ""}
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
  const t = useTranslations("agentSettings");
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
          throw new Error(t("retrieval.dimensionsInvalid"));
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
          throw new Error(t("retrieval.dimensionsInvalid"));
        }
        body.local = {
          model: localModel.trim() || "BAAI/bge-small-en-v1.5",
          dimensions: dim,
        };
      } else if (provider === "hrr") {
        const dim = Number.parseInt(hrrDimensions, 10);
        if (!Number.isFinite(dim) || dim <= 0) {
          throw new Error(t("retrieval.dimensionsInvalid"));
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
      <h3 className="display-h3 mb-2">{t("retrieval.title")}</h3>
      <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
        {t.rich("retrieval.about", {
          b: (chunks) => <strong>{chunks}</strong>,
          code: (chunks) => <code className="font-mono">{chunks}</code>,
        })}
      </p>
      {!embedding ? (
        <p style={{ color: "var(--color-body)" }}>{t("loading")}</p>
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
              label={t("retrieval.providerLabel")}
              hint={t("retrieval.providerHint")}
            >
              <select
                value={provider}
                onChange={(e) => setProvider(e.target.value)}
                className="input font-mono"
              >
                {/* eslint-disable-next-line no-restricted-syntax -- a config value, as it is written */}
                <option value="disabled">disabled</option>
                {/* eslint-disable-next-line no-restricted-syntax -- a config value, as it is written */}
                <option value="openai">openai</option>
                {/* eslint-disable-next-line no-restricted-syntax -- a config value, as it is written */}
                <option value="local">local</option>
                {/* eslint-disable-next-line no-restricted-syntax -- a config value, as it is written */}
                <option value="hrr">hrr</option>
              </select>
            </Field>

            {provider === "openai" && (
              <>
                <Field
                  label={t("retrieval.modelLabel")}
                  hint={t("retrieval.openaiModelHint")}
                >
                  <input
                    type="text"
                    value={openaiModel}
                    onChange={(e) => setOpenaiModel(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
                <Field
                  label={t("retrieval.dimensionsLabel")}
                  hint={t("retrieval.openaiDimensionsHint")}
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
                  hint={t("retrieval.apiKeyEnvHint")}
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
                  hint={t("retrieval.baseUrlHint")}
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
                  label={t("retrieval.modelLabel")}
                  hint={t("retrieval.localModelHint")}
                >
                  <input
                    type="text"
                    value={localModel}
                    onChange={(e) => setLocalModel(e.target.value)}
                    className="input font-mono"
                  />
                </Field>
                <Field
                  label={t("retrieval.dimensionsLabel")}
                  hint={t("retrieval.localDimensionsHint")}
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
                label={t("retrieval.dimensionsLabel")}
                hint={t("retrieval.hrrDimensionsHint")}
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
                {saving ? t("actions.saving") : t("actions.save")}
              </button>
              {justSaved && (
                <span
                  className="text-xs"
                  style={{ color: "var(--color-success-text)" }}
                >
                  {t("retrieval.swapped")}
                </span>
              )}
              {embedding.hybrid_enabled ? (
                <span
                  className="pill ml-auto"
                  style={{
                    background: "rgba(83, 58, 253, 0.08)",
                    color: "var(--color-stripe-purple)",
                  }}
                  title={t("retrieval.active", { provider: embedding.provider })}
                >
                  {t("retrieval.hybridOn", { provider: embedding.provider })}
                </span>
              ) : (
                <span className="pill pill-stopped ml-auto">
                  {t("retrieval.keywordOnly")}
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
  const t = useTranslations("agentSettings");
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
          {all ? t("hint.less") : t("hint.more")}
        </button>
      )}
    </span>
  );
}
