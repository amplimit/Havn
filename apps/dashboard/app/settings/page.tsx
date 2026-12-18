"use client";

import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { LoginSetting } from "@/components/LoginSetting";
import {
  DREAMING_EVERY,
  api,
  type BrowseView,
  type DreamingDefaultsView,
  type SecretsSettingsView,
} from "@/lib/api";

/** `/settings` — the gateway's own settings, written to its config.toml. */
export default function SettingsPage() {
  const t = useTranslations("settings");
  const [browse, setBrowse] = useState<BrowseView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    api.workspace.browse().then(setBrowse, (e: unknown) =>
      setError(e instanceof Error ? e.message : String(e)),
    );
  }, []);
  async function toggle(on: boolean) {
    setSaving(true);
    setError(null);
    try {
      setBrowse(await api.workspace.setBrowse(on));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  const muted = { color: "var(--color-body)" };
  return (
    <div className="mx-auto max-w-3xl px-6 py-8">
      <h1 className="display-h2 mb-2">{t("title")}</h1>
      <p className="mb-8 text-sm" style={muted}>
        {t("intro")}
      </p>
      {error && (
        <p className="mb-4 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      <LoginSetting />
      <TasksSwitch />
      {browse && (
        <section className="card px-4 py-4" aria-labelledby="browse-title">
          <h2 id="browse-title" className="display-h3 mb-2">
            {t("browse.title")}
          </h2>
          <p className="mb-3 text-sm" style={muted}>
            {t.rich("browse.body", {
              code: (chunks) => <span className="font-mono">{chunks}</span>,
            })}
          </p>
          <label className="inline-flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={browse.browse}
              disabled={saving || !browse.editable}
              onChange={(e) => void toggle(e.target.checked)}
            />
            {t("browse.toggle")}
          </label>
          {!browse.editable && (
            <p className="mt-1 text-xs" style={muted}>
              {t("setInConfig")}
            </p>
          )}
        </section>
      )}
      <ProtectAll />
      <DreamingDefaults />
    </div>
  );
}

/** Whether people hand each other tasks on this gateway (issue #465). */
function TasksSwitch() {
  const t = useTranslations("settings");
  const [view, setView] = useState<{ enabled: boolean; editable: boolean } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    api.tasks.switch().then(setView, (e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }, []);
  async function toggle(on: boolean) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.tasks.setSwitch(on));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  const muted = { color: "var(--color-body)" };
  if (!view && !error) return null;
  return (
    <section className="card mb-6 px-4 py-4" aria-labelledby="tasks-title">
      <h2 id="tasks-title" className="display-h3 mb-2">
        {t("tasks.title")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t.rich("tasks.body", {
          code: (chunks) => <span className="font-mono">{chunks}</span>,
        })}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      {view && (
        <>
          <label className="inline-flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={view.enabled}
              disabled={saving || !view.editable}
              onChange={(e) => void toggle(e.target.checked)}
            />
            {t("tasks.toggle")}
          </label>
          {!view.editable && (
            <p className="mt-1 text-xs" style={muted}>
              {t("setInConfig")}
            </p>
          )}
        </>
      )}
    </section>
  );
}

/** Protect every agent's secrets (issue #233). */
function ProtectAll() {
  const t = useTranslations("settings");
  const [view, setView] = useState<SecretsSettingsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    api.secrets.settings().then(setView, (e: unknown) =>
      setError(e instanceof Error ? e.message : String(e)),
    );
  }, []);
  async function toggle(on: boolean) {
    setSaving(true);
    setError(null);
    try {
      setView(await api.secrets.setProtectAll(on));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  const muted = { color: "var(--color-body)" };
  if (!view) {
    return error ? (
      <p className="mt-6 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
        {error}
      </p>
    ) : null;
  }
  return (
    <section className="mt-6 card px-4 py-4" aria-labelledby="protect-title">
      <h2 id="protect-title" className="display-h3 mb-2">
        {t("protect.title")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t.rich("protect.body", {
          code: (chunks) => <span className="font-mono">{chunks}</span>,
        })}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      {!view.available && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {t("protect.unavailable")}
        </p>
      )}
      <label className="inline-flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={view.protect}
          disabled={saving || !view.editable}
          onChange={(e) => void toggle(e.target.checked)}
        />
        {t("protect.toggle")}
      </label>
      {!view.editable && (
        <p className="mt-1 text-xs" style={muted}>
          {t("setInConfig")}
        </p>
      )}
    </section>
  );
}

/** Dreaming passes' defaults, for the agents that set none (issue #336). */
function DreamingDefaults() {
  const t = useTranslations("settings");
  const [view, setView] = useState<DreamingDefaultsView | null>(null);
  const [every, setEvery] = useState(24);
  const [savedEvery, setSavedEvery] = useState(24);
  const [idle, setIdle] = useState("60");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    api.workspace.dreamingDefaults().then(
      (v) => {
        setView(v);
        setEvery(v.every_hours);
        setSavedEvery(v.every_hours);
        setIdle(String(v.idle_minutes));
      },
      (e: unknown) => setError(e instanceof Error ? e.message : String(e)),
    );
  }, []);
  async function save() {
    const minutes = Number(idle);
    if (!idle.trim() || !Number.isInteger(minutes) || minutes < 0) {
      setError(t("dreaming.idleInvalid"));
      return;
    }
    setSaving(true);
    setError(null);
    setSaved(false);
    try {
      setView(await api.workspace.setDreamingDefaults(every, minutes));
      setSavedEvery(every);
      setSaved(true);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }
  const muted = { color: "var(--color-body)" };
  if (!view) {
    return error ? (
      <p className="mt-6 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
        {error}
      </p>
    ) : null;
  }
  // The listed choices, and the one saved if it is not listed.
  const choices = [...DREAMING_EVERY];
  for (const hours of [every, savedEvery]) {
    if (!choices.includes(hours)) {
      choices.push(hours);
    }
  }
  // What `hours` between dreaming passes reads as.
  const everyLabel = (hours: number): string => {
    switch (hours) {
      case 0:
        return t("dreaming.never");
      case 24:
        return t("dreaming.everyDay");
      case 72:
        return t("dreaming.everyThreeDays");
      case 168:
        return t("dreaming.everyWeek");
      default:
        return t("dreaming.everyHours", { hours });
    }
  };
  return (
    <section className="mt-6 card px-4 py-4" aria-labelledby="dreaming-title">
      <h2 id="dreaming-title" className="display-h3 mb-2">
        {t("dreaming.title")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t.rich("dreaming.body", {
          code: (chunks) => <span className="font-mono">{chunks}</span>,
        })}
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-end gap-4">
        <label className="grid gap-1 text-sm">
          {t("dreaming.howOften")}
          <select
            value={every}
            onChange={(e) => setEvery(Number(e.target.value))}
            className="input"
            style={{ maxWidth: 200 }}
            disabled={!view.editable}
          >
            {choices.map((hours) => (
              <option key={hours} value={hours}>
                {everyLabel(hours)}
              </option>
            ))}
          </select>
        </label>
        <label className="grid gap-1 text-sm">
          {t("dreaming.idle")}
          <input
            type="number"
            min={0}
            max={10080}
            value={idle}
            onChange={(e) => setIdle(e.target.value)}
            className="input"
            style={{ maxWidth: 160 }}
            disabled={!view.editable || every === 0}
          />
        </label>
        <button
          type="button"
          className="btn-primary"
          disabled={saving || !view.editable}
          onClick={() => void save()}
        >
          {saving ? t("dreaming.saving") : t("dreaming.save")}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? t("dreaming.saved") : ""}
        </span>
      </div>
      {!view.editable && (
        <p className="mt-1 text-xs" style={muted}>
          {t("setInConfig")}
        </p>
      )}
    </section>
  );
}
