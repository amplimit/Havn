"use client";

/**
 * The language the dashboard is in (issue #423): each user's own, kept on
 * the gateway (`/me`, `PUT /me/language`) so it follows them, and in this
 * browser so a reload shows it at once. Until they choose, the browser's.
 * Apart from an agent's `config.language`, which sets what Lanting writes for
 * the agent. The theme (issue #497) is kept the same way, and taken from the
 * same answer of `/me`.
 */

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { IntlProvider, type Messages } from "use-intl";
import { api } from "@/lib/api";
import {
  chosen,
  current,
  formattingLocale,
  isLanguage,
  keep,
  noteUnsaved,
  onChange,
  unsaved,
} from "@/lib/language";
import { choicesMade as themeChoices, settle as settleTheme } from "@/lib/theme";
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

/** Tell the gateway the user's choice; until it takes it, it is noted here as not taken. */
function tell(language: Language | null) {
  noteUnsaved(true);
  api.setLanguage(language).then(
    () => {
      if (chosen() === language) noteUnsaved(false);
    },
    () => {
      // Told again when the dashboard next opens.
    },
  );
}

export function LanguageProvider({ children }: { children: React.ReactNode }) {
  // The static build is English; the browser then shows its own.
  const language = useSyncExternalStore(onChange, current, () => "en" as Language);
  const isChosen = useSyncExternalStore(onChange, () => chosen() !== null, () => false);

  // Choices made on this page, so an answer asked for before one is not
  // taken over it.
  const choices = useRef(0);

  // The gateway's is the user's choice; this browser's is only a copy of it,
  // but for a choice the gateway has not taken yet, which it is told again.
  useEffect(() => {
    let cancelled = false;
    const asked = choices.current;
    const askedTheme = themeChoices();
    api.me().then(
      (me) => {
        if (cancelled) return;
        if (themeChoices() === askedTheme) settleTheme(me.theme);
        if (choices.current !== asked) return;
        if (unsaved()) {
          tell(chosen());
          return;
        }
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
    choices.current += 1;
    keep(next);
    tell(next);
  }, []);

  const choice = useMemo(() => ({ language, chosen: isChosen, choose }), [language, isChosen, choose]);

  // Typed as the English: messages/index.ts checks every language has its
  // keys, arguments and tags.
  return (
    <LanguageContext.Provider value={choice}>
      <IntlProvider locale={formattingLocale(language)} messages={messages[language] as Messages} timeZone={TIME_ZONE}>
        {children}
      </IntlProvider>
    </LanguageContext.Provider>
  );
}
