"use client";

/**
 * `/team/audit?id=` — admin-only audit log viewer (spec §10.3).
 *
 * Pagination is `before=<rfc3339>` cursor-style — older pages hang off
 * the oldest visible row. Filters (action prefix, agent, user) compose
 * with AND. Spec §10.3 promises "JSON via API; CSV is jq user-side";
 * we render JSON inline.
 */

import { useEffect, useRef, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { useSearchParams } from "next/navigation";
import { ApiError, type AuditEntryView } from "@/lib/api";
import { signedOut } from "@/lib/login";
import { SkeletonList } from "@/components/SkeletonList";

const ACTION_PREFIXES = [
  "(all)",
  "agent.",
  "credential.",
  "team.",
  "member.",
  "role.",
  "memory.",
  "skill.",
  "team_credential.",
];

export default function TeamAuditPage() {
  const id = useSearchParams().get("id") ?? "";
  return <TeamAudit key={id} id={id} />;
}

function TeamAudit({ id }: { id: string }) {
  const t = useTranslations("team.audit");
  const format = useFormatter();
  const [entries, setEntries] = useState<AuditEntryView[]>([]);
  const [nextBefore, setNextBefore] = useState<string | null>(null);
  // True while the first page for the current filter loads.
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  // The gateway refused: said in the dashboard's language as it is now.
  const [denied, setDenied] = useState(false);
  const [actionFilter, setActionFilter] = useState<string>("(all)");
  // Note: the gateway's filter builder takes optional `action_prefix`,
  // `user_id`, `agent_id`, `before`, `limit`. Rather than rebuilding
  // a typed query layer, we POST the filter via a manual fetch when
  // the prefix changes (the lib client only exposes `(before,limit)`).
  // Promote to `lib/api.ts` when a third caller appears.


  // Bumped on every filter change, so an older page requested under the
  // previous filter is dropped when it arrives.
  const generation = useRef(0);

  async function loadMore() {
    if (!nextBefore || loading) return;
    const started = generation.current;
    setLoading(true);
    try {
      const res = await fetchPage(id, {
        actionPrefix: prefixOrEmpty(actionFilter),
        before: nextBefore,
      });
      if (started !== generation.current) return;
      setEntries((prev) => [...prev, ...res.entries]);
      setNextBefore(res.next_before);
    } catch (e) {
      if (started === generation.current) setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (started === generation.current) setLoading(false);
    }
  }

  useEffect(() => {
    let cancelled = false;
    fetchPage(id, { actionPrefix: prefixOrEmpty(actionFilter) }).then(
      (res) => {
        if (cancelled) return;
        setEntries(res.entries);
        setNextBefore(res.next_before);
        setError(null);
        setDenied(false);
        setLoading(false);
      },
      (e) => {
        if (cancelled) return;
        if (e instanceof ApiError && e.status === 403) {
          setError(null);
          setDenied(true);
        } else {
          setError(e instanceof Error ? e.message : String(e));
        }
        setLoading(false);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [id, actionFilter]);

  return (
    <div className="grid gap-4">
      {(error || denied) && (
        <div
          className="card px-4 py-3 text-sm"
          style={{
            color: "var(--color-ruby)",
            borderColor: "rgba(234, 34, 97, 0.3)",
          }}
        >
          {error ?? t("notAdmin")}
        </div>
      )}

      <div className="flex items-center gap-2">
        <span className="text-xs uppercase tracking-wider" style={{ color: "var(--color-body)" }}>
          {t("filter")}
        </span>
        <select
          value={actionFilter}
          onChange={(e) => {
            generation.current += 1;
            setLoading(true);
            setActionFilter(e.target.value);
          }}
          className="bg-transparent text-sm"
          style={{ borderBottom: "1px solid var(--color-border-default)" }}
        >
          {ACTION_PREFIXES.map((p) => (
            <option key={p} value={p}>
              {p === "(all)" ? t("all") : p}
            </option>
          ))}
        </select>
      </div>

      {entries.length === 0 && loading ? (
        <SkeletonList />
      ) : entries.length === 0 ? (
        <p className="card px-4 py-6 text-sm" style={{ color: "var(--color-body)" }}>
          {t("noEntries")}
        </p>
      ) : (
        <ul className="grid gap-2">
          {entries.map((e) => (
            <li key={e.id} className="card px-4 py-3">
              <div className="flex items-center justify-between gap-3">
                <div>
                  <span
                    className="font-mono text-sm"
                    style={{ color: "var(--color-purple)" }}
                  >
                    {e.action}
                  </span>
                  <span
                    className="ml-3 text-xs"
                    style={{ color: "var(--color-body)" }}
                  >
                    {e.agent_id
                      ? t("byAgent", { user: e.user_id.slice(0, 8), agent: e.agent_id.slice(0, 8) })
                      : t("by", { user: e.user_id.slice(0, 8) })}
                  </span>
                </div>
                <span
                  className="text-xs font-mono"
                  style={{ color: "var(--color-body)" }}
                >
                  {format.dateTime(new Date(e.created_at), {
                    timeZone: "UTC",
                    year: "numeric",
                    month: "short",
                    day: "2-digit",
                    hour: "2-digit",
                    minute: "2-digit",
                    second: "2-digit",
                    hourCycle: "h23",
                  })}
                </span>
              </div>
              {Object.keys(e.details).length > 0 && (
                <details className="mt-2">
                  <summary
                    className="cursor-pointer text-xs"
                    style={{ color: "var(--color-body)" }}
                  >
                    {t("details")}
                  </summary>
                  <pre
                    className="mt-1 overflow-x-auto text-xs leading-relaxed"
                    style={{
                      background: "rgba(100, 116, 141, 0.05)",
                      padding: "8px",
                      borderRadius: "4px",
                    }}
                  >
                    {JSON.stringify(e.details, null, 2)}
                  </pre>
                </details>
              )}
            </li>
          ))}
        </ul>
      )}

      {nextBefore && (
        <button
          type="button"
          onClick={loadMore}
          disabled={loading}
          className="btn-ghost mx-auto"
        >
          {loading ? t("loading") : t("loadOlder")}
        </button>
      )}
    </div>
  );
}

function prefixOrEmpty(p: string): string | undefined {
  return p === "(all)" ? undefined : p;
}

async function fetchPage(
  teamId: string,
  opts: { actionPrefix?: string; before?: string },
): Promise<{ entries: AuditEntryView[]; next_before: string | null }> {
  const q = new URLSearchParams();
  if (opts.actionPrefix) q.set("action_prefix", opts.actionPrefix);
  if (opts.before) q.set("before", opts.before);
  q.set("limit", "100");
  const res = await fetch(`/api/teams/${teamId}/audit-log?${q.toString()}`, {
    cache: "no-store",
  });
  if (!res.ok) {
    signedOut(res);
    throw new ApiError(res.status, await res.text());
  }
  return res.json();
}
