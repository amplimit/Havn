"use client";

/**
 * Installing skills in an agent (issue #442): from a file dropped or picked,
 * or an address. What comes is shown first, its SKILL.md as the plain text
 * it is, for a skill is put in front of the agent and its scripts may be
 * run; what is ticked is then installed, and works from the next message.
 */

import { useEffect, useRef, useState } from "react";
import { FileUp } from "lucide-react";
import { useTranslations } from "use-intl";
import { api, type InstallOutcome, type SkillPackage, type SkillToInstall } from "@/lib/api";

/** A skill's hash, which the rules on skills tell it by. */
export function SkillHash({ sha256 }: { sha256: string }) {
  const t = useTranslations("widgets.install");
  return (
    <p className="mt-1 font-mono text-xs wrap-anywhere" style={{ color: "var(--color-body)" }}>
      {t("hash")} {sha256}
    </p>
  );
}

/** What the gateway takes. */
const MAX_BYTES = 25 * 1024 * 1024;

/** `agentId`: `null` for the skills every agent is given. */
export function InstallSkills({ agentId, onInstalled }: { agentId: string | null; onInstalled: () => void }) {
  const t = useTranslations("widgets.install");
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [over, setOver] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [shown, setShown] = useState<SkillPackage | null>(null);
  const [done, setDone] = useState<string[]>([]);
  const picker = useRef<HTMLInputElement>(null);

  async function look(get: () => Promise<SkillPackage>) {
    if (busy) return;
    setBusy(true);
    setError(null);
    setDone([]);
    try {
      setShown(await get());
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  function take(files: FileList | null) {
    if (!files || files.length === 0) return;
    if (files.length > 1) {
      setError(t("oneFile"));
      return;
    }
    if (files[0].size > MAX_BYTES) {
      setError(t("tooLarge", { size: String(MAX_BYTES / (1024 * 1024)) }));
      return;
    }
    void look(() => api.skills.upload(agentId, files[0]));
  }

  return (
    <section className="mb-10">
      <h2 className="display-h3 mb-3">{t("heading")}</h2>
      <div
        className="rounded px-4 py-5"
        style={{
          border: `1px dashed ${over ? "var(--color-purple)" : "var(--color-border-purple)"}`,
          background: over ? "var(--color-purple-tint)" : undefined,
        }}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false);
        }}
        onDrop={(e) => {
          e.preventDefault();
          setOver(false);
          take(e.dataTransfer.files);
        }}
      >
        <div className="flex flex-wrap items-center gap-3 text-sm">
          <button
            type="button"
            className="btn-ghost inline-flex items-center gap-2"
            disabled={busy}
            onClick={() => picker.current?.click()}
          >
            <FileUp size={16} className="shrink-0" aria-hidden="true" /> {t("choose")}
          </button>
          <span style={{ color: "var(--color-body)" }}>{t("drop")}</span>
          <input
            ref={picker}
            type="file"
            hidden
            accept=".md,.zip,.tar.gz,.tgz,.gz"
            aria-label={t("choose")}
            onChange={(e) => {
              take(e.target.files);
              e.target.value = "";
            }}
          />
        </div>
        <form
          className="mt-3 flex flex-wrap items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const url = address.trim();
            if (url) void look(() => api.skills.fetch(agentId, url));
          }}
        >
          <input
            className="input min-w-0 flex-1 basis-64"
            type="url"
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            placeholder={t("addressPlaceholder")}
            aria-label={t("address")}
            disabled={busy}
          />
          <button type="submit" className="btn-ghost" disabled={busy || !address.trim()}>
            {busy ? t("looking") : t("look")}
          </button>
        </form>
        <p className="mt-2 text-xs" style={{ color: "var(--color-body)" }}>
          {t("hint")}
        </p>
      </div>
      <div role="status" className="mt-2 text-sm">
        {error && <p style={{ color: "var(--color-danger)" }}>{error}</p>}
        {done.length > 0 && (
          <p style={{ color: "var(--color-success-text)" }}>{t("done", { names: done.join(", ") })}</p>
        )}
      </div>
      {shown && (
        <PackageDialog
          key={shown.id}
          agentId={agentId}
          shown={shown}
          onClose={(names) => {
            setShown(null);
            void api.skills.dismiss(agentId, shown.id).catch(() => {});
            if (names.length === 0) return;
            setDone(names);
            setAddress("");
            onInstalled();
          }}
        />
      )}
    </section>
  );
}

