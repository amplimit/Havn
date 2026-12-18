"use client";

/**
 * `/skills`: the skills every agent is given, and the rules on which skills
 * agents may use (issue #447). Gateway-wide: on one with `trust_header` they
 * are changed on the host, and shown here.
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { confirmed } from "@/components/Confirm";
import { InstallSkills, SkillHash } from "@/components/InstallSkills";
import { SkeletonList } from "@/components/SkeletonList";
import { ApiError, api, type SharedSkills, type SkillRule, type SkillRules } from "@/lib/api";

const KINDS = ["sha256", "name", "source"] as const;
type Kind = (typeof KINDS)[number];

export default function SharedSkillsPage() {
  const t = useTranslations("skills");
  const [view, setView] = useState<SharedSkills | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Said beside the rules, which are far down the page.
  const [rulesError, setRulesError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      setView(await api.skills.shared());
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);
  useEffect(() => {
    let cancelled = false;
    api.skills
      .shared()
      .then((v) => !cancelled && setView(v))
      .catch((e) => !cancelled && setError(e instanceof Error ? e.message : String(e)));
    return () => {
      cancelled = true;
    };
  }, []);

  /** Whether they were saved. */
  async function save(rules: SkillRules): Promise<boolean> {
    if (!view || busy) return false;
    setBusy(true);
    setRulesError(null);
    try {
      setView(await api.skills.setRules(view.version, rules));
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        await load();
        setRulesError(t("conflict"));
      } else {
        setRulesError(e instanceof Error ? e.message : String(e));
      }
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function onlyAllowed(on: boolean) {
    if (!view) return;
    // It stops what agents use now.
    const sure =
      !on ||
      (await confirmed({
        title: t("rules.onlyAllowedTitle"),
        body: t("rules.onlyAllowedBody"),
        action: t("rules.onlyAllowedAction"),
      }));
    if (sure) await save({ ...view.rules, only_allowed: on });
  }

  async function remove(dir: string) {
    const sure = await confirmed({
      title: t("given.removeTitle"),
      body: t("given.removeBody", { dir }),
      action: t("given.remove"),
      danger: true,
    });
    if (!sure) return;
    setBusy(true);
    setError(null);
    try {
      await api.skills.remove(null, dir);
      await load();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const editable = view?.editable ?? false;
  const changes = editable && !view?.problem;

  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p className="mt-2" style={{ color: "var(--color-body)", fontSize: 18, lineHeight: 1.4 }}>
          {t("intro")}
        </p>
        {view && !editable && (
          <p className="mt-3 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
            {t("readOnly", { dir: view.dir })}
          </p>
        )}
        {view?.closed && (
          <p className="mt-3 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
            {t("closed", { path: view.closed })}
          </p>
        )}
      </header>
      <div role="status">
        {error && (
          <p className="card mb-6 px-4 py-3 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
            {error}
          </p>
        )}
      </div>
      {!view && !error && <SkeletonList />}
      {view && (
        <>
          {changes && <InstallSkills agentId={null} onInstalled={() => void load()} />}

          <section className="mb-10">
            <h2 className="display-h3 mb-2">
              {t.rich("given.heading", {
                count: String(view.skills.length),
                muted: (chunks) => <span style={{ color: "var(--color-body)" }}>{chunks}</span>,
              })}
            </h2>
            <p className="mb-3 text-sm" style={{ color: "var(--color-body)" }}>
              {view.skills.length === 0 ? t("given.empty") : t("given.body")}
            </p>
            <ul className="grid gap-2">
              {view.skills.map((s) => (
                <li key={s.dir} className="card flex items-start justify-between gap-4 px-4 py-3">
                  <div className="min-w-0">
                    <code className="font-mono text-xs wrap-anywhere" style={{ color: "var(--color-body)" }}>
                      {s.name ?? `skills/${s.dir}/`}
                    </code>
                    {s.description && <p className="mt-1 text-sm wrap-anywhere">{s.description}</p>}
                    {s.problem && (
                      <p className="mt-1 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
                        {s.problem}
                      </p>
                    )}
                    {s.sha256 && <SkillHash sha256={s.sha256} />}
                  </div>
                  {editable && (
                    <button
                      type="button"
                      className="shrink-0 text-xs underline disabled:opacity-40"
                      style={{ color: "var(--color-danger)" }}
                      disabled={busy}
                      aria-label={t("given.removeOf", { name: s.name ?? s.dir })}
                      onClick={() => void remove(s.dir)}
                    >
                      {t("given.remove")}
                    </button>
                  )}
                </li>
              ))}
            </ul>
          </section>

          <section>
            <h2 className="display-h3 mb-2">{t("rules.heading")}</h2>
            <p className="text-sm" style={{ color: "var(--color-body)" }}>
              {t("rules.body")}
            </p>
            <p className="mt-2 text-sm" style={{ color: "var(--color-body)" }}>
              {t("rules.limits")}
            </p>
            <div role="status">
              {rulesError && (
                <p className="mt-3 text-sm wrap-anywhere" style={{ color: "var(--color-danger)" }}>
                  {rulesError}
                </p>
              )}
            </div>
            {view.problem ? (
              <p className="mt-4 text-sm wrap-anywhere" role="alert" style={{ color: "var(--color-danger)" }}>
                {t("rules.broken", { dir: view.dir, problem: view.problem })}
              </p>
            ) : (
              <>
                <RuleList
                  list="blocked"
                  rules={view.rules}
                  editable={changes}
                  busy={busy}
                  onSave={save}
                />
                <label className="mt-8 flex items-start gap-3 text-sm">
                  <input
                    type="checkbox"
                    className="mt-1 shrink-0"
                    checked={view.rules.only_allowed}
                    disabled={!changes || busy}
                    onChange={(e) => void onlyAllowed(e.target.checked)}
                  />
                  <span>
                    <span className="font-medium" style={{ color: "var(--color-heading)" }}>
                      {t("rules.onlyAllowed")}
                    </span>
                    <span className="block" style={{ color: "var(--color-body)" }}>
                      {t("rules.onlyAllowedBody")}
                    </span>
                  </span>
                </label>
                <RuleList
                  list="allowed"
                  rules={view.rules}
                  editable={changes}
                  busy={busy}
                  onSave={save}
                />
              </>
            )}
          </section>
        </>
      )}
    </div>
  );
}

function RuleList({
  list,
  rules,
  editable,
  busy,
  onSave,
}: {
  list: "blocked" | "allowed";
  rules: SkillRules;
  editable: boolean;
  busy: boolean;
  onSave: (rules: SkillRules) => Promise<boolean>;
}) {
  const t = useTranslations("skills.rules");
  const entries = rules[list] ?? [];
  // Anyone can give a skill a name: one is allowed by its hash alone.
  const kinds = list === "blocked" ? KINDS : (["sha256"] as const);
  const [kind, setKind] = useState<Kind>("sha256");
  const [value, setValue] = useState("");
  const [reason, setReason] = useState("");
  const shown = (e: SkillRule) => e.sha256 ?? e.name ?? e.source ?? "";
  const kindOf = (e: SkillRule): Kind => KINDS.find((k) => e[k] !== undefined) ?? "name";

  async function add(e: React.FormEvent) {
    e.preventDefault();
    if (busy) return;
    const entry: SkillRule = { [kind]: value.trim() };
    if (reason.trim()) entry.reason = reason.trim();
    if (await onSave({ ...rules, [list]: [...entries, entry] })) {
      setValue("");
      setReason("");
    }
  }

  return (
    <div className="mt-6">
      <h3 className="text-sm font-medium" style={{ color: "var(--color-heading)" }}>
        {t(list)}
      </h3>
      {list === "allowed" && !rules.only_allowed && (
        <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
          {t("allowedUnused")}
        </p>
      )}
      {entries.length === 0 ? (
        <p className="mt-2 text-sm" style={{ color: "var(--color-body)" }}>
          {t("none")}
        </p>
      ) : (
        <ul className="mt-2 grid gap-2">
          {entries.map((e, at) => (
            <li key={`${at}:${kindOf(e)}:${shown(e)}`} className="card flex items-start justify-between gap-4 px-4 py-3">
              <div className="min-w-0 text-sm">
                <span className="text-xs" style={{ color: "var(--color-body)" }}>
                  {t(`kinds.${kindOf(e)}`)}
                </span>{" "}
                <span className="font-mono text-xs wrap-anywhere">{shown(e)}</span>
                {e.reason && <p className="mt-1 wrap-anywhere">{e.reason}</p>}
                {e.at && (
                  <p className="mt-1 text-xs" style={{ color: "var(--color-body)" }}>
                    {e.at}
                  </p>
                )}
              </div>
              {editable && (
                <button
                  type="button"
                  className="shrink-0 text-xs underline disabled:opacity-40"
                  style={{ color: "var(--color-danger)" }}
                  disabled={busy}
                  aria-label={t("takeOffOf", { value: shown(e) })}
                  onClick={() => void onSave({ ...rules, [list]: entries.filter((_, i) => i !== at) })}
                >
                  {t("takeOff")}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {editable && (
        <form className="mt-3 flex flex-wrap items-center gap-2" onSubmit={(e) => void add(e)} aria-label={t(list)}>
          <select
            className="input w-auto"
            value={kind}
            aria-label={t("kind")}
            onChange={(e) => setKind(e.target.value as Kind)}
          >
            {kinds.map((k) => (
              <option key={k} value={k}>
                {t(`kinds.${k}`)}
              </option>
            ))}
          </select>
          <input
            className="input min-w-0 flex-1 basis-64"
            value={value}
            aria-label={t("value")}
            placeholder={t(`placeholders.${kind}`)}
            onChange={(e) => setValue(e.target.value)}
          />
          <input
            className="input min-w-0 flex-1 basis-40"
            value={reason}
            aria-label={t("reason")}
            placeholder={t("reason")}
            onChange={(e) => setReason(e.target.value)}
          />
          <button type="submit" className="btn-ghost" disabled={!value.trim()} aria-busy={busy}>
            {t("add")}
          </button>
        </form>
      )}
    </div>
  );
}
