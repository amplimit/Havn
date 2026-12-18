"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { ChevronRight, Eye, FileText, Layers, Moon } from "lucide-react";
import { useFormatter, useTranslations } from "use-intl";
import {
  ApiError,
  api,
  type DreamingStatus,
  type MemoryEntry,
  type MemoryExpiry,
  type MemoryKind,
  type MemoryVisibility,
  type PageHead,
  type PageView,
} from "@/lib/api";
import { Markdown } from "@/components/Markdown";
import { Sheet, Tile } from "@/components/Widgets";
import { confirmed } from "@/components/Confirm";

const KIND_ORDER: MemoryKind[] = ["identity", "preference", "project", "event"];

type Translate = ReturnType<typeof useTranslations<"agentMemory">>;

/** Longest memory key the gateway accepts. */
const MAX_KEY_CHARS = 256;
/** Entries loaded, and exported: the most the gateway lists. */
const LIST_LIMIT = 1000;

/** Days a kind keeps an unused entry by default, by source (null: until
 * forgotten); mirrors `Kind::default_ttl_days` in lanting-db. */
const DEFAULT_DAYS: Record<MemoryKind, Record<MemoryEntry["source"], number | null>> = {
  identity: { user_told: null, agent_inferred: null },
  preference: { user_told: null, agent_inferred: 180 },
  project: { user_told: 180, agent_inferred: 90 },
  event: { user_told: 90, agent_inferred: 30 },
};

/**
 * `/agent/memory?id=` — view, edit, add and export what the agent
 * remembers.
 * Reads are answered by the running agent from its own agent.db (409
 * when it is stopped). Delete buttons route through the agent socket as
 * `MemoryForgetRequest` frames so agent.db stays single-writer.
 * The "delete" button shows a 409-aware message when
 * the agent isn't running.
 */
export default function MemoryPage() {
  const id = useSearchParams().get("id") ?? "";
  return <Memory key={id} id={id} />;
}

