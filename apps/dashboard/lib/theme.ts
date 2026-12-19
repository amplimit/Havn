/**
 * Which theme the dashboard is in (issue #497), as this browser keeps it:
 * the user's choice (a copy of what the gateway keeps for them), else the
 * system's, which CSS follows by itself (`color-scheme: light dark`). The
 * script in app/layout.tsx reads the same key before the first paint.
 */

import { api } from "@/lib/api";
import { storageKey } from "@/lib/base";

export const THEMES = ["light", "dark"] as const;
export type Theme = (typeof THEMES)[number];

/** Where this browser keeps the theme last chosen. */
const THEME_KEY = storageKey("lanting.theme");
// Without storage, the choice lasts while the page is open.
let chosenHere: Theme | null = null;
const listeners = new Set<() => void>();

export function isTheme(value: unknown): value is Theme {
  return typeof value === "string" && (THEMES as readonly string[]).includes(value);
}

export function chosen(): Theme | null {
  try {
    const value = localStorage.getItem(THEME_KEY);
    return isTheme(value) ? value : null;
  } catch {
    return chosenHere;
  }
}

/** Where this browser notes a choice the gateway has not taken yet. */
const UNSAVED_KEY = storageKey("lanting.theme.unsaved");
let unsavedHere = false;

/** Whether the choice here is one the gateway has not taken yet. */
export function unsaved(): boolean {
  try {
    return localStorage.getItem(UNSAVED_KEY) === "1";
  } catch {
    return unsavedHere;
  }
}

export function noteUnsaved(value: boolean) {
  unsavedHere = value;
  try {
    if (value) localStorage.setItem(UNSAVED_KEY, "1");
    else localStorage.removeItem(UNSAVED_KEY);
  } catch {
    // Noted for this page only.
  }
}

/** Show `theme`, or the system's for `null`, at once, without transitions. */
export function apply(theme: Theme | null) {
  const root = document.documentElement;
  if ((root.dataset.theme ?? null) === theme) return;
  root.setAttribute("data-theme-switching", "");
  if (theme === null) delete root.dataset.theme;
  else root.dataset.theme = theme;
  // Styled once with the new colours before transitions are back.
  void getComputedStyle(document.body).color;
  setTimeout(() => root.removeAttribute("data-theme-switching"), 1);
}

export function keep(theme: Theme | null) {
  chosenHere = theme;
  try {
    if (theme === null) localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, theme);
  } catch {
    // Kept for this page only.
  }
  apply(theme);
  for (const listener of listeners) listener();
}

export function onChange(listener: () => void): () => void {
  const fromElsewhere = () => {
    apply(chosen());
    listener();
  };
  listeners.add(listener);
  window.addEventListener("storage", fromElsewhere);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", fromElsewhere);
  };
}

/** Tell the gateway the user's choice; until it takes it, it is noted here as not taken. */
function tell(theme: Theme | null) {
  noteUnsaved(true);
  api.setTheme(theme).then(
    () => {
      if (chosen() === theme) noteUnsaved(false);
    },
    () => {
      // Told again when the dashboard next opens.
    },
  );
}

// Choices made on this page, so an answer asked for before one is not
// taken over it.
let made = 0;

export function choicesMade(): number {
  return made;
}

/** Choose `theme`, or `null` for the system's. */
export function choose(theme: Theme | null) {
  made += 1;
  keep(theme);
  tell(theme);
}

/**
 * The gateway's is the user's choice (`theirs`, from `/me`); this browser's
 * is only a copy of it, but for a choice the gateway has not taken yet,
 * which it is told again. A gateway from before themes says nothing.
 */
export function settle(theirs: unknown) {
  if (theirs === undefined) return;
  if (unsaved()) {
    tell(chosen());
    return;
  }
  const value = isTheme(theirs) ? theirs : null;
  if (value !== chosen()) keep(value);
}