function PackageDialog({
  agentId,
  shown,
  onClose,
}: {
  agentId: string | null;
  shown: SkillPackage;
  /** With the names of those installed. */
  onClose: (names: string[]) => void;
}) {
  const t = useTranslations("widgets.install");
  const dialog = useRef<HTMLDialogElement>(null);
  const only = shown.skills.length === 1 && !shown.skills[0].problem;
  const [ticked, setTicked] = useState(() => new Set(only ? [0] : []));
  const [given, setGiven] = useState<Record<number, { name: string; description: string }>>(() =>
    Object.fromEntries(
      shown.skills
        .filter((s) => s.lacks_name || s.lacks_description)
        .map((s) => [s.index, { name: s.name ?? "", description: s.description ?? "" }]),
    ),
  );
  const [outcomes, setOutcomes] = useState<Record<number, InstallOutcome>>({});
  const [installed, setInstalled] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const d = dialog.current;
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (d && !d.open) d.showModal();
    return () => {
      if (d?.open) d.close();
      before?.focus();
    };
  }, []);

  const wanted: SkillToInstall[] = shown.skills
    .filter((s) => ticked.has(s.index) && !outcomes[s.index]?.installed)
    .map((s) => ({
      index: s.index,
      // Ticked with the note of what it replaces in sight.
      replace: outcomes[s.index]?.taken ?? s.replaces,
      ...given[s.index],
    }));
  const missing = wanted.some((w) => given[w.index] && !(w.name?.trim() && w.description?.trim()));

  // With another name, it takes the place of another, or of none.
  function rename(index: number, name: string) {
    setGiven({ ...given, [index]: { ...given[index], name } });
    setOutcomes(Object.fromEntries(Object.entries(outcomes).filter(([at]) => Number(at) !== index)));
  }

  async function install() {
    setBusy(true);
    setError(null);
    try {
      const result = await api.skills.install(agentId, shown.id, wanted);
      const names = [...installed, ...result.flatMap((o) => (o.installed ? [o.installed[0]] : []))];
      setInstalled(names);
      if (result.every((o) => o.installed)) {
        onClose(names);
        return;
      }
      setOutcomes({ ...outcomes, ...Object.fromEntries(result.map((o) => [o.index, o])) });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    setBusy(false);
  }

  return (
    <dialog
      ref={dialog}
      className="sheet install-skills"
      aria-labelledby="install-title"
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) onClose(installed);
      }}
      // Closed by the browser, as a second Esc does whatever it was told:
      // what becomes of the skills is still to be seen.
      onClose={() => {
        const d = dialog.current;
        if (d && !d.open) d.showModal();
      }}
    >
      <form
        className="flex min-h-0 flex-1 flex-col"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy && wanted.length > 0 && !missing) void install();
        }}
      >
        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <h2 id="install-title" className="display-h3">
            {only ? t("titleOne") : t("title", { count: String(shown.skills.length) })}
          </h2>
          <p className="mt-2 text-sm" style={{ color: "var(--color-body)" }}>
            {t("warning")}
            {shown.left_out > 0 && ` ${t("leftOut", { count: String(shown.left_out) })}`}
          </p>
          <ul className="mt-4 grid gap-3">
            {shown.skills.map((s) => {
              const outcome = outcomes[s.index];
              const replaces = outcome?.taken ?? s.replaces;
              const own = given[s.index];
              const label = own?.name || s.name || t("unnamed");
              const lacking = s.lacks_name || s.lacks_description;
              return (
                <li key={s.index} className="card min-w-0 px-4 py-3">
                  <label className="flex items-start gap-3">
                    <input
                      type="checkbox"
                      className="mt-1 shrink-0"
                      checked={ticked.has(s.index)}
                      disabled={Boolean(s.problem) || Boolean(outcome?.installed)}
                      onChange={(e) => {
                        const next = new Set(ticked);
                        if (e.target.checked) next.add(s.index);
                        else next.delete(s.index);
                        setTicked(next);
                      }}
                    />
                    <span className="min-w-0 text-sm">
                      <span className="font-medium wrap-anywhere" style={{ color: "var(--color-heading)" }}>
                        {label}
                      </span>
                      {shown.skills.length > 1 && s.path && (
                        <span className="ml-2 font-mono text-xs wrap-anywhere" style={{ color: "var(--color-body)" }}>
                          {s.path}/
                        </span>
                      )}
                      {s.description && <span className="block wrap-anywhere">{s.description}</span>}
                    </span>
                  </label>
                  {s.unseen > 0 && (
                    <p className="mt-2 text-xs" style={{ color: "var(--color-danger)" }}>
                      {t("unseen", { count: s.unseen })}
                    </p>
                  )}
                  {own && lacking && (
                    <div className="mt-3 grid gap-2 text-sm">
                      <p style={{ color: "var(--color-attention-text)" }}>{t("incomplete")}</p>
                      {s.lacks_name && (
                        <input
                          className="input"
                          value={own.name}
                          disabled={busy || Boolean(outcome?.installed)}
                          aria-label={t("name")}
                          placeholder={t("name")}
                          onChange={(e) => rename(s.index, e.target.value)}
                        />
                      )}
                      {s.lacks_description && (
                        <input
                          className="input"
                          value={own.description}
                          disabled={busy || Boolean(outcome?.installed)}
                          aria-label={t("description")}
                          placeholder={t("description")}
                          onChange={(e) =>
                            setGiven({ ...given, [s.index]: { ...own, description: e.target.value } })
                          }
                        />
                      )}
                    </div>
                  )}
                  {replaces && !outcome?.installed && (
                    <p className="mt-2 text-xs" style={{ color: "var(--color-attention-text)" }}>
                      {t("replaces", { dir: replaces })}
                    </p>
                  )}
                  {(s.problem || outcome?.error) && (
                    <p className="mt-2 text-xs wrap-anywhere" role="status" style={{ color: "var(--color-danger)" }}>
                      {s.problem ?? outcome?.error}
                    </p>
                  )}
                  {outcome?.installed && (
                    <p className="mt-2 text-xs" style={{ color: "var(--color-success-text)" }}>
                      {t("installed")}
                    </p>
                  )}
                  {s.text && (
                    <details className="mt-2" open={only}>
                      <summary className="cursor-pointer text-xs" style={{ color: "var(--color-purple)" }}>
                        {t("text")}
                      </summary>
                      <pre
                        className="mt-2 overflow-auto whitespace-pre-wrap text-xs leading-relaxed wrap-anywhere"
                        style={{ maxHeight: 280, padding: 12, background: "var(--color-neutral-wash)" }}
                      >
                        {s.text}
                      </pre>
                      {s.sha256 && <SkillHash sha256={s.sha256} />}
                    </details>
                  )}
                  {s.files.length > 0 && (
                    <details className="mt-2">
                      <summary className="cursor-pointer text-xs" style={{ color: "var(--color-purple)" }}>
                        {t("files", { count: s.files.length })}
                      </summary>
                      <ul className="mt-2 grid gap-0.5 overflow-auto font-mono text-xs" style={{ maxHeight: 200 }}>
                        {s.files.map((f) => (
                          <li key={f.path} className="wrap-anywhere">
                            {f.path} <span style={{ color: "var(--color-body)" }}>{size(f.size)}</span>
                            {f.executable && (
                              <span style={{ color: "var(--color-attention-text)" }}> {t("executable")}</span>
                            )}
                          </li>
                        ))}
                      </ul>
                    </details>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
        <div className="sheet-foot">
          <span className="sheet-foot-note" role="status" style={{ color: "var(--color-danger)" }}>
            {error}
          </span>
          <button type="button" className="btn-ghost" disabled={busy} onClick={() => onClose(installed)}>
            {installed.length > 0 ? t("close") : t("cancel")}
          </button>
          <button type="submit" className="btn-primary" disabled={busy || wanted.length === 0 || missing}>
            {busy ? t("installing") : t("install", { count: String(wanted.length) })}
          </button>
        </div>
      </form>
    </dialog>
  );
}

function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
