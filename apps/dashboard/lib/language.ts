/**
 * Which language the dashboard is in, as this browser keeps it: the user's
 * choice (a copy of what the gateway keeps for them), else the browser's.
 * Read by the language provider and by what speaks outside React, such as
 * the API's errors.
 */

import { storageKey } from "@/lib/base";
import { LANGUAGES, type Language } from "@/messages";

/** Where this browser keeps the language last chosen. */
const LANGUAGE_KEY = storageKey("lanting.language");
// Without storage, the choice lasts while the page is open.
let chosenHere: Language | null = null;
const listeners = new Set<() => void>();

export function isLanguage(value: unknown): value is Language {
  return typeof value === "string" && (LANGUAGES as readonly string[]).includes(value);
}

export function chosen(): Language | null {
  try {
    const value = localStorage.getItem(LANGUAGE_KEY);
    return isLanguage(value) ? value : null;
  } catch {
    return chosenHere;
  }
}

/** Where this browser notes a choice the gateway has not taken yet. */
const UNSAVED_KEY = storageKey("lanting.language.unsaved");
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

export function keep(language: Language | null) {
  chosenHere = language;
  try {
    if (language === null) localStorage.removeItem(LANGUAGE_KEY);
    else localStorage.setItem(LANGUAGE_KEY, language);
  } catch {
    // Kept for this page only.
  }
  for (const listener of listeners) listener();
}

export function onChange(listener: () => void): () => void {
  listeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}

/** The first of the browser's languages the dashboard is in; English otherwise. */
export function browserLanguage(): Language {
  const tags = typeof navigator === "undefined" ? [] : (navigator.languages ?? [navigator.language]);
  for (const tag of tags) {
    const primary = tag.toLowerCase().split("-")[0];
    if (isLanguage(primary)) return primary;
  }
  return "en";
}

export function current(): Language {
  return chosen() ?? browserLanguage();
}

/**
 * The locale dates and numbers are written in: the browser's own for
 * `language` (`en-GB` writes a date as en-GB does), else `language`.
 */
export function formattingLocale(language: Language): string {
  const tags = typeof navigator === "undefined" ? [] : (navigator.languages ?? [navigator.language]);
  return tags.find((tag) => tag.toLowerCase().split("-")[0] === language) ?? language;
}
