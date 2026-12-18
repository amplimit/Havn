"use client";

/**
 * `/usage`: what the caller's model calls used (issue #235), by day, agent
 * and model, in tokens, and in US dollars for models with a `price` in
 * `[[llm.models]]`. The gateway's owner can look at anyone's, or everyone's.
 */

import { useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { api, type OnBehalfView, type UsageBucket, type UsageView } from "@/lib/api";

const WINDOWS = [
  { days: 7, label: "week" },
  { days: 30, label: "month" },
  { days: 90, label: "quarter" },
  { days: 365, label: "year" },
] as const;

const muted = { color: "var(--color-body)" };

// Tokens and dollars as the dashboard's language writes them; dollars with
// no grouping, as the models page shows prices.
function useAmounts() {
  const t = useTranslations("usage");
  const format = useFormatter();
  const fixed = (n: number, digits: number) =>
    format.number(n, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false });
  return {
    tokens(n: number): string {
      if (n >= 1_000_000) return t("millions", { value: fixed(n / 1_000_000, 2) });
      if (n >= 1_000) return t("thousands", { value: fixed(n / 1_000, 1) });
      return format.number(n);
    },
    dollars(n: number): string {
      const digits = n >= 1 ? 2 : 4;
      return format.number(n, {
        style: "currency",
        currency: "USD",
        currencyDisplay: "narrowSymbol",
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
        useGrouping: false,
      });
    },
  };
}

