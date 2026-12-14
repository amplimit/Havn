"use client";

/** `/account`: one's password, and the browsers one is signed in on (issue #453). */

import { useCallback, useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { LoginError, LoginField, PILL } from "@/components/LoginCard";
import { ApiError, api, type LoginSession, type LoginSettings } from "@/lib/api";
import { browserName } from "@/lib/login";

const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function AccountPage() {
  const t = useTranslations("login.account");
  const [settings, setSettings] = useState<LoginSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A changed password signs the others out: the list is read again.
  const [changes, setChanges] = useState(0);
  useEffect(() => {
    api.login.settings().then(setSettings, (e) => setError(said(e)));
  }, []);
  return (
    <div className="mx-auto max-w-3xl px-6 py-8">
      <h1 className="display-h2 mb-2">{t("title")}</h1>
      <LoginError>{error}</LoginError>
      {settings && !settings.on && (
        <p className="text-sm" style={muted}>
          {t("none")}
        </p>
      )}
      {settings?.on && (
        <>
          <p className="mb-8 text-sm wrap-anywhere" style={muted}>
            {t.rich("body", {
              name: settings.name ?? "",
              code: (chunks) => <code className="font-mono">{chunks}</code>,
            })}
          </p>
          <Password settings={settings} onChanged={() => setChanges((n) => n + 1)} />
          <Browsers key={changes} />
        </>
      )}
    </div>
  );
}

function Password({ settings, onChanged }: { settings: LoginSettings; onChanged: () => void }) {
  const t = useTranslations("login.account");
  const tj = useTranslations("login.join");
  const ts = useTranslations("login.signIn");
  const [present, setPresent] = useState("");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [state, setState] = useState<"busy" | "changed" | null>(null);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError(null);
    setState(null);
    if (password !== again) {
      setError(tj("differ"));
      return;
    }
    setState("busy");
    try {
      await api.login.changePassword(present, password);
      setPresent("");
      setPassword("");
      setAgain("");
      setState("changed");
      onChanged();
    } catch (e) {
      setState(null);
      const status = e instanceof ApiError ? e.status : 0;
      setError(status === 403 ? t("presentWrong") : status === 429 ? ts("slow") : said(e));
    }
  }
  return (
    <section className="card px-4 py-4" aria-labelledby="password-title">
      <h2 id="password-title" className="display-h3 mb-3">
        {t("passwordTitle")}
      </h2>
      <form onSubmit={onSubmit} className="grid max-w-sm gap-4">
        <input type="text" name="username" autoComplete="username" value={settings.name ?? ""} readOnly hidden />
        <LoginField
          label={t("present")}
          value={present}
          onChange={setPresent}
          type="password"
          autoComplete="current-password"
        />
        <LoginField
          label={t("password")}
          value={password}
          onChange={setPassword}
          type="password"
          autoComplete="new-password"
          hint={tj("least", { count: settings.min_password })}
        />
        <LoginField label={t("again")} value={again} onChange={setAgain} type="password" autoComplete="new-password" />
        <LoginError>{error}</LoginError>
        <div className="flex items-center gap-3">
          <button type="submit" className="btn-primary" disabled={state === "busy"}>
            {state === "busy" ? t("changing") : t("change")}
          </button>
          <span role="status" className="text-xs" style={{ color: "var(--color-success-text)" }}>
            {state === "changed" ? t("changed") : ""}
          </span>
        </div>
      </form>
    </section>
  );
}

function Browsers() {
  const t = useTranslations("login.account");
  const format = useFormatter();
  const [all, setAll] = useState<LoginSession[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => api.login.sessions().then(setAll, (e) => setError(said(e))), []);
  useEffect(() => void load(), [load]);
  async function end(id: string | null) {
    setError(null);
    try {
      await api.login.endSession(id);
      await load();
    } catch (e) {
      setError(said(e));
    }
  }
  return (
    <section className="mt-6 card px-4 py-4" aria-labelledby="browsers-title">
      <h2 id="browsers-title" className="display-h3 mb-2">
        {t("browsersTitle")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t("browsersBody")}
      </p>
      <LoginError>{error}</LoginError>
      <ul className="grid gap-3">
        {all?.map((s) => (
          <li key={s.id} className="flex flex-wrap items-center justify-between gap-3 text-sm">
            <span className="min-w-0">
              <span title={s.browser}>{browserName(s.browser) ?? t("unknown")}</span>{" "}
              {s.this && <span className="pill" style={PILL}>{t("this")}</span>}
              <span className="block text-xs" style={muted}>
                {t("used", { when: format.dateTime(s.last_used_at * 1000, { dateStyle: "medium", timeStyle: "short" }) })}
              </span>
            </span>
            {!s.this && (
              <button type="button" className="btn-ghost" onClick={() => void end(s.id)}>
                {t("end")}
              </button>
            )}
          </li>
        ))}
      </ul>
      {all && all.length > 1 && (
        <button type="button" className="btn-ghost mt-4" onClick={() => void end(null)}>
          {t("endOthers")}
        </button>
      )}
    </section>
  );
}
