"use client";

/** That anyone can do everything here, where the dashboard is opened under a public name without a login (issue #453). */

import Link from "next/link";
import { useSyncExternalStore } from "react";
import { useTranslations } from "use-intl";
import { storageKey } from "@/lib/base";

const KEY = storageKey("lanting.openToAll.dismissed");
const EVENT = "lanting-open-to-all";

function listen(listener: () => void): () => void {
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}

function dismissed(): boolean {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

export function OpenToAll() {
  const t = useTranslations("login.open");
  const hidden = useSyncExternalStore(listen, dismissed, () => true);
  if (hidden) return null;
  return (
    <div className="mx-2 my-2 text-xs" role="note" style={{ color: "var(--color-danger)" }}>
      <p>{t("body")}</p>
      <div className="mt-1 flex gap-3">
        <Link href="/settings#login" className="underline">
          {t("action")}
        </Link>
        <button
          type="button"
          className="underline"
          onClick={() => {
            try {
              localStorage.setItem(KEY, "1");
            } catch {
              // Told again next time.
            }
            window.dispatchEvent(new Event(EVENT));
          }}
        >
          {t("dismiss")}
        </button>
      </div>
    </div>
  );
}
