"use client";

/**
 * `/tasks`: work the reader hands people of their teams, work they were
 * handed, and their own list (issue #465). The gateway reminds until an
 * answer comes; both see the same record.
 */

import { useCallback, useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { LoginError, PILL } from "@/components/LoginCard";
import { SkeletonList } from "@/components/SkeletonList";
import { api, type TaskItem, type TasksView } from "@/lib/api";

const POLL_MS = 5000;
const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
const EVERY = [0, 5, 15, 30, 60, 240, 1440];

export default function TasksPage() {
  const t = useTranslations("tasks");
  const [view, setView] = useState<TasksView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      api.tasks.list().then(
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

  async function act(work: () => Promise<unknown>): Promise<boolean> {
    try {
      await work();
    } catch (e) {
      setError(said(e));
      return false;
    }
    await load();
    return true;
  }

  const all = view?.tasks ?? [];
  const sentOnes = all.filter((task) => task.state !== "draft");
  const tasks = sentOnes.filter((task) => task.kind === "task");
  const notices = sentOnes.filter((task) => task.kind === "notice");
  const forMe = tasks.filter((task) => task.for_me && !task.mine);
  const sent = tasks.filter((task) => task.mine && !task.for_me);
  const own = tasks.filter((task) => task.mine && task.for_me);
  const batches: TaskItem[][] = [];
  for (const task of all) {
    if (task.state !== "draft" || !task.mine) continue;
    const batch = batches.find((b) => b[0].batch_id === task.batch_id);
    if (batch) batch.push(task);
    else batches.push([task]);
  }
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
      {view && !view.enabled && <p style={muted}>{t("off")}</p>}
      {view?.enabled && (
        <>
          {batches.length > 0 && (
            <section className="mb-10" aria-labelledby="drafts-title">
              <h2 id="drafts-title" className="display-h3">
                {t("draftsTitle")}
              </h2>
              <p className="mb-3 text-sm" style={muted}>
                {t("draftsIntro")}
              </p>
              <ul className="grid gap-3">
                {batches.map((batch) => (
                  <li key={batch[0].batch_id}>
                    <Draft batch={batch} act={act} load={load} onError={(e) => setError(said(e))} />
                  </li>
                ))}
              </ul>
            </section>
          )}
          <Compose people={view.people} onSend={(body) => act(() => api.tasks.send(body))} />
          {[
            { key: "for-me", title: t("forMeTitle"), none: t("forMeNone"), rows: forMe },
            { key: "sent", title: t("sentTitle"), none: t("sentNone"), rows: sent },
            { key: "own", title: t("ownTitle"), none: t("ownNone"), rows: own },
            {
              key: "notices-in",
              title: t("noticesInTitle"),
              none: t("noticesInNone"),
              rows: notices.filter((task) => task.for_me),
            },
            {
              key: "notices-out",
              title: t("noticesOutTitle"),
              none: t("noticesOutNone"),
              rows: notices.filter((task) => task.mine),
            },
          ].map((group) => (
            <section key={group.key} className="mt-10" aria-labelledby={`${group.key}-title`}>
              <h2 id={`${group.key}-title`} className="display-h3 mb-3">
                {group.title}
              </h2>
              {group.rows.length === 0 ? (
                <p className="text-sm" style={muted}>
                  {group.none}
                </p>
              ) : (
                <ul className="grid gap-3">
                  {group.rows.map((task) => (
                    <li key={task.id}>
                      <Row task={task} act={act} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          ))}
        </>
      )}
    </div>
  );
}

type Body = Parameters<typeof api.tasks.send>[0];

/** A task written here: sent as it is when the reader presses send. */
function Compose({ people, onSend }: { people: TasksView["people"]; onSend: (body: Body) => Promise<boolean> }) {
  const t = useTranslations("tasks");
  const [kind, setKind] = useState<"task" | "notice">("task");
  const [to, setTo] = useState<string[]>([]);
  const [ownBox, setOwn] = useState(false);
  const notice = kind === "notice";
  const own = ownBox && !notice;
  const [text, setText] = useState("");
  const [due, setDue] = useState("");
  const [every, setEvery] = useState(15);
  const [most, setMost] = useState(8);
  const [busy, setBusy] = useState(false);
  const [me, setMe] = useState<string | null>(null);
  useEffect(() => {
    api.me().then((m) => setMe(m.id), () => setMe(null));
  }, []);
  const toggle = (id: string) => setTo((now) => (now.includes(id) ? now.filter((x) => x !== id) : [...now, id]));
  const whom = own && me ? [me] : to;
  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    const sent = await onSend(
      notice
        ? { to: whom, text, kind }
        : {
            to: whom,
            text,
            due_at: due ? new Date(due).toISOString() : undefined,
            remind_minutes: every > 0 ? every : undefined,
            remind_most: most,
          },
    );
    setBusy(false);
    if (sent) {
      setText("");
      setTo([]);
      setDue("");
    }
  }
  return (
    <section className="card px-5 py-4" aria-labelledby="compose-title">
      <h2 id="compose-title" className="display-h3 mb-3">
        {notice ? t("noticeComposeTitle") : t("composeTitle")}
      </h2>
      <form onSubmit={submit} className="grid gap-4">
        <div className="grid gap-1 text-sm">
          <div className="flex flex-wrap gap-x-5 gap-y-2" role="radiogroup">
            {(["task", "notice"] as const).map((k) => (
              <label key={k} className="inline-flex items-center gap-2">
                <input type="radio" name="kind" checked={kind === k} onChange={() => setKind(k)} />
                {k === "task" ? t("kindTask") : t("kindNotice")}
              </label>
            ))}
          </div>
          {notice && <p style={muted}>{t("noticeHint")}</p>}
        </div>
        <fieldset className="grid gap-2 text-sm">
          <legend className="mb-1" style={muted}>
            {notice ? t("noticeTo") : t("to")}
          </legend>
          {!notice && (
            <label className="inline-flex items-center gap-2">
              <input type="checkbox" checked={own} onChange={(e) => setOwn(e.target.checked)} />
              {t("toMyself")}
            </label>
          )}
          {!own && people.length === 0 && <p style={muted}>{t("noPeople")}</p>}
          {!own && (
            <div className="flex flex-wrap gap-x-5 gap-y-2">
              {people.map((p) => (
                <label key={p.id} className="inline-flex items-center gap-2" title={p.teams.join(", ")}>
                  <input type="checkbox" checked={to.includes(p.id)} onChange={() => toggle(p.id)} />
                  {p.name}
                </label>
              ))}
            </div>
          )}
        </fieldset>
        <label className="grid gap-1 text-sm">
          <span style={muted}>{notice ? t("noticeWhat") : t("what")}</span>
          <textarea className="input" rows={3} maxLength={4000} value={text} onChange={(e) => setText(e.target.value)} />
        </label>
        {!notice && (
          <div className="grid gap-4 sm:grid-cols-3">
            <label className="grid gap-1 text-sm">
              <span style={muted}>{t("due")}</span>
              <input className="input" type="datetime-local" value={due} onChange={(e) => setDue(e.target.value)} />
            </label>
            <label className="grid gap-1 text-sm">
              <span style={muted}>{t("every")}</span>
              <select className="input" value={every} onChange={(e) => setEvery(Number(e.target.value))}>
                {EVERY.map((minutes) => (
                  <option key={minutes} value={minutes}>
                    {minutes === 0 ? t("never") : t("everyMinutes", { minutes })}
                  </option>
                ))}
              </select>
            </label>
            <label className="grid gap-1 text-sm">
              <span style={muted}>{t("most")}</span>
              <input
                className="input"
                type="number"
                min={1}
                max={20}
                value={most}
                disabled={every === 0}
                onChange={(e) => setMost(Math.min(20, Math.max(1, Number(e.target.value) || 1)))}
              />
            </label>
          </div>
        )}
        <div className="flex items-center gap-3">
          <button type="submit" className="btn-primary" disabled={busy || !text.trim() || whom.length === 0}>
            {own
              ? t("note")
              : notice
                ? t("sendNotice", { count: whom.length })
                : t("send", { count: whom.length })}
          </button>
          {!own && whom.length > 0 && (
            <span className="text-xs" style={muted}>
              {t("signed")}
            </span>
          )}
        </div>
      </form>
    </section>
  );
}

/** What the reader's agent drafted for some people: it goes when they press send. */
function Draft({
  batch,
  act,
  load,
  onError,
}: {
  batch: TaskItem[];
  act: (work: () => Promise<unknown>) => Promise<boolean>;
  load: () => Promise<void>;
  onError: (e: unknown) => void;
}) {
  const t = useTranslations("tasks");
  const format = useFormatter();
  const first = batch[0];
  const notice = first.kind === "notice";
  // Known to want confirming again: said before the first press.
  const [stale, setStale] = useState<"due" | "old" | null>(() =>
    first.stale ? (first.due_at && Date.parse(first.due_at) <= Date.now() ? "due" : "old") : null,
  );
  const [busy, setBusy] = useState(false);
  async function send(again: boolean) {
    setBusy(true);
    try {
      const sent = await api.tasks.sendDraft(first.batch_id, again);
      if (sent.stale) {
        setStale(sent.stale);
      } else {
        await load();
      }
    } catch (e) {
      onError(e);
      await load();
    }
    setBusy(false);
  }
  return (
    <div className="card px-5 py-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium wrap-anywhere">
          {t(notice ? "noticeFor" : "draftFor", { people: batch.map((task) => task.to).join(", ") })}
        </span>
        <span className="pill" style={PILL}>
          {t("state.draft")}
        </span>
      </div>
      <p className="mt-2 wrap-anywhere" style={{ whiteSpace: "pre-wrap" }}>
        {first.text}
      </p>
      <p className="mt-1 text-xs" style={muted} hidden={notice}>
        {first.due_at && `${t("dueAt", { when: format.dateTime(new Date(first.due_at), { dateStyle: "medium", timeStyle: "short" }) })} · `}
        {first.remind_minutes === null
          ? t("noReminders")
          : t("reminderPlan", { minutes: first.remind_minutes, most: first.remind_most })}
      </p>
      {stale && (
        <p className="mt-3" role="alert" style={{ color: "var(--color-danger)" }}>
          {stale === "due" ? t("staleDue") : t("staleOld")}
        </p>
      )}
      <div className="mt-3 flex flex-wrap gap-2">
        <button type="button" className="btn-primary" disabled={busy} onClick={() => void send(stale !== null)}>
          {stale ? t("sendAnyway") : t("sendDraft")}
        </button>
        <button
          type="button"
          className="btn-ghost"
          disabled={busy}
          onClick={() => void act(() => api.tasks.dropDraft(first.batch_id))}
        >
          {t("dropDraft")}
        </button>
      </div>
    </div>
  );
}

/** One task, with what the reader can do to it and its record. */
function Row({ task, act }: { task: TaskItem; act: (work: () => Promise<unknown>) => Promise<boolean> }) {
  const t = useTranslations("tasks");
  const format = useFormatter();
  const [why, setWhy] = useState("");
  const [stuck, setStuck] = useState(false);
  const when = (at: string) => format.dateTime(new Date(at), { dateStyle: "medium", timeStyle: "short" });
  const open = task.state === "open" || task.state === "acknowledged";
  const answer = (what: "acknowledged" | "done" | "stuck", text?: string) =>
    act(() => api.tasks.answer(task.id, what, text));
  const notice = task.kind === "notice";
  const who =
    task.mine && task.for_me
      ? null
      : task.mine
        ? t(notice ? "noticeToPerson" : "toPerson", { person: task.to })
        : t("fromPerson", { person: task.from });
  // Of this round: since it was sent, reopened or reminded again last.
  const round = task.events.slice(
    task.events.findLastIndex((e) => ["sent", "reopened", "remind_again"].includes(e.kind)),
  );
  // A notice read was seen, however it got there.
  const unreached =
    (open || !notice) && round.some((e) => (e.kind === "gave_up" || e.kind === "delivered") && e.reached === false);
  const drafted = task.answer_draft;
  const [deciding, setDeciding] = useState(false);
  const decide = async (work: () => Promise<unknown>) => {
    setDeciding(true);
    await act(work);
    setDeciding(false);
  };
  return (
    <div className="card px-5 py-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        {who && <span className="font-medium wrap-anywhere">{who}</span>}
        <span className="pill" style={PILL}>
          {notice ? t(`noticeState.${task.state as "open"}`) : t(`state.${task.state as "open"}`)}
        </span>
        {task.drafted_by === "agent" && (
          <span className="pill" style={PILL}>
            {t("byAgent")}
          </span>
        )}
        {!notice && task.remind_minutes !== null && open && (
          <span className="text-xs" style={muted}>
            {t("reminded", { n: task.reminded, most: task.remind_most })}
          </span>
        )}
        {unreached && (
          <span className="text-xs" style={{ color: "var(--color-danger)" }}>
            {notice ? t("noticeNotDelivered") : t("notDelivered")}
          </span>
        )}
      </div>
      <p className="mt-2 wrap-anywhere" style={{ whiteSpace: "pre-wrap" }}>
        {task.text}
      </p>
      {task.due_at && (
        <p className="mt-1 text-xs" style={muted}>
          {t("dueAt", { when: when(task.due_at) })}
        </p>
      )}
      {drafted && (
        <div className="mt-3 rounded-md px-3 py-2" style={{ border: "1px solid var(--color-border-default)" }}>
          <p style={muted}>
            {t("answerDraft", { answer: notice ? t("gotIt") : t(`event.${drafted.answer}`) })}
          </p>
          {drafted.text && (
            <p className="mt-1 wrap-anywhere" style={{ whiteSpace: "pre-wrap" }}>
              {drafted.text}
            </p>
          )}
          <div className="mt-2 flex flex-wrap gap-2">
            <button
              type="button"
              className="btn-primary"
              disabled={deciding}
              onClick={() => void decide(() => api.tasks.sendAnswerDraft(drafted.id))}
            >
              {t("sendDraft")}
            </button>
            <button
              type="button"
              className="btn-ghost"
              disabled={deciding}
              onClick={() => void decide(() => api.tasks.dropAnswerDraft(drafted.id))}
            >
              {t("dropDraft")}
            </button>
          </div>
        </div>
      )}
      <div className="mt-3 flex flex-wrap gap-2">
        {notice && task.for_me && open && (
          <button type="button" className="btn-primary" onClick={() => void answer("done")}>
            {t("gotIt")}
          </button>
        )}
        {!notice && task.for_me && task.state === "open" && (
          <button type="button" className="btn-ghost" onClick={() => void answer("acknowledged")}>
            {t("acknowledge")}
          </button>
        )}
        {!notice && task.for_me && open && (
          <>
            <button type="button" className="btn-primary" onClick={() => void answer("done")}>
              {t("done")}
            </button>
            <button type="button" className="btn-ghost" onClick={() => setStuck((s) => !s)}>
              {t("stuck")}
            </button>
          </>
        )}
        {!notice && task.mine && !task.for_me && open && (
          <>
            <button type="button" className="btn-ghost" onClick={() => void act(() => api.tasks.remind(task.id))}>
              {t("remindAgain")}
            </button>
            <button type="button" className="btn-ghost" onClick={() => void act(() => api.tasks.withdraw(task.id))}>
              {t("withdraw")}
            </button>
          </>
        )}
        {!notice && task.mine && (task.state === "stuck" || task.state === "done") && (
          <button type="button" className="btn-ghost" onClick={() => void act(() => api.tasks.reopen(task.id))}>
            {t("reopen")}
          </button>
        )}
      </div>
      {stuck && (
        <form
          className="mt-3 flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void answer("stuck", why).then((done) => done && setStuck(false));
          }}
        >
          <input
            className="input min-w-0 flex-1"
            aria-label={t("why")}
            placeholder={t("why")}
            maxLength={1000}
            value={why}
            onChange={(e) => setWhy(e.target.value)}
          />
          <button type="submit" className="btn-primary" disabled={!why.trim()}>
            {t("stuckSend")}
          </button>
        </form>
      )}
      {task.events.length > 0 && (
        <details className="mt-3">
          <summary className="cursor-pointer text-xs" style={muted}>
            {t("record", { count: task.events.length })}
          </summary>
          <ol className="mt-2 grid gap-1 text-xs" style={muted}>
            {task.events.map((e, i) => (
              <li key={i}>
                {when(e.at)} · {e.by ?? t("gateway")} · {t(`event.${e.kind as "sent"}`)}
                {e.reached === true && ` · ${t("reached")}`}
                {e.reached === false && ` · ${t("notReached")}`}
                {e.text && ` · ${e.text}`}
              </li>
            ))}
          </ol>
        </details>
      )}
    </div>
  );
}
