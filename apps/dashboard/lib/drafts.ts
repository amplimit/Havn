/**
 * Messages being written, as this browser keeps them: one for each chat,
 * by who writes it, so a reload or a look at another chat does not lose
 * it. Without storage, they last while the page is open.
 */

import type { Attachment } from "@/lib/protocol";

export type Draft = { text: string; files: Attachment[] };

export const EMPTY_DRAFT: Draft = { text: "", files: [] };

/** The chat of a draft not sent to any yet. */
export const NEW_CHAT = "new";

const PREFIX = "havn.draft.";
/** Drafts not touched for this long are forgotten. */
const KEPT_MS = 30 * 24 * 60 * 60 * 1000;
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
  try {
    const kept = parsed(localStorage.getItem(key));
    return kept && Date.now() - kept.at < KEPT_MS ? { text: kept.text, files: kept.files } : EMPTY_DRAFT;
  } catch {
    return here.get(key) ?? EMPTY_DRAFT;
  }
}

export function keepDraft(user: string, agent: string, chat: string, draft: Draft) {
  const key = keyOf(user, agent, chat);
  const empty = !draft.text.trim() && draft.files.length === 0;
  if (empty) here.delete(key);
  else here.set(key, draft);
  try {
    if (empty) localStorage.removeItem(key);
    else localStorage.setItem(key, JSON.stringify({ ...draft, at: Date.now() }));
  } catch {
    // Kept for this page only.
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
