"use client";

/**
 * Asking, before a message is edited or a reply written again, what becomes
 * of the files the replies it replaces changed (issue #441): each with what
 * was done to it, ticked when putting it back undoes just that. And the
 * note of what was put back, which undoes it.
 */

import { useEffect, useRef, useState } from "react";
import { Undo2 } from "lucide-react";
import { useTranslations } from "use-intl";
import { api, type ChangedFile } from "@/lib/api";

/** Go on with these put back (none: the files stay), or `null`: do not. */
export type FilesAnswer = ChangedFile[] | null;

export function RestoreFilesDialog({
  files,
  onAnswer,
}: {
  files: ChangedFile[];
  onAnswer: (answer: FilesAnswer) => void;
}) {
  const t = useTranslations("widgets.restore");
  const dialog = useRef<HTMLDialogElement>(null);
  const first = useRef<HTMLButtonElement>(null);
  const [chosen, setChosen] = useState(
    () => new Set(files.filter((f) => f.restorable && !f.why).map((f) => f.path)),
  );
  useEffect(() => {
    const d = dialog.current;
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (d && !d.open) d.showModal();
    first.current?.focus();
    return () => {
      if (d?.open) d.close();
      before?.focus();
    };
  }, []);
  const did = { added: t("added"), changed: t("changed"), deleted: t("deleted") };
  const why = {
    not_kept: t("notKept"),
    uncertain: t("uncertain"),
    between: t("between"),
    since: t("since"),
  };
  return (
    <dialog
      ref={dialog}
      className="sheet confirm restore-files"
      aria-labelledby="restore-title"
      aria-describedby="restore-body"
      onCancel={(e) => {
        e.preventDefault();
        onAnswer(null);
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onAnswer(files.filter((f) => chosen.has(f.path)));
        }}
      >
        <div className="confirm-text">
          <h2 id="restore-title" className="display-h3">
            {t("title")}
          </h2>
          <p id="restore-body" className="mt-2 text-sm">
            {t("body")}
          </p>
          <ul className="mt-3 grid gap-1 overflow-y-auto" style={{ maxHeight: "min(320px, 45vh)" }}>
            {files.map((f) => (
              <li key={f.path}>
                <label className="flex items-start gap-2 py-1 text-sm">
                  <input
                    type="checkbox"
                    className="mt-1 shrink-0"
                    checked={chosen.has(f.path)}
                    disabled={!f.restorable}
                    onChange={(e) => {
                      const next = new Set(chosen);
                      if (e.target.checked) next.add(f.path);
                      else next.delete(f.path);
                      setChosen(next);
                    }}
                  />
                  <span className="min-w-0">
                    <span className="font-mono text-[13px] wrap-anywhere">{f.path}</span>{" "}
                    <span className="text-xs" style={{ color: "var(--color-body)" }}>
                      {did[f.did]}
                    </span>
                    {f.why && (
                      <span className="block text-xs" style={{ color: "var(--color-attention-text)" }}>
                        {why[f.why]}
                      </span>
                    )}
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </div>
        <div className="sheet-foot flex-wrap">
          <button type="button" className="btn-ghost" onClick={() => onAnswer(null)}>
            {t("cancel")}
          </button>
          <span className="sheet-foot-note" />
          <button type="button" className="btn-ghost" onClick={() => onAnswer([])}>
            {t("keep")}
          </button>
          <button ref={first} type="submit" className="btn-primary" disabled={chosen.size === 0}>
            {t("restore", { count: String(chosen.size) })}
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** What was put back, with an undo. */
export function RestoredNote({
  agentId,
  chat,
  id,
  files,
  skipped,
}: {
  agentId: string;
  chat: string;
  /** To undo it by; none when nothing was put back. */
  id: string | null;
  files: string[];
  skipped: string[];
}) {
  const t = useTranslations("widgets.restore");
  const [state, setState] = useState<"done" | "undoing" | "undone">("done");
  const [left, setLeft] = useState(skipped);
  const [error, setError] = useState<string | null>(null);
  async function undo() {
    if (!id) return;
    setState("undoing");
    setError(null);
    try {
      const r = await api.chats.restoreFiles(agentId, chat, { kind: "undo", id });
      setLeft(r.skipped);
      setState("undone");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setState("done");
    }
  }
  return (
    <div
      className="self-start rounded px-3 py-2 text-xs"
      role="status"
      style={{ background: "rgba(83, 58, 253, 0.06)", color: "var(--color-label)" }}
    >
      {files.length > 0 && (
        <p>
          {state === "undone"
            ? t("undone")
            : t("restored", { count: String(files.length), files: files.slice(0, 5).join(", ") })}
          {files.length > 5 && state !== "undone" && "…"}
          {id && state !== "undone" && (
            <button
              type="button"
              className="ml-2 inline-flex items-center gap-1 underline disabled:opacity-40"
              disabled={state === "undoing"}
              onClick={() => void undo()}
            >
              <Undo2 size={12} aria-hidden="true" />
              {state === "undoing" ? t("undoing") : t("undo")}
            </button>
          )}
        </p>
      )}
      {left.length > 0 && <p>{t("skipped", { files: left.join(", ") })}</p>}
      {error && <p style={{ color: "var(--color-ruby)" }}>{error}</p>}
    </div>
  );
}
