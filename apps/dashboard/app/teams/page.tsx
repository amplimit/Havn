"use client";

/**
 * `/teams` — landing page for the multi-tenant management surface
 * (spec §10.3).
 *
 * Shows every team the calling user belongs to, plus a create-team
 * form. Single-user operators see an empty state with a one-click
 * way to spin up their first team — useful when the operator decides
 * to start sharing agents with a teammate.
 */

import Link from "next/link";
import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { api, type TeamView } from "@/lib/api";
import { SkeletonList } from "@/components/SkeletonList";

export default function TeamsPage() {
  const t = useTranslations("teams");
  const [teams, setTeams] = useState<TeamView[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [newName, setNewName] = useState("");
  // Teams are made by the gateway's operator, with trust_header on the host.
  const [makes, setMakes] = useState(false);

  async function load() {
    try {
      setTeams(await api.teams.list());
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  useEffect(() => {
    let cancelled = false;
    api.me().then(
      (me) => !cancelled && setMakes(me.operator !== false),
      () => {},
    );
    api.teams
      .list()
      .then((list) => {
        if (!cancelled) setTeams(list);
      })
      .catch((e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function onCreate(e: React.FormEvent) {
    e.preventDefault();
    if (!newName.trim()) return;
    setCreating(true);
    try {
      await api.teams.create(newName.trim());
      setNewName("");
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setCreating(false);
    }
  }

  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p
          className="mt-2 max-w-2xl"
          style={{ color: "var(--color-body)", fontSize: 18, lineHeight: 1.4 }}
        >
          {t.rich("intro", { code: (chunks) => <code>{chunks}</code> })}
        </p>
      </header>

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

      {makes && (
        <form
          onSubmit={onCreate}
          className="card mb-8 flex items-end gap-3 px-4 py-3"
        >
          <div className="flex-1">
            <label
              className="block text-xs uppercase tracking-wider"
              style={{ color: "var(--color-body)" }}
            >
              {t("newName")}
            </label>
            <input
              type="text"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder={t("newNamePlaceholder")}
              className="mt-1 w-full bg-transparent text-base"
              style={{ borderBottom: "1px solid var(--color-border-default)" }}
            />
          </div>
          <button type="submit" className="btn-primary" disabled={creating}>
            {creating ? t("creating") : t("create")}
          </button>
        </form>
      )}

      {teams === null && !error && (
        <SkeletonList />
      )}

      {teams !== null && teams.length === 0 && (
        <div className="card-elevated px-6 py-12 text-center sm:px-8">
          <p className="display-h3 mb-2">{t("emptyTitle")}</p>
          <p style={{ color: "var(--color-body)" }}>
            {t("emptyBody")}
          </p>
        </div>
      )}

      {teams !== null && teams.length > 0 && (
        <ul className="grid gap-3">
          {teams.map((team) => (
            <li key={team.id}>
              <Link
                href={`/team?id=${team.id}`}
                className="card flex items-center justify-between px-4 py-3 transition-colors hover:bg-[rgba(83,58,253,0.04)]"
              >
                <div>
                  <p className="display-h3">{team.name}</p>
                  <p
                    className="mt-1 font-mono text-xs"
                    style={{ color: "var(--color-body)" }}
                  >
                    {team.id}
                  </p>
                </div>
                <div className="text-right text-xs">
                  {team.is_admin && (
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
                  <p
                    className="mt-1 font-mono"
                    style={{ color: "var(--color-body)" }}
                  >
                    {t("created", { date: new Date(team.created_at).toISOString().slice(0, 10) })}
                  </p>
                </div>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

