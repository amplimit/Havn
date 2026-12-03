"use client";

/**
 * `/team/members?id=` — admin-only roster (spec §10.3).
 *
 * Add/remove members + change their role. Uses the team's roles API
 * to populate the role dropdown so admins always see the actual set
 * of roles available in this team. Spec §10.3 calls out: "no invite
 * link / email flow — that's the upstream auth proxy's job"; the
 * admin types a known X-User-ID (CLI: `havn user list`).
 */

import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { useSearchParams } from "next/navigation";
import {
  ApiError,
  api,
  type MemberView,
  type RoleView,
} from "@/lib/api";
import { confirmed } from "@/components/Confirm";

export default function MembersPage() {
  const id = useSearchParams().get("id") ?? "";
  return <Members key={id} id={id} />;
}

function Members({ id }: { id: string }) {
  const t = useTranslations("team.members");
  const [members, setMembers] = useState<MemberView[] | null>(null);
  const [roles, setRoles] = useState<RoleView[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [newUserId, setNewUserId] = useState("");
  const [newRoleId, setNewRoleId] = useState("");

  function show(m: MemberView[], r: RoleView[]) {
    setMembers(m);
    setRoles(r);
    // Default to the seeded `member` role on the add form.
    const seed = r.find((x) => x.name === "member") ?? r[0];
    if (seed) setNewRoleId((current) => current || seed.id);
    setError(null);
  }

  async function load() {
    try {
      const [m, r] = await Promise.all([
        api.teams.members.list(id),
        api.teams.roles.list(id),
      ]);
      show(m, r);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  useEffect(() => {
    let cancelled = false;
    Promise.all([api.teams.members.list(id), api.teams.roles.list(id)]).then(
      ([m, r]) => {
        if (!cancelled) show(m, r);
      },
      (e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [id]);

  async function onAdd(e: React.FormEvent) {
    e.preventDefault();
    if (!newUserId.trim() || !newRoleId) return;
    setAdding(true);
    try {
      await api.teams.members.add(id, newUserId.trim(), newRoleId);
      setNewUserId("");
      await load();
    } catch (err) {
      if (err instanceof ApiError && err.status === 400) {
        setError(t("notFound", { command: 'havn user add <id> --display-name "..."' }));
      } else {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      setAdding(false);
    }
  }

  async function onRoleChange(userId: string, roleId: string) {
    try {
      await api.teams.members.patch(id, userId, roleId);
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function onRemove(userId: string, displayName: string) {
    if (
      !(await confirmed({
        title: t("removeTitle", { name: displayName }),
        action: t("remove"),
        danger: true,
      }))
    )
      return;
    try {
      await api.teams.members.remove(id, userId);
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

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

      <section className="card px-4 py-4">
        <h2 className="display-h3 mb-3">{t("addTitle")}</h2>
        <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
          {t.rich("addBody", {
            command: 'havn user add <uuid> --display-name "..."',
            code: (chunks) => <code className="font-mono">{chunks}</code>,
          })}
        </p>
        <form onSubmit={onAdd} className="grid gap-3 sm:grid-cols-[1fr_auto_auto]">
          <input
            type="text"
            value={newUserId}
            onChange={(e) => setNewUserId(e.target.value)}
            placeholder={t("userPlaceholder")}
            className="bg-transparent text-base"
            style={{ borderBottom: "1px solid var(--color-border-default)" }}
          />
          <select
            value={newRoleId}
            onChange={(e) => setNewRoleId(e.target.value)}
            className="bg-transparent text-sm"
            style={{ borderBottom: "1px solid var(--color-border-default)" }}
          >
            {roles.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name}
              </option>
            ))}
          </select>
          <button type="submit" className="btn-primary" disabled={adding}>
            {adding ? t("adding") : t("add")}
          </button>
        </form>
      </section>

      <section>
        <h2 className="display-h3 mb-3">{t("listTitle")}</h2>
        {members === null ? (
          <p style={{ color: "var(--color-body)" }}>{t("loading")}</p>
        ) : members.length === 0 ? (
          <p style={{ color: "var(--color-body)" }}>{t("none")}</p>
        ) : (
          <ul className="grid gap-2">
            {members.map((m) => (
              <li
                key={m.user_id}
                className="card flex items-center justify-between px-4 py-3"
              >
                <div className="min-w-0 flex-1">
                  <p>{m.display_name}</p>
                  <p
                    className="font-mono text-xs"
                    style={{ color: "var(--color-body)" }}
                  >
                    {m.user_id}
                  </p>
                </div>
                <div className="flex items-center gap-3">
                  <select
                    value={m.role_id}
                    onChange={(e) => onRoleChange(m.user_id, e.target.value)}
                    className="bg-transparent text-sm"
                    style={{
                      borderBottom: "1px solid var(--color-border-default)",
                    }}
                  >
                    {roles.map((r) => (
                      <option key={r.id} value={r.id}>
                        {r.name}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    onClick={() => onRemove(m.user_id, m.display_name)}
                    className="text-xs underline"
                    style={{ color: "var(--color-ruby)" }}
                  >
                    {t("remove")}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
