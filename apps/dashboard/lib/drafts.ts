/**
 * Messages being written, as this browser keeps them: one for each chat,
 * by who writes it, so a reload or a look at another chat does not lose
 * it. What storage does not take lasts while the page is open. Two tabs
 * on one chat share its draft: the one that writes last keeps it.
 */

import { storageKey } from "@/lib/base";
import type { Attachment } from "@/lib/protocol";

export type Draft = { text: string; files: Attachment[] };

export const EMPTY_DRAFT: Draft = { text: "", files: [] };

/** The chat of a draft not sent to any yet. */
export const NEW_CHAT = "new";

const PREFIX = storageKey("lanting.draft.");
/** Drafts not touched for this long are forgotten. */
const KEPT_MS = 30 * 24 * 60 * 60 * 1000;
/** Drafts storage did not take (full, or not there), read before it. */
const here = new Map<string, Draft>();

const keyOf = (user: string, agent: string, chat: string) => `${PREFIX}${user}.${agent}.${chat}`;

function parsed(value: string | null): (Draft & { at: number }) | null {
  try {
    const d = JSON.parse(value ?? "null");
    if (typeof d?.text !== "string" || !Array.isArray(d.files) || typeof d.at !== "number") return null;
    return d;
  } catch {
    return null;
  }
}

export function readDraft(user: string, agent: string, chat: string): Draft {
  const key = keyOf(user, agent, chat);
  const unstored = here.get(key);
  if (unstored) return unstored;
  try {
    const kept = parsed(localStorage.getItem(key));
    return kept && Date.now() - kept.at < KEPT_MS ? { text: kept.text, files: kept.files } : EMPTY_DRAFT;
  } catch {
    return EMPTY_DRAFT;
  }
}

export function keepDraft(user: string, agent: string, chat: string, draft: Draft) {
  const key = keyOf(user, agent, chat);
  const empty = !draft.text.trim() && draft.files.length === 0;
  const before = readDraft(user, agent, chat);
  // Shown, not changed: it is as old as it was.
  if (before.text === draft.text && JSON.stringify(before.files) === JSON.stringify(draft.files)) return;
  here.delete(key);
  try {
    if (empty) localStorage.removeItem(key);
    else localStorage.setItem(key, JSON.stringify({ ...draft, at: Date.now() }));
  } catch {
    if (!empty) here.set(key, draft);
  }
}

/** Forget the drafts of chats long left, or deleted elsewhere. */
export function forgetOldDrafts() {
  try {
    for (const key of Object.keys(localStorage)) {
      if (!key.startsWith(PREFIX)) continue;
      const kept = parsed(localStorage.getItem(key));
      if (!kept || Date.now() - kept.at >= KEPT_MS) localStorage.removeItem(key);
    }
  } catch {
    // Nothing is stored.
  }
}
