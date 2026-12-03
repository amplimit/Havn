"use client";

/**
 * The language the dashboard is in (issue #423): each user's own, kept on
 * the gateway (`/me`, `PUT /me/language`) so it follows them, and in this
 * browser so a reload shows it at once. Until they choose, the browser's.
 * Apart from an agent's `config.language`, which sets what Havn writes for
 * the agent.
 */

import { createContext, useCallback, useContext, useEffect, useMemo, useSyncExternalStore } from "react";
import { IntlProvider, type Messages } from "use-intl";
import { api } from "@/lib/api";
import { chosen, current, isLanguage, keep, onChange } from "@/lib/language";
import { messages, type Language } from "@/messages";

type LanguageChoice = {
  language: Language;
  /** Whether the user chose it, rather than their browser. */
  chosen: boolean;
  /** Choose `language`, or `null` for the browser's. */
  choose: (language: Language | null) => void;
};

const LanguageContext = createContext<LanguageChoice | null>(null);

/** The dashboard's language, and a way to choose another. */
export function useLanguage(): LanguageChoice {
  const choice = useContext(LanguageContext);
  if (!choice) throw new Error("useLanguage is used outside LanguageProvider");
  return choice;
}

/** The time zone dates and times are shown in: the browser's, as before. */
const TIME_ZONE = typeof Intl === "undefined" ? "UTC" : Intl.DateTimeFormat().resolvedOptions().timeZone;

export function LanguageProvider({ children }: { children: React.ReactNode }) {
  // The static build is English; the browser then shows its own.
  const language = useSyncExternalStore(onChange, current, () => "en" as Language);
  const isChosen = useSyncExternalStore(onChange, () => chosen() !== null, () => false);

  // The gateway's is the user's choice; this browser's is only a copy of it.
  useEffect(() => {
    let cancelled = false;
    api.me().then(
      (me) => {
        if (cancelled) return;
        const theirs = isLanguage(me.language) ? me.language : null;
        if (theirs !== chosen()) keep(theirs);
      },
      () => {
        // The gateway does not answer: this browser's copy stands.
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    document.documentElement.lang = language === "zh" ? "zh-CN" : "en";
  }, [language]);

  const choose = useCallback((next: Language | null) => {
    keep(next);
    void api.setLanguage(next).catch(() => {
      // Kept in this browser; the gateway is told at the next choice.
    });
  }, []);

  const choice = useMemo(() => ({ language, chosen: isChosen, choose }), [language, isChosen, choose]);

  // Typed as the English: messages/index.ts checks every language has its
  // keys, arguments and tags.
  return (
    <LanguageContext.Provider value={choice}>
      <IntlProvider locale={language} messages={messages[language] as Messages} timeZone={TIME_ZONE}>
        {children}
      </IntlProvider>
    </LanguageContext.Provider>
  );
}