function Table({ title, buckets }: { title: string; buckets: UsageBucket[] }) {
  const t = useTranslations("usage");
  const { tokens, dollars } = useAmounts();
  if (buckets.length === 0) return null;
  return (
    <section className="card px-4 py-3">
      <h2 className="mb-2 text-xs uppercase tracking-wider" style={muted}>
        {title}
      </h2>
      <table className="w-full text-sm tabular">
        <tbody>
          {buckets.map((b) => (
            <tr key={b.key}>
              <td className="py-1 pr-3 font-mono wrap-anywhere">
                {b.key === "for:others" ? t("othersAgents") : b.label}
              </td>
              <td className="py-1 pr-3 text-right" style={muted}>
                {t("callCount", { count: b.calls })}
              </td>
              <td className="py-1 pr-3 text-right">{tokens(b.tokens)}</td>
              <td className="py-1 text-right">
                {dollars(b.cost)}
                {b.unpriced && (
                  <span style={muted} title={t("unpricedMark")}>
                    {" "}
                    +
                  </span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

/** What agents spent on requests between people (issue #477). */
function OnBehalf({ title, intro, rows, payer }: { title: string; intro: string; rows: OnBehalfView[]; payer: boolean }) {
  const t = useTranslations("usage");
  const { tokens, dollars } = useAmounts();
  if (rows.length === 0) return null;
  return (
    <section className="card px-4 py-3">
      <h2 className="mb-1 text-xs uppercase tracking-wider" style={muted}>
        {title}
      </h2>
      <p className="mb-2 text-xs" style={muted}>
        {intro}
      </p>
      <table className="w-full text-sm tabular">
        <tbody>
          {rows.map((r) => (
            <tr key={`${r.request}|${r.payer}|${r.worker}|${r.agent ?? ""}`}>
              <td className="py-1 pr-3 wrap-anywhere">
                {payer ? (
                  <div>{r.question ?? <span style={muted}>{t("aRequest")}</span>}</div>
                ) : (
                  <div className="text-xs" style={muted}>
                    {t("onBehalfBy", { worker: r.worker_name ?? "-", agent: r.agent ?? "-" })}
                    {` · ${t("onBehalfFor", { payer: r.payer_name })}`}
                  </div>
                )}
              </td>
              <td className="py-1 pr-3 text-right" style={muted}>
                {t("callCount", { count: r.calls })}
              </td>
              <td className="py-1 pr-3 text-right">{tokens(r.tokens)}</td>
              <td className="py-1 text-right">
                {dollars(r.cost)}
                {r.unpriced && (
                  <span style={muted} title={t("unpricedMark")}>
                    {" "}
                    +
                  </span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

export default function UsagePage() {
  const t = useTranslations("usage");
  const format = useFormatter();
  const { tokens, dollars } = useAmounts();
  const [days, setDays] = useState(30);
  const [user, setUser] = useState<string | undefined>(undefined);
  // What was loaded, and for which window and user: other data than the
  // one asked for is not shown as if it were.
  const [loaded, setLoaded] = useState<{ key: string; view: UsageView } | null>(null);
  const [failed, setFailed] = useState<{ key: string; error: string } | null>(null);
  const key = `${days}|${user ?? ""}`;
  const error = failed?.key === key ? failed.error : null;
  const view = loaded?.key === key ? loaded.view : null;
  const everyone = loaded?.view.everyone ?? false;
  const users = loaded?.view.users ?? [];

  useEffect(() => {
    let cancelled = false;
    api
      .usage(days, user)
      .then((v) => {
        if (!cancelled) {
          setLoaded({ key: `${days}|${user ?? ""}`, view: v });
        }
      })
      .catch((e: unknown) => {
        if (!cancelled)
          setFailed({ key: `${days}|${user ?? ""}`, error: e instanceof Error ? e.message : String(e) });
      });
    return () => {
      cancelled = true;
    };
  }, [days, user]);

  return (
    <div className="mx-auto grid max-w-4xl gap-6 px-4 py-8">
      <h1 className="display-h2">{t("title")}</h1>
      {error && (
        <p className="card px-4 py-3 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-3 text-sm">
        <span style={muted}>{t("window")}</span>
        {WINDOWS.map((w) => (
          <button
            key={w.days}
            type="button"
            onClick={() => setDays(w.days)}
            style={{
              color: w.days === days ? "var(--color-purple)" : "var(--color-body)",
              textDecoration: w.days === days ? "underline" : "none",
            }}
          >
            {t(`windows.${w.label}`)}
          </button>
        ))}
        {everyone && (
          <select
            className="input ml-auto"
            style={{ maxWidth: 220 }}
            value={user ?? ""}
            onChange={(e) => setUser(e.target.value || undefined)}
            aria-label={t("whose")}
          >
            <option value="">{t("mine")}</option>
            <option value="all">{t("everyone")}</option>
            {users.map((u) => (
              <option key={u.user_id} value={u.user_id}>
                {u.display_name}
              </option>
            ))}
          </select>
        )}
      </div>
      {view === null ? (
        !error && (
          <p className="card px-4 py-6 text-sm" style={muted}>
            {t("loading")}
          </p>
        )
      ) : (
        <>
          <section className="card-elevated grid grid-cols-3 gap-4 px-4 py-3">
            <div>
              <p className="text-xs uppercase tracking-wider" style={muted}>
                {t("cost")}
              </p>
              <p className="text-xl tabular">{dollars(view.cost)}</p>
            </div>
            <div>
              <p className="text-xs uppercase tracking-wider" style={muted}>
                {t("tokens")}
              </p>
              <p className="text-xl tabular">{tokens(view.tokens)}</p>
            </div>
            <div>
              <p className="text-xs uppercase tracking-wider" style={muted}>
                {t("calls")}
              </p>
              <p className="text-xl tabular">{format.number(view.calls)}</p>
            </div>
          </section>
          <div className="grid gap-1 text-xs" style={muted}>
            {view.unpriced_tokens > 0 && (
              <p>
                {t.rich("unpriced", {
                  tokens: tokens(view.unpriced_tokens),
                  code: (chunks) => <span className="font-mono">{chunks}</span>,
                })}
              </p>
            )}
            {view.unsettled_calls > 0 && (
              <p>{t("unsettled", { count: view.unsettled_calls })}</p>
            )}
            {view.searches > 0 && (
              <p>{t("searches", { count: view.searches })}</p>
            )}
            {view.images > 0 && <p>{t("images", { count: view.images })}</p>}
          </div>
          {view.calls === 0 ? (
            <p className="card px-4 py-6 text-sm" style={muted}>
              {t("noCalls")}
            </p>
          ) : (
            <>
              <Table title={t("byDay")} buckets={view.by_day} />
              <Table title={t("byAgent")} buckets={view.by_agent} />
              <Table title={t("byModel")} buckets={view.by_model} />
              <Table title={t("byUser")} buckets={view.by_user} />
            </>
          )}
          {view.user === "all" ? (
            <OnBehalf title={t("betweenTitle")} intro={t("betweenIntro")} rows={view.on_behalf} payer={false} />
          ) : (
            <>
              <OnBehalf
                title={t("paidTitle")}
                intro={t("paidIntro")}
                rows={view.on_behalf.filter((r) => r.payer === view.user)}
                payer
              />
              <OnBehalf
                title={t("forOthersTitle")}
                intro={t("forOthersIntro")}
                rows={view.on_behalf.filter((r) => r.payer !== view.user)}
                payer={false}
              />
            </>
          )}
        </>
      )}
    </div>
  );
}
