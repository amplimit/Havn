"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";
import { useTranslations } from "use-intl";
import {
  api,
  endpointOf,
  keyScopes,
  modelProvider,
  reachable,
  type KeyScopes,
  type ModelsView,
  type TeamView,
} from "@/lib/api";

export default function NewAgentPage() {
  const t = useTranslations("agentsNew");
  const router = useRouter();
  const [name, setName] = useState("");
  // Empty: the agent follows the gateway's default model.
  const [model, setModel] = useState("");
  const [models, setModels] = useState<ModelsView | null>(null);
  const [teams, setTeams] = useState<TeamView[]>([]);
  const [teamId, setTeamId] = useState("");
  // Keys by scope, read once; null until every list is in or if one failed.
  const [scopes, setScopes] = useState<KeyScopes | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const wanted = new URLSearchParams(window.location.search).get("team");
    api.models
      .get()
      .then((m) => {
        if (!cancelled) setModels(m);
      })
      .catch(() => {
        // Without the list the agent follows the gateway's default model.
      });
    (async () => {
      try {
        const t = await api.teams.list();
        if (cancelled) return;
        setTeams(t);
        if (wanted && t.some((team) => team.id === wanted && team.can_create_agents))
          setTeamId(wanted);
        const s = await keyScopes(t);
        if (!cancelled) setScopes(s);
      } catch {
        // Without the team list the agent is created as a personal agent,
        // and without the key lists there is no coverage warning.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const provider = modelProvider(model || models?.effective_default);
  // An endpoint of [llm.endpoints] is called without a key when there is none.
  const uncovered =
    scopes !== null &&
    provider !== null &&
    !endpointOf(models, provider) &&
    !reachable(scopes, teamId || null).has(provider);

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setSubmitting(true);
    setError(null);
    try {
      const agent = await api.agents.create(
        name.trim(),
        model ? { model } : {},
        teamId || null,
      );
      router.push(`/agent?id=${agent.id}`);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setSubmitting(false);
    }
  }

  return (
    <div className="mx-auto max-w-xl px-4 py-8 sm:px-8 sm:py-12">
      <h1 className="display-h2 mb-2">{t("title")}</h1>
      <p style={{ color: "var(--color-body)" }} className="mb-8">
        {t("intro")}
      </p>

      <form onSubmit={onSubmit} className="card-elevated p-8">
        <div className="mb-5">
          <label htmlFor="name" className="label">
            {t("name.label")}
          </label>
          <input
            id="name"
            type="text"
            required
            minLength={1}
            maxLength={64}
            // eslint-disable-next-line no-restricted-syntax -- an example of what is typed, the same in every language
            placeholder="research-helper"
            value={name}
            onChange={(e) => setName(e.target.value)}
            className="input"
          />
          <p
            className="mt-1.5 text-xs"
            style={{ color: "var(--color-body)" }}
          >
            {t("name.hint")}
          </p>
        </div>

        {teams.length > 0 && (
          <div className="mb-5">
            <label htmlFor="team" className="label">
              {t("team.label")}
            </label>
            <select
              id="team"
              value={teamId}
              onChange={(e) => setTeamId(e.target.value)}
              className="input"
            >
              <option value="">{t("team.none")}</option>
              {teams.map((team) => (
                <option key={team.id} value={team.id} disabled={!team.can_create_agents}>
                  {team.can_create_agents ? team.name : t("team.limitReached", { name: team.name })}
                </option>
              ))}
            </select>
            <p
              className="mt-1.5 text-xs"
              style={{ color: "var(--color-body)" }}
            >
              {t("team.hint")}
            </p>
          </div>
        )}

        <div className="mb-7">
          <label htmlFor="model" className="label">
            {t("model.label")}
          </label>
          <select
            id="model"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            className="input"
          >
            <option value="">
              {models?.effective_default
                ? t("model.gatewayDefaultNamed", { model: models.effective_default })
                : t("model.gatewayDefault")}
            </option>
            {(models?.models ?? []).map((m) => (
              <option key={m.id} value={m.id}>
                {m.label ? t("model.labelled", { label: m.label, id: m.id }) : m.id}
              </option>
            ))}
          </select>
          {models && models.models.length === 0 && (
            <p className="mt-1.5 text-xs" style={{ color: "var(--color-warning-text)" }}>
              {t.rich("model.noModels", {
                link: (chunks) => (
                  <Link href="/models" className="underline">
                    {chunks}
                  </Link>
                ),
              })}
            </p>
          )}
          <div role="status">
            {uncovered && (
              <p
                className="mt-2 flex items-start gap-1.5 text-xs"
                style={{ color: "var(--color-warning-text)" }}
              >
                <TriangleAlert size={14} className="mt-px shrink-0" aria-hidden="true" />
                <span>
                  {t.rich(teamId ? "model.noKeyTeam" : "model.noKeyPersonal", {
                    provider: provider ?? "",
                    strong: (chunks) => <strong className="font-normal">{chunks}</strong>,
                    link: (chunks) => (
                      <Link href="/credentials" className="underline">
                        {chunks}
                      </Link>
                    ),
                  })}
                </span>
              </p>
            )}
          </div>
        </div>

        {error && (
          <div
            className="mb-4 rounded px-3 py-2 text-sm"
            style={{
              borderRadius: "var(--radius-tight)",
              backgroundColor: "var(--color-danger-tint)",
              border: "1px solid var(--color-danger-border)",
              color: "var(--color-danger)",
            }}
          >
            {error}
          </div>
        )}

        <div className="flex justify-end gap-2">
          <button
            type="button"
            className="btn-ghost"
            disabled={submitting}
            onClick={() => router.push("/")}
          >
            {t("cancel")}
          </button>
          <button
            type="submit"
            className="btn-primary"
            disabled={submitting || !name.trim()}
          >
            {submitting ? t("creating") : t("create")}
          </button>
        </div>
      </form>
    </div>
  );
}
