"use client";

/**
 * Team-scoped layout — shared sub-nav for `/team/*?id=` pages
 * (spec §10.3 admin views). Each tab is a Next route under this
 * folder; the layout provides the consistent header + nav strip.
 *
 * The team detail data is fetched once per render of the layout so
 * the header always reflects the latest state. Children call their
 * own data hooks for the tab body.
 */

import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { api, type TeamView } from "@/lib/api";

type Tab = "overview" | "agents" | "members" | "roles" | "credentials" | "usage" | "audit";

const TABS: Array<{ slug: string; label: Tab; adminOnly: boolean }> = [
  { slug: "", label: "overview", adminOnly: false },
  { slug: "agents", label: "agents", adminOnly: false },
  { slug: "members", label: "members", adminOnly: true },
  { slug: "roles", label: "roles", adminOnly: true },
  { slug: "credentials", label: "credentials", adminOnly: false },
  { slug: "usage", label: "usage", adminOnly: true },
  { slug: "audit", label: "audit", adminOnly: true },
];

export default function TeamLayout({ children }: { children: React.ReactNode }) {
  const id = useSearchParams().get("id") ?? "";
  return (
    <TeamFrame key={id} id={id}>
      {children}
    </TeamFrame>
  );
}

function TeamFrame({ id, children }: { id: string; children: React.ReactNode }) {
  const t = useTranslations("team.layout");
  const pathname = usePathname();
  const [team, setTeam] = useState<TeamView | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const t = await api.teams.get(id);
        if (!cancelled) {
          setTeam(t);
          setError(null);
        }
      } catch (e) {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [id]);

  return (
    <div className="mx-auto max-w-5xl px-4 py-6 sm:px-8 sm:py-8">
      <header className="mb-6">
        <Link
          href="/teams"
          className="mb-2 inline-block text-sm"
          style={{ color: "var(--color-body)" }}
        >
          {t("back")}
        </Link>
        <div className="flex items-center justify-between">
          <h1 className="display-h1">{team?.name ?? t("loading")}</h1>
          {team?.is_admin && (
            <span
              className="pill"
              style={{
                background: "rgba(83, 58, 253, 0.1)",
                color: "var(--color-purple)",
              }}
            >
              {t("admin")}
            </span>
          )}
        </div>
        {error && (
          <p className="mt-2 text-sm" style={{ color: "var(--color-ruby)" }}>
            {error}
          </p>
        )}
      </header>

      <nav
        className="mb-6 flex gap-1 overflow-x-auto border-b"
        style={{ borderColor: "var(--color-border-default)" }}
      >
        {TABS.filter((tab) => !tab.adminOnly || team?.is_admin).map((tab) => {
          const path = `/team${tab.slug ? `/${tab.slug}` : ""}`;
          const href = `${path}?id=${id}`;
          const active = pathname === path;
          return (
            <Link
              key={tab.slug}
              href={href}
              className="px-3 py-2 text-sm transition-colors"
              style={{
                borderBottom: active
                  ? "2px solid var(--color-purple)"
                  : "2px solid transparent",
                color: active
                  ? "var(--color-purple)"
                  : "var(--color-body)",
              }}
            >
              {t(`tabs.${tab.label}`)}
            </Link>
          );
        })}
      </nav>

      {children}
    </div>
  );
}
