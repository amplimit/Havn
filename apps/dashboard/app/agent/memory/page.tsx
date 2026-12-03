"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { ChevronRight, Eye, FileText, Layers, Moon } from "lucide-react";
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

const KIND_LABEL: Record<MemoryKind, string> = {
  identity: "Identity",
  preference: "Preferences",
  project: "Project",
  event: "Recent events",
};

const KIND_HINT: Record<MemoryKind, string> = {
  identity: "Stable facts about you. Never auto-expires.",
  preference: "Durable preferences and corrections you've given.",
  project: "Facts about current work; expire after a while if not reinforced.",
  event:
    "Discrete things that happened. Auto-expire after a month unless cited recently.",
};

/** Longest memory key the gateway accepts. */
const MAX_KEY_CHARS = 256;
/** Entries loaded, and exported: the most the gateway lists. */
const LIST_LIMIT = 1000;

/** Days a kind keeps an unused entry by default, by source (null: until
 * forgotten); mirrors `Kind::default_ttl_days` in havn-db. */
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
 * `MemoryForgetRequest` frames so agent.db stays single-writer
 * (spec §5.2). The "delete" button shows a 409-aware message when
 * the agent isn't running.
 */
export default function MemoryPage() {
  const id = useSearchParams().get("id") ?? "";
  return <Memory key={id} id={id} />;
}

