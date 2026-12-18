"use client";

/**
 * `/team?id=` overview tab — quick summary + admin-only delete.
 */

import { useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { useRouter, useSearchParams } from "next/navigation";
import { api, type TeamView } from "@/lib/api";
import { confirmed } from "@/components/Confirm";

export default function TeamOverviewPage() {
  const id = useSearchParams().get("id") ?? "";
  return <TeamOverview key={id} id={id} />;
}

function TeamOverview({ id }: { id: string }) {
  const t = useTranslations("team.overview");
  const format = useFormatter();
  const router = useRouter();
  const [team, setTeam] = useState<TeamView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [operator, setOperator] = useState(false);

  useEffect(() => {
    api.me().then(
      (me) => setOperator(Boolean(me.operator)),
      () => setOperator(false),
    );
  }, []);

  async function onOpen(open: boolean) {
    try {
      await api.teams.setOpen(id, open);
      setTeam((now) => (now ? { ...now, open_to_all: open } : now));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const found = await api.teams.get(id);
        if (!cancelled) setTeam(found);
      } catch (e) {
        if (!cancelled)
          setError(e instanceof Error ? e.message : String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [id]);

  async function onRename(e: React.FormEvent) {
    e.preventDefault();
    if (!renaming || !renaming.trim() || renaming === team?.name) {
      setRenaming(null);
      return;
    }
    try {
      const renamed = await api.teams.rename(id, renaming.trim());
      setTeam(renamed);
      setRenaming(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function onDelete() {
    if (
      !(await confirmed({
        title: t("deleteTitle", { name: team?.name ?? "" }),
        body: t("deleteConfirmBody"),
        action: t("deleteTeam"),
        danger: true,
        typeToConfirm: team?.name,
      }))
    ) {
      return;
    }
    try {
      await api.teams.delete(id);
      router.push("/teams");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  if (error) {
    return (
      <div
        className="card px-4 py-3 text-sm"
        style={{
          color: "var(--color-danger)",
          borderColor: "var(--color-danger-border)",
        }}
      >
        {error}
      </div>
    );
  }

  if (!team) {
    return (
      <div
        className="card px-4 py-6 text-sm"
        style={{ color: "var(--color-body)" }}
      >
        {t("loading")}
      </div>
    );
  }

  return (
    <div className="grid gap-6">
      <section className="card px-4 py-4">
        <h2 className="display-h3 mb-3">{t("about")}</h2>
        <dl className="grid grid-cols-[120px_1fr] gap-y-2 text-sm">
          <dt style={{ color: "var(--color-body)" }}>{t("id")}</dt>
          <dd className="font-mono">{team.id}</dd>
          <dt style={{ color: "var(--color-body)" }}>{t("created")}</dt>
          <dd>
            {format.dateTime(new Date(team.created_at), {
              dateStyle: "full",
              timeStyle: "long",
              timeZone: "UTC",
            })}
          </dd>
          <dt style={{ color: "var(--color-body)" }}>{t("yourRole")}</dt>
          <dd>{team.is_admin ? t("admin") : t("member")}</dd>
          <dt style={{ color: "var(--color-body)" }}>{t("openTitle")}</dt>
          <dd>{team.open_to_all ? t("openYes") : t("openNo")}</dd>
        </dl>
      </section>

      {operator && (
        <section className="card px-4 py-4">
          <h2 className="display-h3 mb-2">{t("openTitle")}</h2>
          <label className="inline-flex items-center gap-2 text-sm">
            <input type="checkbox" checked={team.open_to_all} onChange={(e) => void onOpen(e.target.checked)} />
            {t("openLabel")}
          </label>
          <p className="mt-2 text-xs" style={{ color: "var(--color-body)" }}>
            {t("openHint")}
          </p>
        </section>
      )}

      {team.is_admin && (
        <>
          <section className="card px-4 py-4">
            <h2 className="display-h3 mb-3">{t("rename")}</h2>
            {renaming === null ? (
              <button
                type="button"
                onClick={() => setRenaming(team.name)}
                className="btn-ghost"
              >
                {t("renameTeam")}
              </button>
            ) : (
              <form onSubmit={onRename} className="flex items-end gap-3">
                <input
                  type="text"
                  value={renaming}
                  onChange={(e) => setRenaming(e.target.value)}
                  className="flex-1 bg-transparent text-base"
                  style={{
                    borderBottom: "1px solid var(--color-border-default)",
                  }}
                />
                <button type="submit" className="btn-primary">
                  {t("save")}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => setRenaming(null)}
                >
                  {t("cancel")}
                </button>
              </form>
            )}
          </section>

          <section
            className="card px-4 py-4"
            style={{ borderColor: "var(--color-danger-border)" }}
          >
            <h2 className="display-h3 mb-3" style={{ color: "var(--color-danger)" }}>
              {t("dangerZone")}
            </h2>
            <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
              {t("deleteBody")}
            </p>
            <button
              type="button"
              onClick={onDelete}
              className="btn-primary"
              style={{
                background: "var(--color-danger)",
                borderColor: "var(--color-danger)",
              }}
            >
              {t("deleteTeam")}
            </button>
          </section>
        </>
      )}
    </div>
  );
}
