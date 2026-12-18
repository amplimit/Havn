"use client";

import { useCallback, useEffect, useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { Pin } from "lucide-react";
import { useTranslations } from "use-intl";
import { confirmed } from "@/components/Confirm";
import { InstallSkills, SkillHash } from "@/components/InstallSkills";
import {
  ApiError,
  api,
  type CuratorReportFile,
  type SkillListResponse,
  type SkillView,
} from "@/lib/api";

/**
 * `/agent/skills?id=` — installing and removing skills, and a view of:
 *   - what skills the agent has installed, and those every agent is given;
 *   - what the curator has consolidated / archived (its `.curator/`
 *     report log).
 *
 * Skill rows come from the running agent, which reads its own agent.db;
 * curator reports are read from its workspace.
 * Pin/unpin and skill_manage CRUD live on the agent socket — surfaced
 * here once the dashboard-write proto frames land.
 */
export default function SkillsPage() {
  const id = useSearchParams().get("id") ?? "";
  return <Skills key={id} id={id} />;
}

function Skills({ id }: { id: string }) {
  const t = useTranslations("agentSkills");
  const [active, setActive] = useState<SkillView[] | null>(null);
  const [archived, setArchived] = useState<SkillView[]>([]);
  const [problems, setProblems] = useState<SkillListResponse["problems"]>([]);
  const [uninitialised, setUninitialised] = useState(false);
  const [reports, setReports] = useState<CuratorReportFile[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [pendingPin, setPendingPin] = useState<string | null>(null);
  const [pinError, setPinError] = useState<string | null>(null);

  // Until it is told, as it is where the agent cannot be asked.
  const [installs, setInstalls] = useState(true);
  const [removing, setRemoving] = useState<string | null>(null);

  const load = useCallback(async () => {
    // Curator reports are files and stay readable while the agent is
    // stopped; the skill list needs the running agent (409 otherwise).
    const [s, r] = await Promise.allSettled([
      api.skills.list(id),
      api.skills.curatorReports(id),
    ]);
    if (r.status === "fulfilled") setReports(r.value.reports);
    if (s.status === "rejected") throw s.reason;
    setActive(s.value.active);
    setArchived(s.value.archived);
    setProblems(s.value.problems);
    setInstalls(s.value.installs);
    setUninitialised(s.value.uninitialised);
    setError(null);
  }, [id]);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        await load();
      } catch (e) {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [load]);

  async function togglePin(name: string, currentlyPinned: boolean) {
    setPendingPin(name);
    setPinError(null);
    try {
      if (currentlyPinned) {
        await api.skills.unpin(id, name);
      } else {
        await api.skills.pin(id, name);
      }
      await load();
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        setPinError(t("pinStopped"));
      } else {
        setPinError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setPendingPin(null);
    }
  }

  async function remove(dir: string) {
    const sure = await confirmed({
      title: t("remove.title"),
      body: t("remove.body", { dir }),
      action: t("remove.action"),
      danger: true,
    });
    if (!sure) return;
    setPinError(null);
    setRemoving(dir);
    try {
      await api.skills.remove(id, dir);
      await load();
    } catch (e) {
      setPinError(e instanceof Error ? e.message : String(e));
    } finally {
      setRemoving(null);
    }
  }

  return (
    <div className="mx-auto max-w-5xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <Link
          href={`/agent?id=${id}`}
          className="mb-2 inline-block text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("back")}
        </Link>
        <h1 className="display-h1">{t("title")}</h1>
        <p
          className="mt-2 max-w-2xl"
          style={{ color: "var(--color-body)", fontSize: 18, lineHeight: 1.4 }}
        >
          {t("intro")}
        </p>
      </header>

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

      {pinError && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{
            color: "var(--color-danger)",
            borderColor: "var(--color-danger-border)",
          }}
        >
          {pinError}
        </div>
      )}

      {/* Its files are all it takes: the agent need not run. */}
      {installs && <InstallSkills agentId={id} onInstalled={() => void load().catch(() => {})} />}

      {active === null && !error && (
        <div
          className="card px-4 py-6 text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("loading")}
        </div>
      )}

      {active !== null && uninitialised && (
        <div className="card-elevated px-6 py-12 text-center sm:px-8">
          <p className="display-h3 mb-2">{t("neverStarted.title")}</p>
          <p style={{ color: "var(--color-body)" }}>
            {t("neverStarted.body")}
          </p>
        </div>
      )}

      {active !== null && !uninitialised && (
        <>
          {problems.length > 0 && (
            <section className="mb-10">
              <h2 className="display-h3 mb-3">
                {t.rich("problems.heading", { count: String(problems.length), muted })}
              </h2>
              <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
                {t("problems.body")}
              </p>
              <ul className="grid gap-2">
                {problems.map((p) => (
                  <li key={p.dir} className="card px-4 py-3">
                    <code className="font-mono text-xs" style={{ color: "var(--color-body)" }}>
                      {p.dir ? `skills/${p.dir}/` : "skills/"}
                    </code>
                    <p className="mt-1 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
                      {p.error}
                    </p>
                    {p.sha256 && <SkillHash sha256={p.sha256} />}
                    {installs && p.dir && (
                      <div className="text-xs font-mono">
                        <RemoveButton name={p.dir} busy={removing !== null} onClick={() => void remove(p.dir)} />
                      </div>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          )}

          <section className="mb-10">
            <h2 className="display-h3 mb-3">
              {t.rich("active.heading", { count: String(active.length), muted })}
            </h2>
            {active.length === 0 ? (
              <p style={{ color: "var(--color-body)" }}>
                {t("active.empty")}
              </p>
            ) : (
              <ul className="grid gap-2">
                {active.map((s) => (
                  <li key={s.name} className="card px-4 py-3">
                    <div className="flex items-start justify-between gap-4">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <code
                            className="font-mono text-xs"
                            style={{ color: "var(--color-body)" }}
                          >
                            {s.name}
                          </code>
                          <SourcePill source={s.source} />
                          {s.pinned && <PinPill />}
                        </div>
                        <p className="mt-1 text-sm">{s.description}</p>
                        {s.sha256 && <SkillHash sha256={s.sha256} />}
                      </div>
                      <div
                        className="shrink-0 text-right text-xs font-mono"
                        style={{ color: "var(--color-body)" }}
                      >
                        {t("active.used", { count: String(s.use_count) })}
                        {s.last_used_at && (
                          <p>{t("active.lastUsed", { date: formatDate(s.last_used_at) })}</p>
                        )}
                        {s.source === "workspace" && (
                          <button
                            type="button"
                            onClick={() => togglePin(s.name, s.pinned)}
                            disabled={pendingPin === s.name}
                            className="mt-2 underline disabled:opacity-40"
                            style={{ color: "var(--color-purple)" }}
                            title={
                              s.pinned
                                ? t("active.unpinTitle")
                                : t("active.pinTitle")
                            }
                          >
                            {pendingPin === s.name
                              ? "…"
                              : s.pinned
                                ? t("active.unpin")
                                : t("active.pin")}
                          </button>
                        )}
                        {installs && s.source === "workspace" && s.dir && (
                          <RemoveButton name={s.name} busy={removing !== null} onClick={() => void remove(s.dir!)} />
                        )}
                      </div>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>

          {archived.length > 0 && (
            <section className="mb-10">
              <h2 className="display-h3 mb-3">
                {t.rich("archived.heading", { count: String(archived.length), muted })}
              </h2>
              <p
                className="mb-3 text-sm"
                style={{ color: "var(--color-body)" }}
              >
                {t.rich("archived.body", {
                  code: (chunks) => <code className="mx-1 font-mono">{chunks}</code>,
                })}
              </p>
              <ul className="grid gap-2">
                {archived.map((s) => (
                  <li
                    key={s.name}
                    className="card px-4 py-3"
                    style={{ opacity: 0.65 }}
                  >
                    <div className="flex items-center gap-2">
                      <code
                        className="font-mono text-xs"
                        style={{ color: "var(--color-body)" }}
                      >
                        {s.name}
                      </code>
                      <SourcePill source={s.source} />
                    </div>
                    <p className="mt-1 text-sm">{s.description}</p>
                  </li>
                ))}
              </ul>
            </section>
          )}

          <section>
            <h2 className="display-h3 mb-3">
              {t.rich("curator.heading", { count: String(reports.length), muted })}
            </h2>
            {reports.length === 0 ? (
              <p style={{ color: "var(--color-body)" }}>
                {t("curator.empty")}
              </p>
            ) : (
              <div className="grid gap-4">
                {reports.map((r) => (
                  <details key={r.name} className="card px-4 py-3">
                    <summary className="cursor-pointer">
                      <span className="font-mono text-sm">{r.name}</span>
                      <span
                        className="ml-3 text-xs"
                        style={{ color: "var(--color-body)" }}
                      >
                        {t("curator.size", { size: String(r.size_bytes) })}
                      </span>
                    </summary>
                    <pre
                      className="mt-3 overflow-x-auto whitespace-pre-wrap text-xs leading-relaxed"
                      style={{
                        background: "var(--color-neutral-wash)",
                        padding: "12px",
                        borderRadius: "4px",
                      }}
                    >
                      {r.body}
                    </pre>
                  </details>
                ))}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}

function RemoveButton({ name, busy, onClick }: { name: string; busy: boolean; onClick: () => void }) {
  const t = useTranslations("agentSkills");
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={busy}
      aria-label={t("remove.labelOf", { name })}
      className="mt-2 block underline disabled:opacity-40 sm:ml-auto"
      style={{ color: "var(--color-danger)" }}
    >
      {t("remove.label")}
    </button>
  );
}

/** The count beside a section's heading. */
function muted(chunks: React.ReactNode) {
  return <span style={{ color: "var(--color-body)" }}>{chunks}</span>;
}

function SourcePill({ source }: { source: SkillView["source"] }) {
  const t = useTranslations("agentSkills");
  if (source === "bundled") {
    return (
      <span
        className="pill"
        title={t("sources.bundledTitle")}
        style={{
          background: "var(--color-neutral-tint)",
          color: "var(--color-body)",
        }}
      >
        {t("sources.bundled")}
      </span>
    );
  }
  return (
    <span
      className="pill"
      title={t("sources.workspaceTitle")}
      style={{
        background: "var(--color-purple-tint-strong)",
        color: "var(--color-purple)",
      }}
    >
      {t("sources.workspace")}
    </span>
  );
}

function PinPill() {
  const t = useTranslations("agentSkills");
  return (
    <span
      className="pill"
      title={t("pinnedTitle")}
      style={{
        background: "var(--color-success-tint)",
        color: "var(--color-success-text)",
      }}
    >
      <Pin size={12} className="shrink-0" aria-hidden="true" />
      {t("pinned")}
    </span>
  );
}

function formatDate(iso: string): string {
  try {
    return new Date(iso).toISOString().slice(0, 10);
  } catch {
    return iso;
  }
}