function Memory({ id }: { id: string }) {
  const t = useTranslations("agentMemory");
  // For answers that come after a render: a language chosen meanwhile is
  // not a reason to read again.
  const words = useRef(t);
  useEffect(() => {
    words.current = t;
  }, [t]);
  const router = useRouter();
  // Facts or topic pages, as the address says (#pages).
  const [view, setView] = useState<"facts" | "pages">("facts");
  const [pages, setPages] = useState<PageHead[] | null>(null);
  const [pagesError, setPagesError] = useState<string | null>(null);
  const [dreaming, setDreaming] = useState<DreamingStatus | null>(null);

  useEffect(() => {
    const look = () => setView(pageOfHash(window.location.hash) !== null ? "pages" : "facts");
    look();
    window.addEventListener("hashchange", look);
    return () => window.removeEventListener("hashchange", look);
  }, []);
  const show = (to: "facts" | "pages") => {
    window.history.replaceState(null, "", to === "pages" ? "#pages" : window.location.pathname + window.location.search);
    setView(to);
  };

  const loadPages = useCallback(() => {
    api.memory.pages(id).then(
      (r) => {
        setPages(r.pages);
        setPagesError(null);
      },
      (e: unknown) => setPagesError(unreadable(e, words.current)),
    );
  }, [id]);
  useEffect(() => {
    let cancelled = false;
    api.memory.pages(id).then(
      (r) => {
        if (!cancelled) setPages(r.pages);
      },
      (e: unknown) => {
        if (!cancelled) setPagesError(unreadable(e, words.current));
      },
    );
    api.memory.dreaming(id).then(
      (d) => {
        if (!cancelled) setDreaming(d);
      },
      () => {},
    );
    return () => {
      cancelled = true;
    };
  }, [id]);

  // While a pass runs, the tile looks again every few seconds.
  useEffect(() => {
    if (!dreaming?.running) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      api.memory.dreaming(id).then(
        (d) => {
          if (!cancelled) setDreaming(d);
        },
        () => {
          if (!cancelled) setDreaming((was) => (was ? { ...was, running: false } : was));
        },
      );
    }, 5000);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [id, dreaming]);

  const [entries, setEntries] = useState<MemoryEntry[] | null>(null);
  const [uninitialised, setUninitialised] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pendingForget, setPendingForget] = useState<string | null>(null);
  const [forgetError, setForgetError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [kindFilter, setKindFilter] = useState<MemoryKind | "all">("all");
  const [sourceFilter, setSourceFilter] = useState<MemoryEntry["source"] | "all">("all");
  const [visibilityFilter, setVisibilityFilter] = useState<MemoryVisibility | "suggested" | "all">(
    "all",
  );
  const [pendingSwitch, setPendingSwitch] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);

  async function load() {
    try {
      const r = await api.memory.list(id, undefined, LIST_LIMIT);
      setEntries(r.entries);
      setUninitialised(r.uninitialised);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }


  useEffect(() => {
    let cancelled = false;
    (async () => {
      const r = await api.memory.list(id, undefined, LIST_LIMIT).catch((e) => {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
        return null;
      });
      if (cancelled || !r) return;
      setEntries(r.entries);
      setUninitialised(r.uninitialised);
      setError(null);
    })();
    return () => {
      cancelled = true;
    };
  }, [id]);

  async function onForget(key: string) {
    if (
      !(await confirmed({
        title: t("forgetFact.title"),
        body: t("forgetFact.body", { key }),
        action: t("forgetFact.action"),
        danger: true,
      }))
    ) {
      return;
    }
    setPendingForget(key);
    setForgetError(null);
    try {
      await api.memory.forget(id, key);
      await load();
    } catch (e) {
      if (e instanceof ApiError) {
        if (e.status === 409) {
          setForgetError(t("errors.forgetStopped"));
        } else if (e.status === 404) {
          // Already gone — refresh.
          await load();
        } else {
          setForgetError(e.message);
        }
      } else {
        setForgetError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setPendingForget(null);
    }
  }

  // Only the owner can; making one private does not take back what others
  // already read (issue #309).
  async function onSwitch(e: MemoryEntry) {
    const next: MemoryVisibility = e.visibility === "public" ? "private" : "public";
    const question = next === "public" ? "makePublic" : "makePrivate";
    if (
      !(await confirmed({
        title: t(`${question}.title`),
        body: t(`${question}.body`, { key: e.key }),
        action: t(`${question}.action`),
      }))
    )
      return;
    setPendingSwitch(e.key);
    setForgetError(null);
    try {
      await api.memory.setVisibility(id, e.key, next, e.id);
      await load();
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        setForgetError(t("errors.switchConflict"));
        await load();
      } else {
        setForgetError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      setPendingSwitch(null);
    }
  }

  // Save an added or edited memory; the error, if any, for the form.
  // Only the form that saved closes.
  async function onSave(
    key: string,
    entry: { value: string; kind: MemoryKind; expiry: MemoryExpiry },
    added: boolean,
  ): Promise<string | null> {
    try {
      await api.memory.save(id, key, entry);
      await load();
      if (added) setAdding(false);
      else setEditing((current) => (current === key ? null : current));
      return null;
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        return t("errors.saveStopped");
      }
      return e instanceof Error ? e.message : String(e);
    }
  }

  const needle = query.trim().toLowerCase();
  const shown = (entries ?? []).filter(
    (e) =>
      (kindFilter === "all" || e.kind === kindFilter) &&
      (sourceFilter === "all" || e.source === sourceFilter) &&
      (visibilityFilter === "all" ||
        (visibilityFilter === "suggested"
          ? e.visibility === "private" && e.suggested_public
          : e.visibility === visibilityFilter)) &&
      (!needle || e.key.toLowerCase().includes(needle) || e.value.toLowerCase().includes(needle)),
  );
  const grouped = groupByKind(shown);

  return (
    <div className="mx-auto max-w-5xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-6 sm:mb-8">
        <Link
          href={`/agent?id=${id}`}
          className="mb-2 inline-block text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("header.back")}
        </Link>
        <h1 className="display-h1">{t("header.title")}</h1>
        <p className="mt-1.5 text-sm" style={{ color: "var(--color-body)", maxWidth: "60ch", lineHeight: 1.5 }}>
          {t("header.intro")}
        </p>
      </header>

      <div className="tile-grid mb-6" data-rows="short">
        <Tile size="s" icon={Layers} label={t("tiles.facts")} selected={view === "facts"} onOpen={() => show("facts")}>
          <span className="datum">{entries?.length ?? "—"}</span>
          <span className="caption">
            {entries
              ? t("tiles.saidByYou", { count: String(entries.filter((e) => e.source === "user_told").length) })
              : ""}
          </span>
        </Tile>
        <Tile size="s" icon={FileText} label={t("tiles.topicPages")} selected={view === "pages"} onOpen={() => show("pages")}>
          <span className="datum">{pages?.length ?? "—"}</span>
          <span className="caption">
            {pages ? t("tiles.domains", { count: new Set(pages.map((h) => h.domain)).size }) : ""}
          </span>
        </Tile>
        <Tile
          size="s"
          icon={Eye}
          label={t("tiles.public")}
          sheet={false}
          pill={
            (entries ?? []).some((e) => e.visibility === "private" && e.suggested_public) ? (
              <span className="pill pill-attention">{t("tiles.needsYou")}</span>
            ) : undefined
          }
          onOpen={() => {
            show("facts");
            setVisibilityFilter(
              (entries ?? []).some((e) => e.visibility === "private" && e.suggested_public) ? "suggested" : "public",
            );
          }}
        >
          <span className="datum">{entries?.filter((e) => e.visibility === "public").length ?? "—"}</span>
          <span className="caption">
            {entries
              ? t("tiles.suggested", {
                  count: String(entries.filter((e) => e.visibility === "private" && e.suggested_public).length),
                })
              : ""}
          </span>
        </Tile>
        <Tile size="s" icon={Moon} label={t("tiles.dreaming")} sheet={false} onOpen={() => router.push(`/agent/settings?id=${id}#memory`)}>
          <span className="datum datum-words">
            {dreaming?.running
              ? t("tiles.now")
              : dreaming?.last_ran_at
                ? dreamingAgo(dreaming.last_ran_at, t)
                : dreaming
                  ? t("tiles.notYet")
                  : "—"}
          </span>
          <span className="caption">
            {dreaming?.running
              ? t("tiles.running")
              : dreaming?.last_ran_at
              ? t("tiles.changes", {
                  count: (dreaming.last_changes?.length ?? 0) + (dreaming.last_page_changes?.length ?? 0),
                })
              : "\u00a0"}
          </span>
        </Tile>
      </div>

      {view === "pages" && <PagesView agentId={id} heads={pages} headsError={pagesError} onChanged={loadPages} />}

      {view === "facts" && (
      <>


      {entries !== null && !uninitialised && entries.length === 0 && (
        <div className="mb-6">
          <button type="button" className="btn-primary" onClick={() => setAdding(true)} disabled={adding}>
            {t("filters.add")}
          </button>
        </div>
      )}
      {entries !== null && !uninitialised && entries.length > 0 && (
        <div className="mb-6 grid gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="search"
              className="input min-w-0"
              style={{ flex: "1 1 240px" }}
              placeholder={t("filters.search")}
              aria-label={t("filters.search")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            <button type="button" className="btn-primary" onClick={() => setAdding(true)} disabled={adding}>
              {t("filters.add")}
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-2">
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label={t("filters.kind")}
            value={kindFilter}
            onChange={(e) => setKindFilter(e.target.value as MemoryKind | "all")}
          >
            <option value="all">{t("filters.allKinds")}</option>
            {KIND_ORDER.map((k) => (
              <option key={k} value={k}>
                {t(`kinds.${k}`)}
              </option>
            ))}
          </select>
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label={t("filters.source")}
            value={sourceFilter}
            onChange={(e) => setSourceFilter(e.target.value as MemoryEntry["source"] | "all")}
          >
            <option value="all">{t("filters.anySource")}</option>
            <option value="user_told">{t("filters.youSaid")}</option>
            <option value="agent_inferred">{t("filters.inferred")}</option>
          </select>
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label={t("filters.visibility")}
            value={visibilityFilter}
            onChange={(e) =>
              setVisibilityFilter(e.target.value as MemoryVisibility | "suggested" | "all")
            }
          >
            <option value="all">{t("filters.privateAndPublic")}</option>
            <option value="private">{t("filters.private")}</option>
            <option value="suggested">{t("filters.suggestedPublic")}</option>
            <option value="public">{t("filters.public")}</option>
          </select>
          <span className="ml-auto text-[13px]" style={{ color: "var(--color-body)" }}>
            {t.rich("filters.export", {
              json: (chunks) => (
                <button
                  type="button"
                  className="underline"
                  onClick={() => download(`memory-${id}.json`, "application/json", JSON.stringify(entries, null, 2))}
                  title={t("filters.exportJsonTitle")}
                >
                  {chunks}
                </button>
              ),
              markdown: (chunks) => (
                <button
                  type="button"
                  className="underline"
                  onClick={() => download(`memory-${id}.md`, "text/markdown", asMarkdown(entries, t))}
                  title={t("filters.exportMarkdownTitle")}
                >
                  {chunks}
                </button>
              ),
            })}
          </span>
          </div>
        </div>
      )}
      <details className="mb-6 max-w-2xl text-sm" style={{ color: "var(--color-body)" }}>
        <summary className="cursor-pointer" style={{ color: "var(--color-label)" }}>
          {t("whoSees.summary")}
        </summary>
        <p className="mt-2" role="note">
          {t("whoSees.body")}
        </p>
      </details>

      {adding && (
        <div className="card mb-6 px-4 py-4">
          <MemoryForm onSave={onSave} onCancel={() => setAdding(false)} />
        </div>
      )}

      {error && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{
            color: "var(--color-danger)",
            borderColor: "var(--color-danger-border)",
          }}
        >
          {error}
        </div>
      )}

      {forgetError && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{
            color: "var(--color-danger)",
            borderColor: "var(--color-danger-border)",
          }}
        >
          {forgetError}
        </div>
      )}

      {entries === null && !error && (
        <div
          className="card px-4 py-6 text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("facts.loading")}
        </div>
      )}

      {entries !== null && uninitialised && (
        <div className="card-elevated text-center" style={{ padding: "32px 24px" }}>
          <p className="mb-1" style={{ fontSize: 15, fontWeight: 600 }}>{t("facts.empty")}</p>
          <p className="mx-auto text-sm" style={{ color: "var(--color-body)", maxWidth: "46ch", lineHeight: 1.5 }}>
            {t("facts.emptyStopped")}
          </p>
        </div>
      )}

      {entries !== null && !uninitialised && entries.length === 0 && (
        <div className="card-elevated text-center" style={{ padding: "32px 24px" }}>
          <p className="mb-1" style={{ fontSize: 15, fontWeight: 600 }}>{t("facts.empty")}</p>
          <p className="mx-auto text-sm" style={{ color: "var(--color-body)", maxWidth: "46ch", lineHeight: 1.5 }}>
            {t("facts.emptyHint")}
          </p>
        </div>
      )}

      {entries !== null && !uninitialised && entries.length > 0 && shown.length === 0 && (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("facts.nothingMatches")}
        </p>
      )}

      {entries !== null && !uninitialised && shown.length > 0 && (
        <div className="grid gap-8">
          {KIND_ORDER.map((kind) => {
            const rows = grouped[kind] ?? [];
            if (rows.length === 0) return null;
            return (
              <section key={kind}>
                <h2 className="display-h3 mb-1">{t(`kinds.${kind}`)}</h2>
                <p
                  className="mb-3 text-sm"
                  style={{ color: "var(--color-body)" }}
                >
                  {t(`kindHints.${kind}`)}
                </p>
                <ul className="grid gap-2">
                  {rows.map((e) =>
                    editing === e.key ? (
                      <li key={e.key} className="card px-4 py-4">
                        <MemoryForm entry={e} onSave={onSave} onCancel={() => setEditing(null)} />
                      </li>
                    ) : (
                    <li key={e.key} className="card px-4 py-3">
                      <div className="flex items-start justify-between gap-4">
                        <div className="min-w-0 flex-1">
                          <code
                            className="font-mono text-xs"
                            style={{ color: "var(--color-body)" }}
                          >
                            {e.key}
                          </code>
                          <p className="mt-1" style={{ whiteSpace: "pre-wrap" }}>
                            {e.value}
                          </p>
                          <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
                            {lifetime(e, t)}
                          </p>
                        </div>
                        <div className="shrink-0 text-right text-xs">
                          <SourcePill source={e.source} />
                          <button
                            type="button"
                            role="switch"
                            aria-checked={e.visibility === "public"}
                            aria-label={t("facts.publicLabel", { key: e.key })}
                            onClick={() => onSwitch(e)}
                            disabled={pendingSwitch === e.key}
                            className="pill ml-1 disabled:opacity-40"
                            title={
                              e.visibility === "public"
                                ? t("facts.publicTitle")
                                : t("facts.privateTitle")
                            }
                            style={
                              e.visibility === "public"
                                ? { background: "var(--color-attention-tint)", color: "var(--color-warning-text)" }
                                : { background: "var(--color-neutral-tint)", color: "var(--color-body)" }
                            }
                          >
                            {pendingSwitch === e.key
                              ? t("facts.switching")
                              : e.visibility === "private" && e.suggested_public
                                ? t("facts.suggestedMakePublic")
                                : t(`visibility.${e.visibility}`)}
                          </button>
                          <p
                            className="mt-1 font-mono"
                            style={{ color: "var(--color-body)" }}
                          >
                            {t("facts.cited", { count: String(e.recall_count) })}
                          </p>
                          <button
                            type="button"
                            onClick={() => onForget(e.key)}
                            disabled={pendingForget === e.key}
                            className="mt-2 text-xs underline disabled:opacity-40"
                            style={{ color: "var(--color-danger)" }}
                            title={t("facts.forgetTitle")}
                          >
                            {pendingForget === e.key ? t("facts.forgetting") : t("facts.forget")}
                          </button>
                          <button
                            type="button"
                            onClick={() => setEditing(e.key)}
                            className="mt-2 ml-3 text-xs underline"
                            style={{ color: "var(--color-purple)" }}
                            title={t("facts.editTitle")}
                          >
                            {t("facts.edit")}
                          </button>
                        </div>
                      </div>
                    </li>
                    ),
                  )}
                </ul>
              </section>
            );
          })}
        </div>
      )}
      </>
      )}
    </div>
  );
}

