"use client";

/**
 * Widgets: a tile answers one question at a glance and opens a sheet with
 * what is behind it. The agent's settings and memory pages use them; their
 * look is in globals.css (`.tile`, `dialog.sheet`).
 */

import { useEffect, useRef, useState } from "react";
import { X, type LucideIcon } from "lucide-react";
import { useTranslations } from "use-intl";

/** Copy a text, and whether it was just copied, for the button (`from`)
 *  to say so. */
export function useCopy(): [boolean, (text: string, from: Element) => Promise<void>] {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );
  async function copy(text: string, from: Element) {
    let done = true;
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // No clipboard on a page over plain http, or no permission: select
      // the text and have the browser copy it. In the open dialog the
      // button is in, as nothing outside it can be selected.
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      (from.closest("dialog") ?? document.body).appendChild(ta);
      ta.select();
      try {
        done = document.execCommand("copy");
      } catch {
        done = false;
      }
      ta.remove();
    }
    if (!done) return;
    setCopied(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopied(false), 1200);
  }
  return [copied, copy];
}

/** One question, answered at a glance, opening the sheet behind it. */
export function Tile({
  size,
  icon: Icon,
  label,
  pill,
  selected,
  sheet = true,
  onOpen,
  children,
}: {
  size: "s" | "m" | "l";
  icon: LucideIcon;
  label: string;
  pill?: React.ReactNode;
  /** Given, the tile picks what the page shows rather than opening a sheet. */
  selected?: boolean;
  /** Whether it opens a sheet (not a view of the page or another page). */
  sheet?: boolean;
  onOpen: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      className={size === "s" ? "tile" : `tile tile-${size}`}
      aria-haspopup={sheet && selected === undefined ? "dialog" : undefined}
      aria-pressed={selected}
      onClick={onOpen}
    >
      <span className="tile-head">
        <Icon aria-hidden="true" strokeWidth={1.6} />
        <span className="tile-label">{label}</span>
        {pill}
      </span>
      {children}
    </button>
  );
}

/**
 * A modal dialog over the page, from the bottom on a phone. Its contents
 * load when it first opens and stay, so a draft survives closing it.
 * Escape, the close button and a click beside it close it, and focus goes
 * back to what opened it.
 */
export function Sheet({
  id,
  title,
  icon: Icon,
  open,
  onClose,
  note,
  children,
}: {
  id: string;
  title: string;
  icon: LucideIcon;
  open: boolean;
  onClose: () => void;
  /** The footer's word beside done. */
  note?: React.ReactNode;
  children: React.ReactNode;
}) {
  const t = useTranslations("widgets.sheet");
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [seen, setSeen] = useState(open);
  if (open && !seen) setSeen(true);
  // A click beside it closes it: one that started there, not a drag out of
  // a field or a textarea's resize handle.
  const pressedOutside = useRef(false);
  useEffect(() => {
    const d = dialog.current;
    if (!d) return;
    if (open && !d.open) {
      d.showModal();
      heading.current?.focus();
    } else if (!open && d.open) {
      d.close();
    }
  }, [open]);
  return (
    <dialog
      ref={dialog}
      id={`sheet-${id}`}
      className="sheet"
      aria-labelledby={`sheet-${id}-title`}
      // Closed by the page (another sheet opened, the address changed):
      // nothing more to do; by Escape: as the close button.
      onClose={() => {
        if (open) onClose();
      }}
      onMouseDown={(e) => {
        pressedOutside.current = e.target === dialog.current;
      }}
      onClick={(e) => {
        if (e.target === dialog.current && pressedOutside.current) onClose();
        pressedOutside.current = false;
      }}
    >
      <div className="sheet-head">
        <Icon aria-hidden="true" strokeWidth={1.6} />
        <h2 id={`sheet-${id}-title`} ref={heading} tabIndex={-1} className="display-h3">
          {title}
        </h2>
        <button type="button" className="sheet-close" aria-label={t("close")} onClick={onClose}>
          <X aria-hidden="true" size={16} strokeWidth={1.8} />
        </button>
      </div>
      <div className="sheet-body">{seen && children}</div>
      <div className="sheet-foot">
        <span className="sheet-foot-note">{note}</span>
        <button type="button" className="btn-primary" onClick={onClose}>
          {t("done")}
        </button>
      </div>
    </dialog>
  );
}
