"use client";

/** Turning the dashboard's login on and off (issue #453), on `/settings`. */

import Link from "next/link";
import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { LoginError, LoginField } from "@/components/LoginCard";
import { ApiError, api, type LoginSettings } from "@/lib/api";
import { basePath } from "@/lib/base";

const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
const code = (chunks: React.ReactNode) => <code className="font-mono">{chunks}</code>;

export function LoginSetting() {
  const t = useTranslations("login.setting");
  const [view, setView] = useState<LoginSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.login.settings().then(setView, (e) => setError(said(e)));
  }, []);
  return (
    <section id="login" className="mb-6 card px-4 py-4" aria-labelledby="login-setting-title">
      <h2 id="login-setting-title" className="display-h3 mb-2">
        {t("title")}
      </h2>
      <LoginError>{error}</LoginError>
      {view && (
        <p className="mb-3 text-sm" style={muted}>
          {view.trust_header
            ? t("trustHeader")
            : view.on
              ? t.rich("bodyOn", {
                  link: (chunks) => (
                    <Link href="/people" className="underline">
                      {chunks}
                    </Link>
                  ),
                })
              : t("bodyOff")}
        </p>
      )}
      {view && !view.trust_header && !view.editable && (
        <p className="text-xs" style={muted}>
          {t("operator")}
        </p>
      )}
      {view?.editable && (view.on ? <TurnOff /> : <TurnOn view={view} />)}
    </section>
  );
}

function TurnOn({ view }: { view: LoginSettings }) {
  const t = useTranslations("login.setting");
  const tj = useTranslations("login.join");
  const [name, setName] = useState(view.name ?? "");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (password !== again) {
      setError(tj("differ"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.login.turnOn(name, password);
      location.replace(`${basePath()}/people`);
    } catch (e) {
      setBusy(false);
      setError(said(e));
    }
  }
  return (
    <form onSubmit={onSubmit} className="grid max-w-sm gap-4">
      {/* Who has a name keeps it: under another their agents could become someone else's. */}
      <LoginField
        label={t("name")}
        value={name}
        onChange={setName}
        autoComplete="username"
        readOnly={view.name !== null}
        hint={view.name !== null ? t("nameKept", { command: "lanting user set-external-id" }) : undefined}
      />
      <LoginField
        label={t("password")}
        value={password}
        onChange={setPassword}
        type="password"
        autoComplete="new-password"
        hint={tj("least", { count: view.min_password })}
      />
      <LoginField label={t("again")} value={again} onChange={setAgain} type="password" autoComplete="new-password" />
      <p className="text-xs" style={muted}>
        {t("tls")} {t.rich("origin", { code })}
      </p>
      <LoginError>{error}</LoginError>
      <div>
        <button type="submit" className="btn-primary" disabled={busy}>
          {busy ? t("turningOn") : t("turnOn")}
        </button>
      </div>
    </form>
  );
}

function TurnOff() {
  const t = useTranslations("login.setting");
  const ta = useTranslations("login.account");
  const ts = useTranslations("login.signIn");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.login.turnOff(password);
      location.reload();
    } catch (e) {
      setBusy(false);
      const status = e instanceof ApiError ? e.status : 0;
      setError(status === 403 ? ta("presentWrong") : status === 429 ? ts("slow") : said(e));
    }
  }
  return (
    <form onSubmit={onSubmit} className="grid max-w-sm gap-4">
      <LoginField
        label={t("present")}
        value={password}
        onChange={setPassword}
        type="password"
        autoComplete="current-password"
        hint={t("turnOffBody")}
      />
      <LoginError>{error}</LoginError>
      <div>
        <button type="submit" className="btn-ghost" disabled={busy}>
          {t("turnOff")}
        </button>
      </div>
    </form>
  );
}