/** The page the address opens: "" for the list (#pages), a slug for one
 * page (#page=slug), null for the facts. */
function pageOfHash(hash: string): string | null {
  if (hash === "#pages") return "";
  if (hash.startsWith("#page=")) {
    try {
      return decodeURIComponent(hash.slice("#page=".length));
    } catch {
      return "";
    }
  }
  return null;
}

/** How long ago `iso` was, for the dreaming tile. */
function dreamingAgo(iso: string, t: Translate): string {
  const minutes = Math.round((Date.now() - new Date(iso).getTime()) / 60000);
  if (minutes < 60) return t("tiles.minutesAgo", { minutes: String(Math.max(minutes, 1)) });
  const hours = Math.round(minutes / 60);
  if (hours < 48) return t("tiles.hoursAgo", { hours: String(hours) });
  return t("tiles.daysAgo", { days: String(Math.round(hours / 24)) });
}

/**
 * The topic pages (issue #337), by domain: each opens a sheet to read it,
 * follow its links, see its earlier versions, edit or forget it.
 */
function PagesView({
  agentId,
  heads,
  headsError,
  onChanged,
}: {
  agentId: string;
  heads: PageHead[] | null;
  headsError: string | null;
  onChanged: () => void;
}) {
  const t = useTranslations("agentMemory");
  const format = useFormatter();
  // The page open, or "" for a new one.
  const [open, setOpen] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  // The page the address names opens; opening one names it, so it can be
  // linked to and reloaded.
  useEffect(() => {
    const look = () => {
      const named = pageOfHash(window.location.hash);
      setOpen(named ? named : null);
    };
    look();
    window.addEventListener("hashchange", look);
    return () => window.removeEventListener("hashchange", look);
  }, []);
  const openPage = (slug: string | null) => {
    const hash = slug ? `#page=${encodeURIComponent(slug)}` : "#pages";
    window.history.replaceState(null, "", hash);
    setOpen(slug);
  };
  const needle = query.trim().toLowerCase();
  const shown = (heads ?? []).filter(
    (h) =>
      !needle ||
      h.slug.includes(needle) ||
      h.title.toLowerCase().includes(needle) ||
      h.summary.toLowerCase().includes(needle),
  );
  const domains = [...new Set(shown.map((h) => h.domain))].sort((a, b) =>
    a === "" ? 1 : b === "" ? -1 : a.localeCompare(b),
  );
  return (
    <section aria-label={t("pages.label")}>
      <div className="mb-2 flex flex-wrap items-center gap-2">
        <input
          type="search"
          className="input min-w-0"
          style={{ flex: "1 1 240px" }}
          placeholder={t("pages.search")}
          aria-label={t("pages.search")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <button type="button" className="btn-primary" onClick={() => openPage("")}>
          {t("pages.new")}
        </button>
      </div>
      <details className="mb-6 max-w-2xl text-sm" style={{ color: "var(--color-body)" }}>
        <summary className="cursor-pointer" style={{ color: "var(--color-label)" }}>
          {t("pages.whatSummary")}
        </summary>
        <p className="mt-2">
          {t("pages.whatBody")}
        </p>
      </details>
      {headsError && heads === null ? (
        <p className="text-sm" role="alert" style={{ color: "var(--color-body)" }}>
          {headsError}
        </p>
      ) : heads === null ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("pages.loading")}
        </p>
      ) : heads.length === 0 ? (
        <div className="card-elevated px-6 py-12 text-center sm:px-8">
          <p className="display-h3 mb-2">{t("pages.empty")}</p>
          <p style={{ color: "var(--color-body)" }}>
            {t("pages.emptyHint")}
          </p>
        </div>
      ) : shown.length === 0 ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("pages.nothingMatches")}
        </p>
      ) : (
        <div className="grid gap-5" style={{ gridTemplateColumns: "minmax(0, 1fr)" }}>
          {domains.map((domain) => (
            <div key={domain || "-"} className="min-w-0">
              <h2 className="mb-2 text-[13px] font-medium" style={{ color: "var(--color-label)" }}>
                {domain || t("pages.otherDomain")}
              </h2>
              <div className="row-list">
                {shown
                  .filter((h) => h.domain === domain)
                  .map((h) => (
                    <button
                      key={h.slug}
                      type="button"
                      className="row-link"
                      aria-haspopup="dialog"
                      onClick={() => openPage(h.slug)}
                    >
                      <FileText aria-hidden="true" />
                      <span className="min-w-0 flex-1">
                        <span className="row-link-label block truncate">{h.title}</span>
                        <span className="block truncate text-[13px]" style={{ color: "var(--color-body)", lineHeight: 1.4 }}>
                          {h.summary}
                        </span>
                      </span>
                      <span className="row-link-value flex-none text-xs">
                        {format.dateTime(new Date(h.updated_at), { day: "numeric", month: "short" })}
                      </span>
                      <ChevronRight aria-hidden="true" />
                    </button>
                  ))}
              </div>
            </div>
          ))}
        </div>
      )}
      <PageSheet
        agentId={agentId}
        slug={open}
        onOpen={openPage}
        onClose={() => {
          openPage(null);
          onChanged();
        }}
        onChanged={onChanged}
      />
    </section>
  );
}

