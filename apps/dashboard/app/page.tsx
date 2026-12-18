"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { useTranslations } from "use-intl";
import { api, type AgentView } from "@/lib/api";
import { SetupChecklist } from "@/components/SetupChecklist";
import { SkeletonList } from "@/components/SkeletonList";

export default function HomePage() {
  const t = useTranslations("home");
  const [agents, setAgents] = useState<AgentView[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checklistShown, setChecklistShown] = useState<boolean | null>(null);

  useEffect(() => {
    let cancelled = false;
    api.agents.list().then(
      (a) => {
        if (cancelled) return;
        setAgents(a);
        setError(null);
      },
      (e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <div className="mx-auto max-w-5xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8 flex flex-wrap items-end justify-between gap-4">
        <div>
          <h1 className="display-h1">{t("title")}</h1>
          <p
            className="mt-2 max-w-2xl"
            style={{ color: "var(--color-body)", fontSize: 18, lineHeight: 1.4 }}
          >
            {t("intro")}
          </p>
        </div>
        <Link href="/agents/new" className="btn-primary">
          {t("newAgent")}
        </Link>
      </header>

      {error && (
        <div
          role="alert"
          className="card mb-6 px-4 py-3 text-sm"
          style={{ color: "var(--color-danger)", borderColor: "var(--color-danger-border)" }}
        >
          {error}
        </div>
      )}

      <div className="flex flex-col">
      <div>
      {agents === null && !error && (
        <SkeletonList />
      )}

      {agents?.length === 0 && checklistShown === false && (
        <div className="card px-5 py-10 text-center" style={{ color: "var(--color-body)" }}>
          {t("noAgents")}
        </div>
      )}

      <ul className="grid gap-3">
        {agents?.map((a) => (
          <li key={a.id} className="card px-5 py-4">
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div className="min-w-[12rem] flex-1">
                <div className="flex items-center gap-3">
                  <Link
                    href={`/agent?id=${a.id}`}
                    className="display-h3 truncate hover:underline"
                  >
                    {a.name}
                  </Link>
                  <StatusPill status={a.status} connected={a.connected} failure={a.failure} />
                </div>
              </div>
              <div className="flex shrink-0 gap-2">
                <Link href={`/agent/settings?id=${a.id}`} className="btn-ghost">
                  {t("settings")}
                </Link>
                <Link href={`/agent?id=${a.id}`} className="btn-primary">
                  {t("chat")}
                </Link>
              </div>
            </div>
          </li>
        ))}
      </ul>
      </div>

      {/* After the list in reading order; drawn first only when there is
          no list to push down. */}
      <div
        className={`empty:hidden ${agents && agents.length > 0 ? "mt-8" : "order-first"}`}
      >
        <SetupChecklist agentCount={agents?.length ?? null} onVisibleChange={setChecklistShown} />
      </div>
      </div>
    </div>
  );
}

function StatusPill({
  status,
  connected,
  failure,
}: {
  status: AgentView["status"];
  connected: boolean;
  failure: string | null;
}) {
  const t = useTranslations("home");
  if (status === "running" && connected) {
    return <span className="pill pill-running">{t("status.live")}</span>;
  }
  if (status === "running") {
    return <span className="pill pill-stopped">{t("status.starting")}</span>;
  }
  if (status === "error") {
    return (
      <span className="pill pill-error" title={failure ?? undefined}>
        {t("status.error")}
      </span>
    );
  }
  return <span className="pill pill-stopped">{t(`status.${status}`)}</span>;
}
