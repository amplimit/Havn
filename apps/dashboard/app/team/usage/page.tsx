"use client";

/**
 * `/team/usage?id=` — token totals per member of the team's agents
 * and credentials (spec §10.3 "Resource Dashboard"; team admins only).
 * Spec §7.3 / v0.6: token counts only, no USD. Operators compute $ in
 * their own analytics from this data.
 *
 * Default window 30 days; the picker also offers 7 / 90 / 365.
 */

import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { useSearchParams } from "next/navigation";
import { api, type TeamUsageEntry } from "@/lib/api";

const WINDOWS: Array<{ days: number; label: "week" | "month" | "quarter" | "year" }> = [
  { days: 7, label: "week" },
  { days: 30, label: "month" },
  { days: 90, label: "quarter" },
  { days: 365, label: "year" },
];

export default function TeamUsagePage() {
  const id = useSearchParams().get("id") ?? "";
  return <TeamUsage key={id} id={id} />;
}

function TeamUsage({ id }: { id: string }) {
  const t = useTranslations("team.usage");
  const [days, setDays] = useState(30);
  const [entries, setEntries] = useState<TeamUsageEntry[] | null>(null);
  const [since, setSince] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const r = await api.teams.usage(id, days);
        if (!cancelled) {
          setEntries(r.entries);
          setSince(r.since);
        }
      } catch (e) {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [id, days]);

  const total = (entries ?? []).reduce(
    (acc, e) => ({
      tokens_in: acc.tokens_in + e.tokens_in,
      tokens_out: acc.tokens_out + e.tokens_out,
      call_count: acc.call_count + e.call_count,
    }),
    { tokens_in: 0, tokens_out: 0, call_count: 0 },
  );

  return (
    <div className="grid gap-6">
      {error && (
        <div
          className="card px-4 py-3 text-sm"
          style={{
            color: "var(--color-ruby)",
            borderColor: "rgba(234, 34, 97, 0.3)",
          }}
        >
          {error}
        </div>
      )}

      <div className="flex items-center gap-3">
        <span className="text-sm" style={{ color: "var(--color-body)" }}>
          {t("window")}
        </span>
        {WINDOWS.map((w) => (
          <button
            key={w.days}
            type="button"
            onClick={() => setDays(w.days)}
            className="text-sm"
            style={{
              color:
                w.days === days
                  ? "var(--color-purple)"
                  : "var(--color-body)",
              textDecoration: w.days === days ? "underline" : "none",
            }}
          >
            {t(`windows.${w.label}`)}
          </button>
        ))}
        {since && (
          <span
            className="ml-auto text-xs font-mono"
            style={{ color: "var(--color-body)" }}
          >
            {t("since", { date: new Date(since).toISOString().slice(0, 10) })}
          </span>
        )}
      </div>

      {entries === null ? (
        <p
          className="card px-4 py-6 text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("loading")}
        </p>
      ) : (
        <>
          <section className="card-elevated px-4 py-3">
            <p
              className="text-xs uppercase tracking-wider"
              style={{ color: "var(--color-body)" }}
            >
              {t("teamTotal")}
            </p>
            <p className="mt-1 text-lg tabular">
              {t.rich("total", {
                tokens: fmtNum(total.tokens_in + total.tokens_out),
                tokensIn: fmtNum(total.tokens_in),
                tokensOut: fmtNum(total.tokens_out),
                calls: fmtNum(total.call_count),
                count: total.call_count,
                detail: (chunks) => (
                  <span
                    className="ml-3 text-sm"
                    style={{ color: "var(--color-body)" }}
                  >
                    {chunks}
                  </span>
                ),
              })}
            </p>
          </section>

          <section>
            <h2 className="display-h3 mb-3">{t("perMember")}</h2>
            {entries.length === 0 ? (
              <p style={{ color: "var(--color-body)" }}>
                {t("noCalls")}
              </p>
            ) : (
              <table className="w-full text-sm">
                <thead>
                  <tr
                    className="border-b text-left text-xs uppercase tracking-wider"
                    style={{
                      borderColor: "var(--color-border-default)",
                      color: "var(--color-body)",
                    }}
                  >
                    <th className="py-2">{t("columns.user")}</th>
                    <th className="py-2 text-right">{t("columns.in")}</th>
                    <th className="py-2 text-right">{t("columns.out")}</th>
                    <th className="py-2 text-right">{t("columns.total")}</th>
                    <th className="py-2 text-right">{t("columns.calls")}</th>
                  </tr>
                </thead>
                <tbody>
                  {entries.map((e) => (
                    <tr
                      key={e.user_id}
                      className="border-b"
                      style={{ borderColor: "var(--color-border-default)" }}
                    >
                      <td className="py-2">{e.display_name}</td>
                      <td className="py-2 text-right tabular">
                        {fmtNum(e.tokens_in)}
                      </td>
                      <td className="py-2 text-right tabular">
                        {fmtNum(e.tokens_out)}
                      </td>
                      <td className="py-2 text-right tabular">
                        {fmtNum(e.tokens_in + e.tokens_out)}
                      </td>
                      <td className="py-2 text-right tabular">
                        {fmtNum(e.call_count)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </>
      )}
    </div>
  );
}

function fmtNum(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return n.toString();
}
