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
import { api, apiUrl, type PersonRequest, type RequestsView } from "@/lib/api";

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
  const held = view?.requests.filter((r) => r.mine && r.state === "held") ?? [];
  const groups = [
    { key: "asked", title: t("askedTitle"), none: t("askedNone"), rows: asked.filter((r) => r.state !== "waiting") },
    {
      key: "mine",
      title: t("mineTitle"),
      none: t("mineNone"),
      rows: view?.requests.filter((r) => r.mine && r.state !== "held") ?? [],
    },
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
      {held.length > 0 && (
        <section className="mb-10" aria-labelledby="held-title">
          <h2 id="held-title" className="display-h3 mb-3">
            {t("heldTitle", { count: held.length })}
          </h2>
          <ul className="grid gap-4">
            {held.map((r) => (
              <li key={r.id}>
                <Held request={r} onRelease={(send, question) => act(() => api.requests.release(r.id, send, question))} />
              </li>
            ))}
          </ul>
        </section>
      )}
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
                      onDropFile={(file) => act(() => api.requests.dropFile(r.id, file))}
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

/** What the reader's agent would ask someone, preparing an answer: it goes as it is in the box. */
function Held({
  request,
  onRelease,
}: {
  request: PersonRequest;
  onRelease: (send: boolean, question?: string) => Promise<void>;
}) {
  const t = useTranslations("requests");
  const [question, setQuestion] = useState(request.question);
  const [busy, setBusy] = useState(false);
  async function release(send: boolean) {
    setBusy(true);
    try {
      await onRelease(send, send && question !== request.question ? question : undefined);
    } finally {
      setBusy(false);
    }
  }
  const box = `held-${request.id}`;
  return (
    <div className="card px-5 py-4" role="group" aria-label={t("heldLabel", { person: request.person })}>
      <p className="mb-3 text-sm">
        <strong>{t("heldAsk", { person: request.person })}</strong>{" "}
        {request.for_person && <span style={muted}>{t("forPerson", { person: request.for_person })}</span>}
      </p>
      <label htmlFor={box} className="mb-1 block text-sm" style={muted}>
        {t("heldQuestion")}
      </label>
      <textarea
        id={box}
        className="input mb-3 w-full text-sm"
        rows={Math.min(12, Math.max(3, question.split("\n").length + 1))}
        value={question}
        onChange={(e) => setQuestion(e.target.value)}
      />
      <div className="flex flex-wrap gap-2">
        <button type="button" className="btn-primary" disabled={busy || !question.trim()} onClick={() => void release(true)}>
          {t("send")}
        </button>
        <button type="button" className="btn-ghost" disabled={busy} onClick={() => void release(false)}>
          {t("heldDrop")}
        </button>
      </div>
    </div>
  );
}

/** Someone's request whose answer waits: what goes out is what is in the box. */
function Waiting({
  request,
  onDecide,
  onDropFile,
}: {
  request: PersonRequest;
  onDecide: (answer: string | null, always: boolean) => Promise<void>;
  onDropFile: (file: string) => Promise<void>;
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
        {request.for_person && <span style={muted}>{t("forPerson", { person: request.for_person })} </span>}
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
      <Files request={request} label={t("filesGo")} onDrop={busy ? undefined : (file) => void onDropFile(file)} />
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
        {request.for_person && (
          <span className="text-xs" style={muted}>
            {t("forPerson", { person: request.for_person })}
          </span>
        )}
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
          <Files request={request} label={t("files")} />
        </details>
      )}
    </div>
  );
}

/** The files with a request's answer, each a download. */
function Files({
  request,
  label,
  onDrop,
}: {
  request: PersonRequest;
  label: string;
  onDrop?: (file: string) => void;
}) {
  const t = useTranslations("requests");
  if (request.files.length === 0) return null;
  return (
    <div className="mb-3 mt-2 text-sm">
      <p className="mb-1 text-xs" style={muted}>
        {label}
      </p>
      <ul className="flex flex-wrap gap-x-4 gap-y-1">
        {request.files.map((f) => (
          <li key={f.id}>
            {f.gone ? (
              <span className="wrap-anywhere" style={muted}>
                {f.name} ({t("fileGone")})
              </span>
            ) : (
              <a className="underline wrap-anywhere" href={apiUrl(`/requests/${request.id}/files/${f.id}`)} download>
                {f.name}
              </a>
            )}{" "}
            <span className="text-xs" style={muted}>
              {f.bytes < 1024 ? t("fileBytes", { n: f.bytes }) : t("fileSize", { kb: Math.round(f.bytes / 1024) })}
            </span>
            {onDrop && (
              <button type="button" className="btn-ghost ml-2 text-xs" onClick={() => onDrop(f.id)}>
                {t("fileDrop")}
              </button>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
