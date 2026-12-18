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
import { api, type ChangedFile, type ChangedFiles } from "@/lib/api";

/** Go on with these put back (none: the files stay), or `null`: do not. */
export type FilesAnswer = ChangedFile[] | null;

export function RestoreFilesDialog({
  changed: { files, more, partial },
  refused,
  onAnswer,
}: {
  changed: ChangedFiles;
  /** For which none was put back just now. */
  refused: string[];
  onAnswer: (answer: FilesAnswer) => void;
}) {
  const t = useTranslations("widgets.restore");
  const dialog = useRef<HTMLDialogElement>(null);
  const title = useRef<HTMLHeadingElement>(null);
  const [chosen, setChosen] = useState(
    () => new Set(files.filter((f) => f.restorable && !f.why).map((f) => f.path)),
  );
  useEffect(() => {
    const d = dialog.current;
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (d && !d.open) d.showModal();
    // Not a button: Enter puts nothing back unread.
    title.current?.focus();
    return () => {
      if (d?.open) d.close();
      before?.focus();
    };
  }, []);
  const did = { added: t("added"), changed: t("changed"), deleted: t("deleted") };
  const why = {
    not_kept: t("notKept"),
    blocked: t("blocked"),
    moved: t("moved"),
    uncertain: t("uncertain"),
    between: t("between"),
    since: t("since"),
    partial: t("partial"),
    only_copy: null,
  };
  // Put back without any of the files that held it, what this one holds would
  // be gone from the workspace, unless another that holds it too stays.
  const content = (f: ChangedFile) => f.now.slice(f.now.lastIndexOf(":") + 1);
  const staying = new Map<string, number>();
  for (const f of files) {
    if (!chosen.has(f.path)) staying.set(content(f), (staying.get(content(f)) ?? 0) + 1);
  }
  const onlyCopy = (f: ChangedFile) =>
    (chosen.has(f.path) || f.why === "only_copy") &&
    (f.holds_foreign || (f.holds?.length ?? 0) > 0) &&
    !f.holds?.some((at) => chosen.has(files[at].path)) &&
    (staying.get(content(f)) ?? 0) === (chosen.has(f.path) ? 0 : 1);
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
          <h2 ref={title} id="restore-title" tabIndex={-1} className="display-h3 outline-none">
            {t("title")}
          </h2>
          <p id="restore-body" className="mt-2 text-sm">
            {t("body")}
          </p>
          {partial && (
            <p className="mt-2 text-sm" style={{ color: "var(--color-attention-text)" }}>
              {t("partialAll")}
            </p>
          )}
          {refused.length > 0 && (
            <p className="mt-2 text-sm" role="alert" style={{ color: "var(--color-attention-text)" }}>
              {t("refused", { files: refused.join(", ") })}
            </p>
          )}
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
                    {f.why && why[f.why] && (
                      <span className="block text-xs" style={{ color: "var(--color-attention-text)" }}>
                        {why[f.why]}
                      </span>
                    )}
                    {onlyCopy(f) && (
                      <span className="block text-xs" style={{ color: "var(--color-danger)" }}>
                        {f.holds?.length
                          ? t("onlyCopy", { file: files[f.holds[0]].path })
                          : t("onlyCopyForeign")}
                      </span>
                    )}
                  </span>
                </label>
              </li>
            ))}
          </ul>
          {more > 0 && (
            <p className="mt-2 text-xs" style={{ color: "var(--color-body)" }}>
              {t("more", { count: String(more) })}
            </p>
          )}
        </div>
        <div className="sheet-foot flex-wrap">
          <button type="button" className="btn-ghost" onClick={() => onAnswer(null)}>
            {t("cancel")}
          </button>
          <span className="sheet-foot-note" />
          <button type="button" className="btn-ghost" onClick={() => onAnswer([])}>
            {t("keep")}
          </button>
          <button type="submit" className="btn-primary" disabled={chosen.size === 0}>
            {t("restore", { count: String(chosen.size) })}
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** What was put back, with an undo: of all of it, or, when some changed
 * since, of the rest. */
export function RestoredNote({
  agentId,
  chat,
  id,
  files,
}: {
  agentId: string;
  chat: string;
  id: string;
  files: string[];
}) {
  const t = useTranslations("widgets.restore");
  const [state, setState] = useState<"done" | "undoing" | "undone" | "gone">("done");
  const [aside, setAside] = useState<string[]>([]);
  const [changed, setChanged] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const rest = files.filter((f) => !changed.includes(f));
  async function undo() {
    setState("undoing");
    setError(null);
    try {
      const r = await api.chats.restoreFiles(agentId, chat, { kind: "undo", id, except: changed });
      setAside(r.aside);
      if (r.skipped.length > 0) {
        setChanged([...changed, ...r.skipped]);
        setState("done");
      } else {
        // Forgotten since, or undone elsewhere.
        setState(r.id ? "undone" : "gone");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setState("done");
    }
  }
  return (
    <div
      className="self-start rounded px-3 py-2 text-xs"
      role="status"
      style={{ background: "var(--color-purple-tint)", color: "var(--color-label)" }}
    >
      <p className="wrap-anywhere">
        {state === "undone"
          ? t("undone", { count: String(rest.length) })
          : t("restored", { count: String(files.length), files: files.slice(0, 5).join(", ") })}
        {files.length > 5 && state !== "undone" && "…"}
        {rest.length > 0 && (state === "done" || state === "undoing") && (
          <button
            type="button"
            className="ml-2 inline-flex items-center gap-1 underline disabled:opacity-40"
            disabled={state === "undoing"}
            onClick={() => void undo()}
          >
            <Undo2 size={12} aria-hidden="true" />
            {state === "undoing" ? t("undoing") : changed.length > 0 ? t("undoRest") : t("undo")}
          </button>
        )}
      </p>
      {aside.length > 0 && <p className="wrap-anywhere">{t("leftAside", { files: aside.join(", ") })}</p>}
      {state === "gone" && <p>{t("gone")}</p>}
      {changed.length > 0 && <p className="wrap-anywhere">{t("skipped", { files: changed.join(", ") })}</p>}
      {error && <p style={{ color: "var(--color-danger)" }}>{error}</p>}
    </div>
  );
}
