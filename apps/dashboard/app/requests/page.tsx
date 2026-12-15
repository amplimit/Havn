"use client";

/**
 * `/requests`: what other people asked the reader through their agents, and
 * what the reader asked of them (issue #463). An answer their agent prepared
 * waits here until they send it, as it is or as they change it.
 */

import { useCallback, useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { LoginError, PILL } from "@/components/LoginCard";
import { Markdown } from "@/components/Markdown";
import { SkeletonList } from "@/components/SkeletonList";
import { api, type PersonRequest, type RequestsView } from "@/lib/api";

const POLL_MS = 5000;
const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function RequestsPage() {
  const t = useTranslations("requests");
  const [view, setView] = useState<RequestsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      api.requests.list().then(
        (next) => {
          setView(next);
          setError(null);
        },
        (e) => setError(said(e)),
      ),
    [],
  );
  useEffect(() => {
    void load();
    const id = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(id);
  }, [load]);

  async function act(work: () => Promise<void>) {
    try {
      await work();
    } catch (e) {
      setError(said(e));
      return;
    }
    await load();
  }

  const asked = view?.requests.filter((r) => !r.mine) ?? [];
  const waiting = asked.filter((r) => r.state === "waiting");
  const groups = [
    { key: "asked", title: t("askedTitle"), none: t("askedNone"), rows: asked.filter((r) => r.state !== "waiting") },
    { key: "mine", title: t("mineTitle"), none: t("mineNone"), rows: view?.requests.filter((r) => r.mine) ?? [] },
  ];
  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p className="mt-2" style={{ ...muted, fontSize: 18, lineHeight: 1.4 }}>
          {t("intro")}
        </p>
      </header>
      {error && (
        <div className="mb-6">
          <LoginError>{error}</LoginError>
        </div>
      )}
      {view === null && !error && <SkeletonList />}
      {view && (
        <>
          {waiting.length > 0 && (
            <section className="mb-10" aria-labelledby="waiting-title">
              <h2 id="waiting-title" className="display-h3 mb-3">
                {t("waitingTitle", { count: waiting.length })}
              </h2>
              <ul className="grid gap-4">
                {waiting.map((r) => (
                  <li key={r.id}>
                    <Waiting
                      request={r}
                      onDecide={(answer, always) => act(() => api.requests.decide(r.id, answer, always))}
                    />
                  </li>
                ))}
              </ul>
            </section>
          )}
          {groups.map((group) => (
            <section key={group.key} className="mb-10" aria-labelledby={`${group.key}-title`}>
              <h2 id={`${group.key}-title`} className="display-h3 mb-3">
                {group.title}
              </h2>
              {group.rows.length === 0 ? (
                <p className="text-sm" style={muted}>
                  {group.none}
                </p>
              ) : (
                <ul className="grid gap-3">
                  {group.rows.map((r) => (
                    <li key={r.id}>
                      <Past request={r} onWithdraw={() => act(() => api.requests.withdraw(r.id))} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          ))}
          {view.allowed.length > 0 && (
            <section aria-labelledby="allowed-title">
              <h2 id="allowed-title" className="display-h3 mb-1">
                {t("allowedTitle")}
              </h2>
              <p className="mb-3 text-sm" style={muted}>
                {t("allowedAbout")}
              </p>
              <ul className="grid gap-2">
                {view.allowed.map((p) => (
                  <li key={p.id} className="card flex items-center justify-between gap-4 px-5 py-3 text-sm">
                    <span className="font-medium wrap-anywhere">{p.person}</span>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => void act(() => api.requests.disallow(p.id))}
                    >
                      {t("askAgain")}
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
        </>
      )}
    </div>
  );
}

/** Someone's request whose answer waits: what goes out is what is in the box. */
function Waiting({
  request,
  onDecide,
}: {
  request: PersonRequest;
  onDecide: (answer: string | null, always: boolean) => Promise<void>;
}) {
  const t = useTranslations("requests");
  const format = useFormatter();
  const [answer, setAnswer] = useState(request.answer ?? "");
  const [busy, setBusy] = useState(false);
  async function decide(what: string | null, always: boolean) {
    setBusy(true);
    try {
      await onDecide(what, always);
    } finally {
      setBusy(false);
    }
  }
  const box = `answer-${request.id}`;
  return (
    <div className="card px-5 py-4" role="group" aria-label={t("waitingLabel", { person: request.person })}>
      <p className="mb-2 text-sm">
        <strong>{t("asks", { person: request.person })}</strong>{" "}
        <span style={muted}>
          {format.dateTime(new Date(request.asked_at), { dateStyle: "medium", timeStyle: "short" })}
        </span>
      </p>
      <p className="mb-4 text-sm wrap-anywhere" style={{ whiteSpace: "pre-wrap" }}>
        {request.question}
      </p>
      <label htmlFor={box} className="mb-1 block text-sm" style={muted}>
        {t("prepared")}
      </label>
      <textarea
        id={box}
        className="input mb-3 w-full text-sm"
        rows={Math.min(18, Math.max(4, answer.split("\n").length + 1))}
        value={answer}
        onChange={(e) => setAnswer(e.target.value)}
      />
      <div className="flex flex-wrap gap-2">
        <button
          type="button"
          className="btn-primary"
          disabled={busy || !answer.trim()}
          onClick={() => void decide(answer, false)}
        >
          {t("send")}
        </button>
        <button
          type="button"
          className="btn-ghost"
          disabled={busy || !answer.trim()}
          onClick={() => void decide(answer, true)}
        >
          {t("sendAlways")}
        </button>
        <button type="button" className="btn-ghost" disabled={busy} onClick={() => void decide(null, false)}>
          {t("refuse")}
        </button>
      </div>
      <p className="mt-3 text-xs" style={muted}>
        {t("alwaysAbout", { person: request.person })}
      </p>
    </div>
  );
}

/** A request that does not wait for the reader. */
function Past({ request, onWithdraw }: { request: PersonRequest; onWithdraw: () => Promise<void> }) {
  const t = useTranslations("requests");
  const format = useFormatter();
  return (
    <div className="card px-5 py-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium wrap-anywhere">
          {request.mine ? t("askedPerson", { person: request.person }) : t("asks", { person: request.person })}
        </span>
        <span className="pill" style={PILL}>
          {t(`state.${request.state}`)}
        </span>
        <span className="text-xs" style={muted}>
          {format.dateTime(new Date(request.asked_at), { dateStyle: "medium", timeStyle: "short" })}
        </span>
        {request.state === "open" && (
          <button type="button" className="btn-ghost ml-auto" onClick={() => void onWithdraw()}>
            {t("withdraw")}
          </button>
        )}
      </div>
      <p className="mt-2 wrap-anywhere" style={{ whiteSpace: "pre-wrap" }}>
        {request.question}
      </p>
      {request.answer && (
        <details className="mt-2">
          <summary className="cursor-pointer text-xs" style={muted}>
            {request.state === "sent" ? t("answerSent") : t("answerKept")}
          </summary>
          <div className="mt-2">
            <Markdown>{request.answer}</Markdown>
          </div>
        </details>
      )}
    </div>
  );
}
