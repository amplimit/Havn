"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { Globe, Lock } from "lucide-react";
import { useTranslations } from "use-intl";
import {
  api,
  isSearchCredential,
  LLM_PROVIDERS,
  SEARCH_PROVIDERS,
  type CredentialView,
  type ModelEndpoint,
  type SearchStatus,
} from "@/lib/api";
import { SkeletonList } from "@/components/SkeletonList";
import { confirmed } from "@/components/Confirm";

export default function CredentialsPage() {
  const t = useTranslations("credentials");
  const [creds, setCreds] = useState<CredentialView[] | null>(null);
  // Null until loaded, and when the gateway predates GET /search.
  const [search, setSearch] = useState<SearchStatus | null>(null);
  const [endpoints, setEndpoints] = useState<ModelEndpoint[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Form state.
  const [provider, setProvider] = useState("anthropic");
  const [apiKey, setApiKey] = useState("");
  const [priority, setPriority] = useState(10);
  const [maxTokensPerDay, setMaxTokensPerDay] = useState<string>(""); // empty = unlimited
  const searchKey = isSearchCredential(provider);

  async function reload() {
    try {
      setCreds(await api.credentials.list());
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    setSearch(await api.search.get().catch(() => null));
  }

  useEffect(() => {
    let cancelled = false;
    api.credentials.list().then(
      (c) => {
        if (cancelled) return;
        setCreds(c);
        setError(null);
      },
      (e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    api.search.get().then(
      (s) => {
        if (!cancelled) setSearch(s);
      },
      () => {},
    );
    api.models.get().then(
      (m) => {
        // Claude Code signs in on its own: no key is added for it.
        if (!cancelled) setEndpoints((m.endpoints ?? []).filter((e) => e.api !== "claude-cli"));
      },
      () => {},
    );
    return () => {
      cancelled = true;
    };
  }, []);

  async function onAdd(e: React.FormEvent) {
    e.preventDefault();
    const limits: Record<string, unknown> = {};
    // Token caps apply to model calls only.
    if (!searchKey && maxTokensPerDay.trim()) {
      const n = Number(maxTokensPerDay);
      if (!Number.isInteger(n) || n <= 0) {
        setError(t("add.capInvalid"));
        return;
      }
      limits.max_tokens_per_day = n;
    }
    setBusy(true);
    setError(null);
    try {
      await api.credentials.create(provider.trim(), apiKey.trim(), priority, limits);
      setApiKey("");
      setMaxTokensPerDay("");
      await reload();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function onDelete(id: string) {
    if (
      !(await confirmed({
        title: t("confirmDelete.title"),
        body: t("confirmDelete.body"),
        action: t("confirmDelete.action"),
        danger: true,
      }))
    )
      return;
    try {
      await api.credentials.delete(id);
      await reload();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p className="mt-2" style={{ color: "var(--color-body)", fontSize: 18 }}>
          {t("intro")}
        </p>
        <p className="mt-2 max-w-3xl text-sm" style={{ color: "var(--color-body)" }}>
          {t.rich("yours", {
            link: (chunks) => (
              <Link href="/teams" className="underline" style={{ color: "var(--color-purple)" }}>
                {chunks}
              </Link>
            ),
          })}
        </p>
        <div
          className="mt-3 inline-flex items-center gap-2 rounded px-3 py-1.5 text-sm"
          style={{
            background: "var(--color-purple-tint)",
            color: "var(--color-purple)",
            border: "1px solid var(--color-border-soft-purple)",
          }}
          title={t("encryptedTitle")}
        >
          <Lock size={14} className="shrink-0" aria-hidden="true" />
          {t("encrypted")}
        </div>
      </header>

      {search && <SearchNote status={search} />}

      {error && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{ color: "var(--color-danger)", borderColor: "var(--color-danger-border)" }}
        >
          {error}
        </div>
      )}

      <div className="card-elevated mb-8 p-6">
        <h2 className="display-h3 mb-4">{t("add.title")}</h2>
        <form onSubmit={onAdd} className="grid grid-cols-1 gap-4 md:grid-cols-4">
          <div className="md:col-span-1">
            <label className="label" htmlFor="provider">{t("add.provider")}</label>
            <select
              id="provider"
              value={provider}
              onChange={(e) => setProvider(e.target.value)}
              className="input"
            >
              <optgroup label="LLM">
                {LLM_PROVIDERS.map((p) => (
                  <option key={p} value={p}>
                    {p}
                  </option>
                ))}
              </optgroup>
              {endpoints.length > 0 && (
                <optgroup label={t("add.groupEndpoints")}>
                  {/* Stored as llm:<name>, the only name the gateway looks it up by. */}
                  {endpoints.map((e) => (
                    <option key={e.name} value={`llm:${e.name}`}>
                      {e.name}
                    </option>
                  ))}
                </optgroup>
              )}
              <optgroup label={t("add.groupSearch")}>
                {SEARCH_PROVIDERS.map((p) => (
                  <option key={p} value={`search:${p}`}>
                    {p}
                  </option>
                ))}
              </optgroup>
            </select>
          </div>
          <div className="md:col-span-2">
            <label className="label" htmlFor="apikey">{t("add.apiKey")}</label>
            <input
              id="apikey"
              type="password"
              required
              autoComplete="off"
              spellCheck={false}
              placeholder={searchKey ? t("add.searchPlaceholder") : "sk-…"}
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              className="input font-mono"
            />
          </div>
          <div>
            <label className="label" htmlFor="priority">{t("add.priority")}</label>
            <input
              id="priority"
              type="number"
              min={0}
              max={1000}
              value={priority}
              onChange={(e) => setPriority(Number(e.target.value))}
              className="input tabular"
            />
          </div>
          {!searchKey && (
          <div className="md:col-span-2">
            <label className="label" htmlFor="cap">{t("add.cap")}</label>
            <input
              id="cap"
              type="number"
              min={1}
              step={1}
              placeholder="1000000"
              value={maxTokensPerDay}
              onChange={(e) => setMaxTokensPerDay(e.target.value)}
              className="input tabular"
            />
            <p className="mt-1.5 text-xs" style={{ color: "var(--color-body)" }}>
              {t("add.capHint")}
            </p>
          </div>
          )}
          <div className={`flex items-end justify-end ${searchKey ? "md:col-span-4" : "md:col-span-2"}`}>
            <button
              type="submit"
              className="btn-primary"
              disabled={busy || !apiKey.trim()}
            >
              {busy ? t("add.saving") : t("add.submit")}
            </button>
          </div>
        </form>
      </div>

      <h2 className="display-h2 mb-4">{t("configured", { count: String(creds?.length ?? "…") })}</h2>

      {creds === null && !error && (
        <SkeletonList />
      )}

      {creds?.length === 0 && (
        <div
          className="card px-5 py-10 text-center"
          style={{ color: "var(--color-body)" }}
        >
          {t("empty")}
        </div>
      )}

      <ul className="grid gap-3">
        {creds?.map((c) => {
          // Only `max_tokens_per_day` is enforced; a `max_usd_per_day` left
          // by older dashboards is ignored by the gateway.
          const raw = c.limits?.max_tokens_per_day;
          const cap = typeof raw === "number" && raw > 0 ? raw : null;
          const usdCap = c.limits?.max_usd_per_day !== undefined;
          return (
            <li key={c.id} className="card flex flex-wrap items-center justify-between gap-3 px-5 py-4">
              <div className="min-w-[12rem] flex-1">
                <div className="flex items-center gap-3">
                  <span className="display-h3">{c.provider}</span>
                  <span className="pill pill-stopped tabular">{t("item.priority", { priority: c.priority })}</span>
                  {isSearchCredential(c.provider) ? (
                    <span className="pill pill-stopped">{t("item.webSearch")}</span>
                  ) : cap ? (
                    <span className="pill pill-running tabular">
                      {t("item.cap", { cap })}
                    </span>
                  ) : (
                    <span className="pill pill-stopped">{t("item.unlimited")}</span>
                  )}
                  {!c.enabled && <span className="pill pill-error">{t("item.disabled")}</span>}
                </div>
                <p
                  className="mt-1 font-mono text-xs"
                  style={{ color: "var(--color-body)" }}
                >
                  {c.id}
                </p>
                {usdCap && (
                  <p className="mt-1 text-xs" style={{ color: "var(--color-danger)" }}>
                    {t("item.usdCap")}
                  </p>
                )}
              </div>
              <button
                type="button"
                className="btn-danger"
                onClick={() => onDelete(c.id)}
              >
                {t("item.delete")}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

// Whether agents can search the web, and how to make them.
function SearchNote({ status }: { status: SearchStatus }) {
  const t = useTranslations("credentials");
  let text: string;
  if (status.backend === "openrouter") {
    text = t("search.openrouter");
  } else if (status.backend) {
    text = t("search.backend", { backend: status.backend });
  } else if (status.provider === "off") {
    text = t("search.off");
  } else {
    text = t(status.provider === "auto" ? "search.notSetUpAuto" : "search.notSetUp");
  }
  const ready = status.backend !== null;
  return (
    <div
      className="card mb-6 flex items-start gap-3 px-4 py-3 text-sm"
      style={{ color: "var(--color-body)" }}
      role="status"
    >
      <Globe
        size={16}
        className="mt-0.5 shrink-0"
        style={{ color: ready ? "var(--color-success-text)" : "var(--color-warning-text)" }}
        aria-hidden="true"
      />
      <p>{text}</p>
    </div>
  );
}
