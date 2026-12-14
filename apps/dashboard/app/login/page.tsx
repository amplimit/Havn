"use client";

/** `/login?next=`: signing in, where the dashboard asks for it (issue #453). */

import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { LoginCard, LoginError, LoginField } from "@/components/LoginCard";
import { ApiError, api } from "@/lib/api";
import { afterLogin } from "@/lib/login";

export default function LoginPage() {
  const t = useTranslations("login.signIn");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    // Nothing to do here when no login is asked for, or when signed in.
    api.authInfo().then(
      (info) => {
        if (!info.login || info.version) location.replace(afterLogin());
      },
      () => {},
    );
  }, []);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.login.signIn(name, password);
      location.replace(afterLogin());
    } catch (e) {
      setBusy(false);
      if (e instanceof ApiError && e.status === 401) {
        setPassword("");
        setError(t("wrong"));
      } else if (e instanceof ApiError && e.status === 429) {
        setError(t("slow"));
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    }
  }
  return (
    <LoginCard title={t("title")}>
      <form onSubmit={onSubmit} className="grid gap-4">
        <LoginField label={t("name")} value={name} onChange={setName} autoComplete="username" autoFocus />
        <LoginField
          label={t("password")}
          value={password}
          onChange={setPassword}
          type="password"
          autoComplete="current-password"
        />
        <LoginError>{error}</LoginError>
        <button type="submit" className="btn-primary" disabled={busy}>
          {busy ? t("busy") : t("submit")}
        </button>
        <p className="text-xs" style={{ color: "var(--color-body)" }}>
          {t("forgot")}
        </p>
      </form>
    </LoginCard>
  );
}
