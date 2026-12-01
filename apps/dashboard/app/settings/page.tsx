"use client";

import { useEffect, useState } from "react";
import {
  DREAMING_EVERY,
  api,
  dreamingEvery,
  type BrowseView,
  type DreamingDefaultsView,
  type SecretsSettingsView,
} from "@/lib/api";

/** `/settings` — the gateway's own settings, written to its config.toml. */
export default function SettingsPage() {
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
      <h1 className="display-h2 mb-2">gateway settings</h1>
      <p className="mb-8 text-sm" style={muted}>
        Settings of the whole gateway, kept in its config.toml.
      </p>
      {error && (
        <p className="mb-4 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {browse && (
        <section className="card px-4 py-4" aria-labelledby="browse-title">
          <h2 id="browse-title" className="display-h3 mb-2">
            workspace browsing
          </h2>
          <p className="mb-3 text-sm" style={muted}>
            On, each agent&apos;s owner can browse its workspace from the dashboard, read-only,
            unless they turn it off for that agent. Off, no agent&apos;s workspace can be
            browsed. Written to <span className="font-mono">[workspace] browse</span>.
          </p>
          <label className="inline-flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={browse.browse}
              disabled={saving || !browse.editable}
              onChange={(e) => void toggle(e.target.checked)}
            />
            let owners browse their agents&apos; workspaces
          </label>
          {!browse.editable && (
            <p className="mt-1 text-xs" style={muted}>
              With trust_header on, this is set in config.toml.
            </p>
          )}
        </section>
      )}
      <ProtectAll />
      <DreamingDefaults />
    </div>
  );
}

/** Protect every agent's secrets (issue #233). */
function ProtectAll() {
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
      <p className="mt-6 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
        {error}
      </p>
    ) : null;
  }
  return (
    <section className="mt-6 card px-4 py-4" aria-labelledby="protect-title">
      <h2 id="protect-title" className="display-h3 mb-2">
        protected secrets
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        On, every agent holds a placeholder for each of its secrets, never the value. The egress
        proxy puts the value in only in HTTPS requests to the hosts each secret is bound to, so a
        secret works only through the proxy and only there; no owner can turn it off for an agent.
        Off, each owner chooses for their own agents. Agents get it at their next start. Written to{" "}
        <span className="font-mono">[secrets] protect</span>.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      {!view.available && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          The egress proxy does not run on this gateway, or has no CA: a protected secret reaches no
          host here.
        </p>
      )}
      <label className="inline-flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={view.protect}
          disabled={saving || !view.editable}
          onChange={(e) => void toggle(e.target.checked)}
        />
        protect every agent&apos;s secrets
      </label>
      {!view.editable && (
        <p className="mt-1 text-xs" style={muted}>
          With trust_header on, this is set in config.toml.
        </p>
      )}
    </section>
  );
}

/** Dreaming passes' defaults, for the agents that set none (issue #336). */
function DreamingDefaults() {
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
      setError("The wait is a whole number of minutes.");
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
      <p className="mt-6 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
        {error}
      </p>
    ) : null;
  }
  // The listed choices, and the one saved if it is not listed.
  const choices = [...DREAMING_EVERY];
  for (const hours of [every, savedEvery]) {
    if (!choices.some((c) => c.hours === hours)) {
      choices.push({ hours, label: dreamingEvery(hours) });
    }
  }
  return (
    <section className="mt-6 card px-4 py-4" aria-labelledby="dreaming-title">
      <h2 id="dreaming-title" className="display-h3 mb-2">
        dreaming
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        How often each agent checks what it saved about its owner against the owner&apos;s own
        chats, and how long it waits without a message first, for agents whose owner set none on
        the agent&apos;s settings page. A pass runs on the agent&apos;s model, only after its owner
        wrote since the last. Written to <span className="font-mono">[dreaming]</span>.
      </p>
      {error && (
        <p className="mb-2 text-sm" role="alert" style={{ color: "var(--color-ruby)" }}>
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-end gap-4">
        <label className="grid gap-1 text-sm">
          how often
          <select
            value={every}
            onChange={(e) => setEvery(Number(e.target.value))}
            className="input"
            style={{ maxWidth: 200 }}
            disabled={!view.editable}
          >
            {choices.map((c) => (
              <option key={c.hours} value={c.hours}>
                {c.label}
              </option>
            ))}
          </select>
        </label>
        <label className="grid gap-1 text-sm">
          after no message for (minutes)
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
          {saving ? "saving…" : "save"}
        </button>
        <span className="text-xs" style={{ color: "var(--color-success-text)" }} role="status">
          {saved ? "saved" : ""}
        </span>
      </div>
      {!view.editable && (
        <p className="mt-1 text-xs" style={muted}>
          With trust_header on, this is set in config.toml.
        </p>
      )}
    </section>
  );
}
