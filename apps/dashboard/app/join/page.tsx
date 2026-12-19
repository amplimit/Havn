"use client";

/**
 * `/join#<token>`: choosing a password by the link one was given (issue
 * #453). What follows the `#` is not sent with the page's address, so it is
 * in no log of a proxy.
 */

import { useEffect, useState, useSyncExternalStore } from "react";
import { useTranslations } from "use-intl";
import { LoginCard, LoginError, LoginField } from "@/components/LoginCard";
import { ApiError, api, type LinkView } from "@/lib/api";
import { basePath } from "@/lib/base";

function onHash(listener: () => void): () => void {
  window.addEventListener("hashchange", listener);
  return () => window.removeEventListener("hashchange", listener);
}

const isVoid = (e: unknown) => e instanceof ApiError && e.status === 409;

export default function JoinPage() {
  const t = useTranslations("login.join");
  const token = useSyncExternalStore(
    onHash,
    () => location.hash.slice(1),
    () => null,
  );
  const [whose, setWhose] = useState<LinkView | null>(null);
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!token) return;
    let cancelled = false;
    api.login.link(token).then(
      (v) => {
        if (!cancelled) {
          setWhose(v);
          setError(null);
        }
      },
      (e) => {
        if (!cancelled) {
          setWhose(null);
          setError(isVoid(e) ? t("void") : e instanceof Error ? e.message : String(e));
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, [token, t]);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!token) return;
    if (password !== again) {
      setError(t("differ"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.login.usePassword(token, password);
      location.replace(`${basePath()}/`);
    } catch (e) {
      setBusy(false);
      setError(isVoid(e) ? t("void") : e instanceof Error ? e.message : String(e));
    }
  }
  return (
    <LoginCard title={t("title")}>
      {token === "" && <LoginError>{t("noToken")}</LoginError>}
      {whose && (
        <form onSubmit={onSubmit} className="grid gap-4">
          <p className="text-sm wrap-anywhere" style={{ color: "var(--color-body)" }}>
            {t.rich("body", {
              who: whose.display_name,
              name: whose.name,
              code: (chunks) => <code className="font-mono">{chunks}</code>,
            })}
          </p>
          {/* For the browser's password manager. */}
          <input type="text" name="username" autoComplete="username" value={whose.name} readOnly hidden />
          <LoginField
            label={t("password")}
            value={password}
            onChange={setPassword}
            type="password"
            autoComplete="new-password"
            hint={t("least", { count: whose.min_password })}
            autoFocus
          />
          <LoginField
            label={t("again")}
            value={again}
            onChange={setAgain}
            type="password"
            autoComplete="new-password"
          />
          <LoginError>{error}</LoginError>
          <button type="submit" className="btn-primary" disabled={busy}>
            {busy ? t("busy") : t("submit")}
          </button>
        </form>
      )}
      {!whose && <LoginError>{error}</LoginError>}
    </LoginCard>
  );
}
