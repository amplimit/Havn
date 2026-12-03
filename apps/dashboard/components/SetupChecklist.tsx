"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { Circle, CircleCheck, TriangleAlert } from "lucide-react";
import { useTranslations } from "use-intl";
import {
  api,
  endpointOf,
  keyScopes,
  modelProvider,
  reachable,
  type ModelsView,
  type SearchStatus,
} from "@/lib/api";

type Setup = {
  providers: Set<string>;
  models: ModelsView;
  /** Null when the gateway predates GET /search. */
  search: SearchStatus | null;
};

// First-run steps; gone once there is a key, a model and an agent.
export function SetupChecklist({
  agentCount,
  onVisibleChange,
}: {
  agentCount: number | null;
  onVisibleChange?: (visible: boolean) => void;
}) {
  const t = useTranslations("widgets.setup");
  const [setup, setSetup] = useState<Setup | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    Promise.all([api.teams.list(), api.models.get(), api.search.get().catch(() => null)])
      .then(async ([teams, models, search]) => {
        const scopes = await keyScopes(teams);
        if (!cancelled) setSetup({ providers: reachable(scopes, null), models, search });
      })
      .catch(() => {
        // Without the data there is nothing reliable to show.
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const providers = setup?.providers;
  const models = setup?.models;
  const defaultProvider = modelProvider(models?.effective_default);
  // A default model of an [llm.endpoints] server needs no key.
  const keyless = endpointOf(models, defaultProvider) !== undefined;
  const anyKey = (providers?.size ?? 0) > 0 || keyless;
  const hasModel = (models?.models.length ?? 0) > 0;
  const hasAgent = (agentCount ?? 0) > 0;
  const keyDone =
    hasModel && defaultProvider
      ? keyless || providers?.has(defaultProvider) === true
      : anyKey;
  const decided = agentCount !== null && (setup !== null || failed);
  const visible = setup !== null && agentCount !== null && !(anyKey && hasModel && hasAgent);

  useEffect(() => {
    if (decided) onVisibleChange?.(visible);
  }, [decided, visible, onVisibleChange]);

  if (!visible || !models) return null;
  // Hidden on a gateway without search, or with search turned off.
  const searchStep = setup?.search && setup.search.provider !== "off" ? setup.search : null;

  return (
    <section aria-labelledby="setup-title" className="card-elevated mb-8 p-6">
      <h2 id="setup-title" className="display-h3 mb-1">
        {t("title")}
      </h2>
      <p className="mb-5 text-sm" style={{ color: "var(--color-body)" }}>
        {searchStep ? t("introOptional") : t("intro")}
      </p>
      <ol role="list" className="grid gap-4">
        <Step
          done={keyDone}
          title={t("key.title")}
          action={{ href: "/credentials", label: t("key.action") }}
        >
          {t("key.body")}
          {hasModel && anyKey && !keyDone && (
            <span
              className="mt-1.5 flex items-start gap-1.5"
              style={{ color: "var(--color-warning-text)" }}
            >
              <TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>
                {t.rich("key.noneForDefault", {
                  provider: defaultProvider ?? "",
                  model: models.effective_default ?? "",
                  strong: (chunks) => <strong className="font-normal">{chunks}</strong>,
                })}
              </span>
            </span>
          )}
        </Step>
        <Step
          done={hasModel}
          title={t("model.title")}
          action={models.editable ? { href: "/models", label: t("model.action") } : undefined}
        >
          {models.editable
            ? t.rich("model.editable", {
                code: (chunks) => <code className="font-mono">{chunks}</code>,
              })
            : t("model.operator")}
        </Step>
        <Step
          done={hasAgent}
          title={t("agent.title")}
          action={{ href: "/agents/new", label: t("agent.action") }}
        >
          {t("agent.body")}
        </Step>
        {searchStep && (
          <Step
            done={searchStep.backend !== null}
            title={t("search.title")}
            action={{ href: "/credentials", label: t("search.action") }}
          >
            {searchStep.backend
              ? t("search.backend", { backend: searchStep.backend })
              : t.rich("search.none", {
                  code: (chunks) => <code className="font-mono">{chunks}</code>,
                })}
          </Step>
        )}
      </ol>
    </section>
  );
}

function Step({
  done,
  title,
  action,
  children,
}: {
  done: boolean;
  title: string;
  action?: { href: string; label: string };
  children: React.ReactNode;
}) {
  const t = useTranslations("widgets.setup");
  const Icon = done ? CircleCheck : Circle;
  return (
    <li className="flex items-start gap-3">
      <Icon
        size={20}
        className="mt-0.5 shrink-0"
        style={{ color: done ? "var(--color-success-text)" : "var(--color-border-purple)" }}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <p style={{ color: "var(--color-heading)" }}>
          {title}
          <span className="sr-only"> {done ? t("done") : t("toDo")}</span>
        </p>
        <div className="mt-0.5 text-sm" style={{ color: "var(--color-body)" }}>
          {children}
        </div>
      </div>
      {action && !done && (
        <Link href={action.href} className="btn-ghost shrink-0 text-sm">
          {action.label}
        </Link>
      )}
    </li>
  );
}
