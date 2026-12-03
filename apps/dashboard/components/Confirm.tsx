"use client";

/**
 * Asking before an action, in a dialog of the dashboard's own rather than
 * the browser's: `if (!(await confirmed({...}))) return;`. One
 * `ConfirmHost`, in the layout, shows the question asked last. An action
 * that cannot be undone can ask for a name to be typed first.
 */

import { useEffect, useRef, useState } from "react";
import { useTranslations } from "use-intl";

export type Question = {
  title: string;
  /** What happens, in a sentence or two. */
  body?: React.ReactNode;
  /** The word on the button that does it, such as "delete". */
  action: string;
  /** It cannot be undone: the button is red, and Cancel has the focus. */
  danger?: boolean;
  /** Typed exactly, this lets the action go: the name of what goes. */
  typeToConfirm?: string;
};

type Asking = { question: Question; answer: (ok: boolean) => void; key: number };

let show: ((asking: Asking | null) => void) | null = null;
let current: Asking | null = null;
let count = 0;

/** Whether the person says yes to `question`; no when nothing can ask. */
export function confirmed(question: Question): Promise<boolean> {
  if (!show) return Promise.resolve(false);
  current?.answer(false);
  return new Promise((resolve) => {
    count += 1;
    const asking: Asking = {
      question,
      key: count,
      answer: (ok) => {
        if (current === asking) {
          current = null;
          show?.(null);
        }
        resolve(ok);
      },
    };
    current = asking;
    show?.(asking);
  });
}

/** Where the questions show; one, in the layout. */
export function ConfirmHost() {
  const [asking, setAsking] = useState<Asking | null>(null);
  useEffect(() => {
    show = setAsking;
    return () => {
      show = null;
      current?.answer(false);
    };
  }, []);
  if (!asking) return null;
  return <ConfirmDialog key={asking.key} question={asking.question} onAnswer={asking.answer} />;
}

function ConfirmDialog({ question, onAnswer }: { question: Question; onAnswer: (ok: boolean) => void }) {
  const t = useTranslations("widgets.confirm");
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const action = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [typed, setTyped] = useState("");
  const { title, body, danger, typeToConfirm } = question;
  const ready = typeToConfirm === undefined || typed === typeToConfirm;
  useEffect(() => {
    const d = dialog.current;
    // Focus goes back where it was once the question is answered.
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (d && !d.open) d.showModal();
    (typeToConfirm !== undefined ? input : danger ? cancel : action).current?.focus();
    return () => {
      if (d?.open) d.close();
      before?.focus();
    };
  }, [danger, typeToConfirm]);
  return (
    <dialog
      ref={dialog}
      className="sheet confirm"
      aria-labelledby="confirm-title"
      aria-describedby={body ? "confirm-body" : undefined}
      // Escape: as Cancel.
      onCancel={(e) => {
        e.preventDefault();
        onAnswer(false);
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) onAnswer(true);
        }}
      >
        <div className="confirm-text">
          <h2 id="confirm-title" className="display-h3">
            {title}
          </h2>
          {body && (
            <div id="confirm-body" className="mt-2 text-sm" style={{ whiteSpace: "pre-wrap" }}>
              {body}
            </div>
          )}
          {typeToConfirm !== undefined && (
            <label className="mt-4 grid gap-1.5 text-sm">
              <span>
                {t.rich("typeToConfirm", {
                  name: typeToConfirm,
                  code: (chunks) => (
                    <span className="font-mono font-semibold" style={{ color: "var(--color-heading)" }}>
                      {chunks}
                    </span>
                  ),
                })}
              </span>
              <input
                ref={input}
                className="input font-mono"
                value={typed}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setTyped(e.target.value)}
              />
            </label>
          )}
        </div>
        <div className="sheet-foot">
          <span className="sheet-foot-note" />
          <button ref={cancel} type="button" className="btn-ghost" onClick={() => onAnswer(false)}>
            {t("cancel")}
          </button>
          <button ref={action} type="submit" className={danger ? "btn-danger-solid" : "btn-primary"} disabled={!ready}>
            {question.action}
          </button>
        </div>
      </form>
    </dialog>
  );
}