/** Why a read of pages failed, in words. */
function unreadable(e: unknown, t: Translate): string {
  if (e instanceof ApiError && e.status === 409) return t("errors.pagesStopped");
  if (e instanceof ApiError && e.status === 404) return t("errors.noPage");
  return e instanceof Error ? e.message : String(e);
}

type Draft = {
  slug: string;
  title: string;
  summary: string;
  domain: string;
  body: string;
  /** The page's version the draft was started from: a save goes over
   * that one only. null for a page there is none of. */
  version: string | null;
};

const EMPTY_DRAFT: Draft = { slug: "", title: "", summary: "", domain: "", body: "", version: null };

/** One topic page: read it, follow its links, see its history, edit it. */
function PageSheet({
  agentId,
  slug,
  onOpen,
  onClose,
  onChanged,
}: {
  agentId: string;
  /** The page open; "" for a new one; null when none is. */
  slug: string | null;
  onOpen: (slug: string) => void;
  onClose: () => void;
  onChanged: () => void;
}) {
  const t = useTranslations("agentMemory");
  // For answers that come after a render: a language chosen meanwhile is
  // not a reason to read again.
  const words = useRef(t);
  useEffect(() => {
    words.current = t;
  }, [t]);
  const format = useFormatter();
  /** A time, to the minute. */
  const when = (iso: string): string =>
    format.dateTime(new Date(iso), { dateStyle: "medium", timeStyle: "short" });
  const [view, setView] = useState<PageView | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Drafts by page ("" for a new one): closing the sheet or following a
  // link keeps them, until saved or cancelled.
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [busy, setBusy] = useState(false);
  // The page shown, for a reply that arrives after another was opened.
  const current = useRef(slug);
  useEffect(() => {
    current.current = slug;
  }, [slug]);

  const draft = slug !== null ? drafts[slug] : undefined;
  const keep = (which: string, d: Draft) => setDrafts((all) => ({ ...all, [which]: d }));
  const drop = (which: string) =>
    setDrafts((all) => {
      const rest = { ...all };
      delete rest[which];
      return rest;
    });

  const read = useCallback(
    (which: string) =>
      api.memory.page(agentId, which).then(
        (v): [PageView | null, string | null] => [v, null],
        (e: unknown): [PageView | null, string | null] => [null, unreadable(e, words.current)],
      ),
    [agentId],
  );

  useEffect(() => {
    if (slug === null) return;
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      // Nothing of the page shown before stays under this one's name.
      setView(null);
      setError(null);
      if (slug === "") setDrafts((all) => (all[""] ? all : { ...all, "": EMPTY_DRAFT }));
      else setLoading(true);
    });
    if (slug !== "") {
      void read(slug).then(([v, why]) => {
        if (cancelled) return;
        setView(v);
        setError(why);
        setLoading(false);
      });
    }
    return () => {
      cancelled = true;
    };
  }, [slug, read]);

  const page = view?.page ?? null;

  function edit(from?: { title: string; summary: string; domain: string; body: string }) {
    const source = from ?? page;
    if (!source || !slug) return;
    keep(slug, {
      slug,
      title: source.title,
      summary: source.summary,
      domain: source.domain,
      body: source.body,
      version: view?.version ?? null,
    });
    setError(null);
  }

  async function save(d: Draft) {
    const which = slug;
    if (which === null) return;
    const name = (which || d.slug).trim();
    setBusy(true);
    setError(null);
    try {
      await api.memory.savePage(agentId, name, {
        title: d.title,
        summary: d.summary,
        domain: d.domain,
        body: d.body,
        version: which ? d.version : null,
      });
      onChanged();
      // Text typed while it saved stays a draft.
      setDrafts((all) => {
        if (all[which] !== d) return all;
        const rest = { ...all };
        delete rest[which];
        return rest;
      });
      if (current.current !== which) return;
      if (!which) {
        onOpen(name);
      } else {
        const [v] = await read(name);
        if (v && current.current === name) setView(v);
      }
    } catch (e) {
      if (current.current !== which) return;
      if (!(e instanceof ApiError && e.status === 409)) {
        setError(e instanceof Error ? e.message : String(e));
      } else if (!which) {
        setError(t("errors.pageTaken"));
      } else {
        // Written meanwhile, or the agent stopped: the draft stays either way.
        const [v, why] = await read(which);
        if (current.current !== which) return;
        if (v) {
          setView(v);
          // Warned: the next save goes over the agent's version.
          setDrafts((all) =>
            all[which] ? { ...all, [which]: { ...all[which], version: v.version } } : all,
          );
          setError(t("errors.pageWrittenMeanwhile"));
        } else {
          setError(why);
        }
      }
    } finally {
      setBusy(false);
    }
  }

  async function forget() {
    if (!slug || !page) return;
    if (
      !(await confirmed({
        title: t("forgetPage.title"),
        body: t("forgetPage.body", { title: page.title }),
        action: t("forgetPage.action"),
        danger: true,
      }))
    )
      return;
    setBusy(true);
    try {
      await api.memory.forgetPage(agentId, slug);
      onChanged();
      onClose();
    } catch (e) {
      setError(unreadable(e, t));
    } finally {
      setBusy(false);
    }
  }

  const versions = view?.versions ?? [];
  const title = slug === "" ? t("page.newTitle") : (page?.title ?? (loading ? "" : (slug ?? "")));
  return (
    <Sheet
      id="page"
      title={title}
      icon={FileText}
      open={slug !== null}
      onClose={onClose}
      note={
        page && !draft ? (
          <span className="flex items-center gap-2">
            <button type="button" className="btn-quiet" onClick={() => edit()} disabled={busy}>
              {t("page.edit")}
            </button>
            <button type="button" className="btn-word-danger" onClick={() => void forget()} disabled={busy}>
              {t("page.forget")}
            </button>
          </span>
        ) : draft ? (
          t("page.draftNote")
        ) : undefined
      }
    >
      {error && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      {loading && !draft && (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("page.loading")}
        </p>
      )}
      {draft ? (
        <form
          className="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            void save(draft);
          }}
        >
          {!slug && (
            <label className="grid gap-1 text-sm">
              {t("page.name")}
              <input
                className="input font-mono"
                value={draft.slug}
                onChange={(e) => keep("", { ...draft, slug: e.target.value })}
                // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
                placeholder="kestrel-hosting"
                pattern="[a-z0-9]([a-z0-9-]*[a-z0-9])?"
                maxLength={64}
                required
              />
              <span className="text-xs" style={{ color: "var(--color-body)" }}>
                {t("page.nameHint")}
              </span>
            </label>
          )}
          <label className="grid gap-1 text-sm">
            {t("page.title")}
            <input
              className="input"
              value={draft.title}
              maxLength={120}
              required
              onChange={(e) => keep(slug ?? "", { ...draft, title: e.target.value })}
            />
          </label>
          <label className="grid gap-1 text-sm">
            {t("page.summary")}
            <input
              className="input"
              value={draft.summary}
              maxLength={300}
              required
              onChange={(e) => keep(slug ?? "", { ...draft, summary: e.target.value })}
            />
            <span className="text-xs" style={{ color: "var(--color-body)" }}>
              {t("page.summaryHint")}
            </span>
          </label>
          <label className="grid gap-1 text-sm">
            {t("page.domain")}
            <input
              className="input"
              value={draft.domain}
              maxLength={60}
              placeholder={t("page.domainPlaceholder")}
              onChange={(e) => keep(slug ?? "", { ...draft, domain: e.target.value })}
            />
          </label>
          <label className="grid gap-1 text-sm">
            {t("page.body")}
            <textarea
              className="input font-mono"
              rows={14}
              value={draft.body}
              required
              onChange={(e) => keep(slug ?? "", { ...draft, body: e.target.value })}
            />
          </label>
          <div className="flex flex-wrap items-center gap-3">
            <button type="submit" className="btn-primary" disabled={busy}>
              {busy ? t("page.saving") : t("page.save")}
            </button>
            <button
              type="button"
              className="btn-quiet"
              onClick={() => {
                drop(slug ?? "");
                setError(null);
                if (!slug) onClose();
              }}
            >
              {t("page.cancel")}
            </button>
          </div>
        </form>
      ) : view ? (
        <div className="grid gap-4">
          {page ? (
            <div>
              {page.domain ? (
                <p className="mb-1 text-xs font-medium" style={{ color: "var(--color-label)" }}>
                  {page.domain}
                </p>
              ) : null}
              <p className="mb-3" style={{ fontSize: 13, lineHeight: 1.5, color: "var(--color-body)" }}>
                {page.summary}
              </p>
              <div style={{ fontSize: 15, lineHeight: 1.6, color: "var(--color-heading)" }}>
                <Markdown onPage={onOpen} missing={view.missing}>
                  {page.body}
                </Markdown>
              </div>
            </div>
          ) : (
            <p className="text-sm" style={{ color: "var(--color-body)" }}>
              {t("page.forgotten")}
            </p>
          )}
          {view.linked_from.length > 0 && (
            <div className="text-sm">
              <span style={{ color: "var(--color-label)" }}>{t("page.linkedFrom")} </span>
              {view.linked_from.map((s, i) => (
                <span key={s}>
                  {i > 0 ? t("page.listSeparator") : ""}
                  <button
                    type="button"
                    className="underline"
                    style={{ color: "var(--color-purple)" }}
                    onClick={() => onOpen(s)}
                  >
                    {s}
                  </button>
                </span>
              ))}
            </div>
          )}
          {versions.length > 0 && (
            <details className="text-sm" open={!page}>
              <summary style={{ color: "var(--color-label)" }}>
                {t("page.earlierVersions", { count: String(versions.length) })}
              </summary>
              <ul className="mt-3 grid gap-3">
                {versions.map((v) => (
                  <li key={v.id} className="card px-3 py-2">
                    <div className="flex flex-wrap items-center gap-2 text-xs" style={{ color: "var(--color-body)" }}>
                      <span>
                        {t("page.version", {
                          written: when(v.written_at),
                          by: v.set_by_owner ? "owner" : "agent",
                          end: v.ended_by,
                          ended: when(v.ended_at),
                        })}
                      </span>
                      <button
                        type="button"
                        className="ml-auto underline"
                        style={{ color: "var(--color-purple)" }}
                        onClick={() => edit(v)}
                      >
                        {t("page.editFromVersion")}
                      </button>
                    </div>
                    <p className="mt-1 text-xs" style={{ whiteSpace: "pre-wrap", maxHeight: 160, overflow: "auto" }}>
                      {v.body}
                    </p>
                  </li>
                ))}
              </ul>
            </details>
          )}
          {page && (
            <p className="text-[13px]" style={{ color: "var(--color-body)" }}>
              {t("page.lastWritten", {
                slug: page.slug,
                when: when(page.updated_at),
                by: page.set_by_owner ? "owner" : "agent",
              })}
            </p>
          )}
        </div>
      ) : null}
    </Sheet>
  );
}

