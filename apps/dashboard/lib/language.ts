/**
 * Which language the dashboard is in, as this browser keeps it: the user's
 * choice (a copy of what the gateway keeps for them), else the browser's.
 * Read by the language provider and by what speaks outside React, such as
 * the API's errors.
 */

import { LANGUAGES, type Language } from "@/messages";

/** Where this browser keeps the language last chosen. */
const LANGUAGE_KEY = "havn.language";
// Without storage, the choice lasts while the page is open.
let chosenHere: Language | null = null;
const listeners = new Set<() => void>();

export function isLanguage(value: unknown): value is Language {
  return typeof value === "string" && (LANGUAGES as readonly string[]).includes(value);
}

export function chosen(): Language | null {
  try {
    const value = localStorage.getItem(LANGUAGE_KEY);
    return isLanguage(value) ? value : value === null ? chosenHere : null;
  } catch {
    return chosenHere;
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
function browserLanguage(): Language {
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