function Memory({ id }: { id: string }) {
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
      (e: unknown) => setPagesError(unreadable(e)),
    );
  }, [id]);
  useEffect(() => {
    let cancelled = false;
    api.memory.pages(id).then(
      (r) => {
        if (!cancelled) setPages(r.pages);
      },
      (e: unknown) => {
        if (!cancelled) setPagesError(unreadable(e));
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
        title: "Forget this memory?",
        body: `The agent stops seeing "${key}". The entry is archived, so the audit trail keeps it.`,
        action: "forget",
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
          setForgetError(
            "Start the agent before deleting memory — agent.db is single-writer.",
          );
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
    const ask =
      next === "public"
        ? `Make "${e.key}" public? It is then in the agent's prompt in every chat, other people's and groups' too.`
        : `Make "${e.key}" private? From now on it is in your own private chats only. What others already read cannot be taken back.`;
    const title = next === "public" ? "Make it public?" : "Make it private?";
    if (!(await confirmed({ title, body: ask, action: next === "public" ? "make public" : "make private" }))) return;
    setPendingSwitch(e.key);
    setForgetError(null);
    try {
      await api.memory.setVisibility(id, e.key, next, e.id);
      await load();
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        setForgetError("This memory changed since, or the agent is stopped; reload and try again.");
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
        return "Start the agent before changing memory — agent.db is single-writer.";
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
          ← back to chat
        </Link>
        <h1 className="display-h1">what the agent remembers about you</h1>
        <p className="mt-1.5 text-sm" style={{ color: "var(--color-body)", maxWidth: "60ch", lineHeight: 1.5 }}>
          Exactly what the agent sees, as the agent or you wrote it. What you add or edit here counts
          as something you said.
        </p>
      </header>

      <div className="tile-grid mb-6" data-rows="short">
        <Tile size="s" icon={Layers} label="facts" selected={view === "facts"} onOpen={() => show("facts")}>
          <span className="datum">{entries?.length ?? "—"}</span>
          <span className="caption">
            {entries ? `${entries.filter((e) => e.source === "user_told").length} said by you` : ""}
          </span>
        </Tile>
        <Tile size="s" icon={FileText} label="topic pages" selected={view === "pages"} onOpen={() => show("pages")}>
          <span className="datum">{pages?.length ?? "—"}</span>
          <span className="caption">
            {pages ? `${new Set(pages.map((h) => h.domain)).size} ${new Set(pages.map((h) => h.domain)).size === 1 ? "domain" : "domains"}` : ""}
          </span>
        </Tile>
        <Tile
          size="s"
          icon={Eye}
          label="public"
          sheet={false}
          pill={
            (entries ?? []).some((e) => e.visibility === "private" && e.suggested_public) ? (
              <span className="pill pill-attention">needs you</span>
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
              ? `${entries.filter((e) => e.visibility === "private" && e.suggested_public).length} suggested`
              : ""}
          </span>
        </Tile>
        <Tile size="s" icon={Moon} label="dreaming" sheet={false} onOpen={() => router.push(`/agent/settings?id=${id}#memory`)}>
          <span className="datum datum-words">
            {dreaming?.running
              ? "now"
              : dreaming?.last_ran_at
                ? dreamingAgo(dreaming.last_ran_at)
                : dreaming
                  ? "not yet"
                  : "—"}
          </span>
          <span className="caption">
            {dreaming?.running
              ? "running"
              : dreaming?.last_ran_at
              ? changeCount((dreaming.last_changes?.length ?? 0) + (dreaming.last_page_changes?.length ?? 0))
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
            add memory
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
              placeholder="search memory"
              aria-label="search memory"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            <button type="button" className="btn-primary" onClick={() => setAdding(true)} disabled={adding}>
              add memory
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-2">
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label="kind"
            value={kindFilter}
            onChange={(e) => setKindFilter(e.target.value as MemoryKind | "all")}
          >
            <option value="all">all kinds</option>
            {KIND_ORDER.map((k) => (
              <option key={k} value={k}>
                {KIND_LABEL[k]}
              </option>
            ))}
          </select>
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label="source"
            value={sourceFilter}
            onChange={(e) => setSourceFilter(e.target.value as MemoryEntry["source"] | "all")}
          >
            <option value="all">anyone</option>
            <option value="user_told">you said</option>
            <option value="agent_inferred">inferred</option>
          </select>
          <select
            className="input min-w-0 flex-1 sm:w-auto sm:flex-none"
            aria-label="visibility"
            value={visibilityFilter}
            onChange={(e) =>
              setVisibilityFilter(e.target.value as MemoryVisibility | "suggested" | "all")
            }
          >
            <option value="all">private and public</option>
            <option value="private">private</option>
            <option value="suggested">suggested public</option>
            <option value="public">public</option>
          </select>
          <span className="ml-auto text-[13px]" style={{ color: "var(--color-body)" }}>
            export:{" "}
            <button
              type="button"
              className="underline"
              onClick={() => download(`memory-${id}.json`, "application/json", JSON.stringify(entries, null, 2))}
              title="Every active memory, as JSON"
            >
              JSON
            </button>
            {" · "}
            <button
              type="button"
              className="underline"
              onClick={() => download(`memory-${id}.md`, "text/markdown", asMarkdown(entries))}
              title="Every active memory, as Markdown"
            >
              Markdown
            </button>
          </span>
          </div>
        </div>
      )}
      <details className="mb-6 max-w-2xl text-sm" style={{ color: "var(--color-body)" }}>
        <summary className="cursor-pointer" style={{ color: "var(--color-label)" }}>
          who sees what: private and public
        </summary>
        <p className="mt-2" role="note">
          A private memory is in the agent&apos;s prompt in your own private chats only;
          elsewhere the agent reaches it only by searching memory, which waits for your
          review. A public one is in its prompt in every chat, other people&apos;s and
          groups&apos; too: your name, how to address you, your language. Everything the
          agent saves is private; in your own private chats it may suggest that one be
          public, and only you make it public, here. When the agent changes a public memory,
          the new text is private again until you approve it. Making one private again stops it being shown
          from then on; what others already read cannot be taken back.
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
            color: "var(--color-ruby)",
            borderColor: "rgba(234, 34, 97, 0.3)",
          }}
        >
          {error}
        </div>
      )}

      {forgetError && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{
            color: "var(--color-ruby)",
            borderColor: "rgba(234, 34, 97, 0.3)",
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
          loading…
        </div>
      )}

      {entries !== null && uninitialised && (
        <div className="card-elevated text-center" style={{ padding: "32px 24px" }}>
          <p className="mb-1" style={{ fontSize: 15, fontWeight: 600 }}>no memory yet</p>
          <p className="mx-auto text-sm" style={{ color: "var(--color-body)", maxWidth: "46ch", lineHeight: 1.5 }}>
            Start the agent and talk to it; what it keeps shows here.
          </p>
        </div>
      )}

      {entries !== null && !uninitialised && entries.length === 0 && (
        <div className="card-elevated text-center" style={{ padding: "32px 24px" }}>
          <p className="mb-1" style={{ fontSize: 15, fontWeight: 600 }}>no memory yet</p>
          <p className="mx-auto text-sm" style={{ color: "var(--color-body)", maxWidth: "46ch", lineHeight: 1.5 }}>
            Tell the agent something to remember, or add one here.
          </p>
        </div>
      )}

      {entries !== null && !uninitialised && entries.length > 0 && shown.length === 0 && (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          Nothing matches.
        </p>
      )}

      {entries !== null && !uninitialised && shown.length > 0 && (
        <div className="grid gap-8">
          {KIND_ORDER.map((kind) => {
            const rows = grouped[kind] ?? [];
            if (rows.length === 0) return null;
            return (
              <section key={kind}>
                <h2 className="display-h3 mb-1">{KIND_LABEL[kind]}</h2>
                <p
                  className="mb-3 text-sm"
                  style={{ color: "var(--color-body)" }}
                >
                  {KIND_HINT[kind]}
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
                            {lifetime(e)}
                          </p>
                        </div>
                        <div className="shrink-0 text-right text-xs">
                          <SourcePill source={e.source} />
                          <button
                            type="button"
                            role="switch"
                            aria-checked={e.visibility === "public"}
                            aria-label={`public: ${e.key}`}
                            onClick={() => onSwitch(e)}
                            disabled={pendingSwitch === e.key}
                            className="pill ml-1 disabled:opacity-40"
                            title={
                              e.visibility === "public"
                                ? "Public: in the prompt of every chat, other people's and groups' too. Click to make it private."
                                : "Private: in your own private chats only. Click to make it public, for anyone who talks to the agent."
                            }
                            style={
                              e.visibility === "public"
                                ? { background: "rgba(234, 179, 8, 0.15)", color: "var(--color-warning-text)" }
                                : { background: "rgba(100, 116, 141, 0.1)", color: "var(--color-body)" }
                            }
                          >
                            {pendingSwitch === e.key
                              ? "switching…"
                              : e.visibility === "private" && e.suggested_public
                                ? "suggested public: make public"
                                : e.visibility}
                          </button>
                          <p
                            className="mt-1 font-mono"
                            style={{ color: "var(--color-body)" }}
                          >
                            cited {e.recall_count}×
                          </p>
                          <button
                            type="button"
                            onClick={() => onForget(e.key)}
                            disabled={pendingForget === e.key}
                            className="mt-2 text-xs underline disabled:opacity-40"
                            style={{ color: "var(--color-ruby)" }}
                            title="Soft-archive this row. The agent stops seeing it; the audit chain remains."
                          >
                            {pendingForget === e.key ? "forgetting…" : "forget"}
                          </button>
                          <button
                            type="button"
                            onClick={() => setEditing(e.key)}
                            className="mt-2 ml-3 text-xs underline"
                            style={{ color: "var(--color-purple)" }}
                            title="Change its text, kind or how long it is kept. The old version is kept in the audit chain."
                          >
                            edit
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

/** A pass's changes, in words. */
function changeCount(n: number): string {
  return n === 0 ? "nothing changed" : `${n} ${n === 1 ? "change" : "changes"}`;
}

/** How long ago `iso` was, for the dreaming tile. */
function dreamingAgo(iso: string): string {
  const minutes = Math.round((Date.now() - new Date(iso).getTime()) / 60000);
  if (minutes < 60) return `${Math.max(minutes, 1)} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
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
    <section aria-label="topic pages">
      <div className="mb-2 flex flex-wrap items-center gap-2">
        <input
          type="search"
          className="input min-w-0"
          style={{ flex: "1 1 240px" }}
          placeholder="search pages"
          aria-label="search pages"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <button type="button" className="btn-primary" onClick={() => openPage("")}>
          new page
        </button>
      </div>
      <details className="mb-6 max-w-2xl text-sm" style={{ color: "var(--color-body)" }}>
        <summary className="cursor-pointer" style={{ color: "var(--color-label)" }}>
          what a topic page is
        </summary>
        <p className="mt-2">
          What needs more room than a fact: a project&apos;s state, how a setup works, what was decided
          and why. One page a topic, linked with [[name]]. The index of them is in the agent&apos;s
          prompt in your own private chats; a page itself is read when needed. What you write here
          counts as yours, and a dreaming pass leaves it as it is.
        </p>
      </details>
      {headsError && heads === null ? (
        <p className="text-sm" role="alert" style={{ color: "var(--color-body)" }}>
          {headsError}
        </p>
      ) : heads === null ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          loading…
        </p>
      ) : heads.length === 0 ? (
        <div className="card-elevated px-6 py-12 text-center sm:px-8">
          <p className="display-h3 mb-2">no pages yet</p>
          <p style={{ color: "var(--color-body)" }}>
            The agent writes one when you tell it something worth keeping at length. You can write
            one here too.
          </p>
        </div>
      ) : shown.length === 0 ? (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          Nothing matches.
        </p>
      ) : (
        <div className="grid gap-5" style={{ gridTemplateColumns: "minmax(0, 1fr)" }}>
          {domains.map((domain) => (
            <div key={domain || "-"} className="min-w-0">
              <h2 className="mb-2 text-[13px] font-medium" style={{ color: "var(--color-label)" }}>
                {domain || "other"}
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
                        {new Date(h.updated_at).toLocaleDateString(undefined, { day: "numeric", month: "short" })}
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

/** A time, to the minute. */
function when(iso: string): string {
  return new Date(iso).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/** Why a read of pages failed, in words. */
function unreadable(e: unknown): string {
  if (e instanceof ApiError && e.status === 409) return "Start the agent to read or write its pages.";
  if (e instanceof ApiError && e.status === 404) return "There is no page of that name.";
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
        (e: unknown): [PageView | null, string | null] => [null, unreadable(e)],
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
        setError("A page has that name already, or the agent is stopped.");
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
          setError(
            "The agent wrote this page while you edited it. Your text is still here: save again to put it over the agent's, which is kept with the earlier versions, or cancel to read the agent's.",
          );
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
        title: "Forget this page?",
        body: `"${page.title}" goes from the agent's pages. Its last version is kept in its history.`,
        action: "forget",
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
      setError(unreadable(e));
    } finally {
      setBusy(false);
    }
  }

  const versions = view?.versions ?? [];
  const title = slug === "" ? "new page" : (page?.title ?? (loading ? "" : (slug ?? "")));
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
              edit
            </button>
            <button type="button" className="btn-word-danger" onClick={() => void forget()} disabled={busy}>
              forget
            </button>
          </span>
        ) : draft ? (
          "your draft stays here until you save or cancel it"
        ) : undefined
      }
    >
      {error && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {loading && !draft && (
        <p className="text-sm" style={{ color: "var(--color-body)" }}>
          loading…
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
              name
              <input
                className="input font-mono"
                value={draft.slug}
                onChange={(e) => keep("", { ...draft, slug: e.target.value })}
                placeholder="kestrel-hosting"
                pattern="[a-z0-9]([a-z0-9-]*[a-z0-9])?"
                maxLength={64}
                required
              />
              <span className="text-xs" style={{ color: "var(--color-body)" }}>
                lower-case letters, digits and -; other pages link to it as [[name]]
              </span>
            </label>
          )}
          <label className="grid gap-1 text-sm">
            title
            <input
              className="input"
              value={draft.title}
              maxLength={120}
              required
              onChange={(e) => keep(slug ?? "", { ...draft, title: e.target.value })}
            />
          </label>
          <label className="grid gap-1 text-sm">
            summary
            <input
              className="input"
              value={draft.summary}
              maxLength={300}
              required
              onChange={(e) => keep(slug ?? "", { ...draft, summary: e.target.value })}
            />
            <span className="text-xs" style={{ color: "var(--color-body)" }}>
              one sentence: the index shows it
            </span>
          </label>
          <label className="grid gap-1 text-sm">
            domain
            <input
              className="input"
              value={draft.domain}
              maxLength={60}
              placeholder="projects"
              onChange={(e) => keep(slug ?? "", { ...draft, domain: e.target.value })}
            />
          </label>
          <label className="grid gap-1 text-sm">
            page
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
              {busy ? "saving…" : "save"}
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
              cancel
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
              This page was forgotten. Edit from one of its earlier versions to bring it back.
            </p>
          )}
          {view.linked_from.length > 0 && (
            <div className="text-sm">
              <span style={{ color: "var(--color-label)" }}>linked from </span>
              {view.linked_from.map((s, i) => (
                <span key={s}>
                  {i > 0 ? ", " : ""}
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
              <summary style={{ color: "var(--color-label)" }}>earlier versions ({versions.length})</summary>
              <ul className="mt-3 grid gap-3">
                {versions.map((v) => (
                  <li key={v.id} className="card px-3 py-2">
                    <div className="flex flex-wrap items-center gap-2 text-xs" style={{ color: "var(--color-body)" }}>
                      <span>
                        written {when(v.written_at)}
                        {v.set_by_owner ? " by you" : " by the agent"}, {v.ended_by} {when(v.ended_at)}
                      </span>
                      <button
                        type="button"
                        className="ml-auto underline"
                        style={{ color: "var(--color-purple)" }}
                        onClick={() => edit(v)}
                      >
                        edit from this version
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
              [[{page.slug}]] · last written {when(page.updated_at)}
              {page.set_by_owner ? " by you" : " by the agent"}
            </p>
          )}
        </div>
      ) : null}
    </Sheet>
  );
}

/** How long `e` is kept, in words. */
function lifetime(e: MemoryEntry): string {
  if (e.ttl_days === null) return "kept until forgotten";
  if (e.visibility === "public") return "kept until forgotten while public";
  return `forgotten after ${e.ttl_days} day${e.ttl_days === 1 ? "" : "s"} unused`;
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
      setError("Keep it for 1 to 3650 days.");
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
          placeholder="key, e.g. user.editor (optional)"
          aria-label="key"
          maxLength={MAX_KEY_CHARS}
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
      )}
      <textarea
        className="input min-h-20 text-sm"
        placeholder="what the agent should remember"
        aria-label="memory"
        value={value}
        onChange={(e) => setValue(e.target.value)}
        autoFocus
      />
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <select
          className="input w-auto"
          aria-label="kind"
          value={kind}
          onChange={(e) => setKind(e.target.value as MemoryKind)}
        >
          {KIND_ORDER.map((k) => (
            <option key={k} value={k}>
              {KIND_LABEL[k]}
            </option>
          ))}
        </select>
        <select
          className="input w-auto"
          aria-label="kept for"
          value={mode}
          onChange={(e) => setMode(e.target.value as typeof mode)}
        >
          <option value="kind_default">kept as long as its kind keeps it</option>
          <option value="never">kept until forgotten</option>
          <option value="days">forgotten after days unused…</option>
        </select>
        {mode === "days" && (
          <input
            type="number"
            className="input w-24"
            aria-label="days"
            min={1}
            max={3650}
            value={days}
            onChange={(e) => setDays(e.target.value)}
          />
        )}
      </div>
      {error && (
        <p className="text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <button type="button" className="btn-ghost" onClick={onCancel}>
          cancel
        </button>
        <button type="submit" className="btn-primary" disabled={saving || !value.trim()}>
          {saving ? "saving…" : "save"}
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

function asMarkdown(entries: MemoryEntry[]): string {
  const grouped = groupByKind(entries);
  let out = "# Memory\n";
  for (const kind of KIND_ORDER) {
    if (grouped[kind].length === 0) continue;
    out += `\n## ${KIND_LABEL[kind]}\n\n`;
    for (const e of grouped[kind]) {
      const who = e.source === "user_told" ? "you said" : "inferred";
      const shown = e.visibility === "private" && e.suggested_public ? "private, suggested public" : e.visibility;
      out += `- **${e.key}**: ${e.value.replace(/\n/g, " ")} (${who}; ${shown}; ${lifetime(e)})\n`;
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
  if (source === "user_told") {
    return (
      <span
        className="pill"
        title="you said this directly"
        style={{
          background: "rgba(83, 58, 253, 0.1)",
          color: "var(--color-purple)",
        }}
      >
        you said
      </span>
    );
  }
  return (
    <span
      className="pill"
      title="the agent inferred this from context"
      style={{
        background: "rgba(100, 116, 141, 0.1)",
        color: "var(--color-body)",
      }}
    >
      inferred
    </span>
  );
}