/** How long `e` is kept, in words. */
function lifetime(e: MemoryEntry, t: Translate): string {
  if (e.ttl_days === null) return t("lifetime.untilForgotten");
  if (e.visibility === "public") return t("lifetime.whilePublic");
  return t("lifetime.afterDays", { days: e.ttl_days });
}

/** The lifetime an edit starts from: the kind's own unless the entry's
 * differs from what its kind keeps it for. */
function expiryOf(e: MemoryEntry | undefined): { mode: "kind_default" | "never" | "days"; days: string } {
  if (!e || e.ttl_days === DEFAULT_DAYS[e.kind][e.source]) return { mode: "kind_default", days: "30" };
  if (e.ttl_days === null) return { mode: "never", days: "30" };
  return { mode: "days", days: String(e.ttl_days) };
}

function MemoryForm({
  entry,
  onSave,
  onCancel,
}: {
  /** The memory edited; absent when adding one. */
  entry?: MemoryEntry;
  onSave: (
    key: string,
    entry: { value: string; kind: MemoryKind; expiry: MemoryExpiry },
    added: boolean,
  ) => Promise<string | null>;
  onCancel: () => void;
}) {
  const t = useTranslations("agentMemory");
  const initial = expiryOf(entry);
  const [key, setKey] = useState(entry?.key ?? "");
  const [value, setValue] = useState(entry?.value ?? "");
  const [kind, setKind] = useState<MemoryKind>(entry?.kind ?? "preference");
  const [mode, setMode] = useState(initial.mode);
  const [days, setDays] = useState(initial.days);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(ev: React.FormEvent) {
    ev.preventDefault();
    const count = Math.round(Number(days));
    if (mode === "days" && !(count >= 1 && count <= 3650)) {
      setError(t("form.daysRange"));
      return;
    }
    setSaving(true);
    const expiry: MemoryExpiry = mode === "days" ? { days: count } : mode;
    // A new memory without a key gets one; the agent finds memories by
    // what they say, not by key.
    const chosen = entry ? entry.key : key.trim() || `note.${crypto.getRandomValues(new Uint32Array(1))[0].toString(16)}`;
    const failed = await onSave(chosen, { value, kind, expiry }, !entry);
    setSaving(false);
    setError(failed);
  }

  return (
    <form className="grid gap-3" onSubmit={submit}>
      {entry ? (
        <code className="font-mono text-xs" style={{ color: "var(--color-body)" }}>
          {entry.key}
        </code>
      ) : (
        <input
          className="input font-mono text-sm"
          placeholder={t("form.keyPlaceholder")}
          aria-label={t("form.key")}
          maxLength={MAX_KEY_CHARS}
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
      )}
      <textarea
        className="input min-h-20 text-sm"
        placeholder={t("form.valuePlaceholder")}
        aria-label={t("form.value")}
        value={value}
        onChange={(e) => setValue(e.target.value)}
        autoFocus
      />
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <select
          className="input w-auto"
          aria-label={t("form.kind")}
          value={kind}
          onChange={(e) => setKind(e.target.value as MemoryKind)}
        >
          {KIND_ORDER.map((k) => (
            <option key={k} value={k}>
              {t(`kinds.${k}`)}
            </option>
          ))}
        </select>
        <select
          className="input w-auto"
          aria-label={t("form.keptFor")}
          value={mode}
          onChange={(e) => setMode(e.target.value as typeof mode)}
        >
          <option value="kind_default">{t("form.kindDefault")}</option>
          <option value="never">{t("form.never")}</option>
          <option value="days">{t("form.days")}</option>
        </select>
        {mode === "days" && (
          <input
            type="number"
            className="input w-24"
            aria-label={t("form.daysLabel")}
            min={1}
            max={3650}
            value={days}
            onChange={(e) => setDays(e.target.value)}
          />
        )}
      </div>
      {error && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <button type="button" className="btn-ghost" onClick={onCancel}>
          {t("form.cancel")}
        </button>
        <button type="submit" className="btn-primary" disabled={saving || !value.trim()}>
          {saving ? t("form.saving") : t("form.save")}
        </button>
      </div>
    </form>
  );
}

function download(name: string, type: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  // Some browsers start the download after this returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function asMarkdown(entries: MemoryEntry[], t: Translate): string {
  const grouped = groupByKind(entries);
  let out = `${t("export.heading")}\n`;
  for (const kind of KIND_ORDER) {
    if (grouped[kind].length === 0) continue;
    out += `\n## ${t(`kinds.${kind}`)}\n\n`;
    for (const e of grouped[kind]) {
      const who = e.source === "user_told" ? t("sources.youSaid") : t("sources.inferred");
      const shown =
        e.visibility === "private" && e.suggested_public
          ? t("export.privateSuggested")
          : t(`visibility.${e.visibility}`);
      const line = t("export.line", {
        key: e.key,
        value: e.value.replace(/\n/g, " "),
        who,
        visibility: shown,
        lifetime: lifetime(e, t),
      });
      out += `${line}\n`;
    }
  }
  return out;
}

function groupByKind(entries: MemoryEntry[]): Record<MemoryKind, MemoryEntry[]> {
  const out: Record<MemoryKind, MemoryEntry[]> = {
    identity: [],
    preference: [],
    project: [],
    event: [],
  };
  for (const e of entries) {
    out[e.kind].push(e);
  }
  return out;
}

function SourcePill({ source }: { source: MemoryEntry["source"] }) {
  const t = useTranslations("agentMemory");
  if (source === "user_told") {
    return (
      <span
        className="pill"
        title={t("sources.youSaidTitle")}
        style={{
          background: "var(--color-purple-tint-strong)",
          color: "var(--color-purple)",
        }}
      >
        {t("sources.youSaid")}
      </span>
    );
  }
  return (
    <span
      className="pill"
      title={t("sources.inferredTitle")}
      style={{
        background: "var(--color-neutral-tint)",
        color: "var(--color-body)",
      }}
    >
      {t("sources.inferred")}
    </span>
  );
}
