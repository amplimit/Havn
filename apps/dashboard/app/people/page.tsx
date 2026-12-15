"use client";

/**
 * `/people`: who signs in to the dashboard (issue #453), for the gateway's
 * operator: adding someone, a new link, and letting in no more whoever left.
 */

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { confirmed } from "@/components/Confirm";
import { LoginError, LoginField, PILL } from "@/components/LoginCard";
import { SkeletonList } from "@/components/SkeletonList";
import { useCopy } from "@/components/Widgets";
import { ApiError, api, type NewLink, type PersonView } from "@/lib/api";

const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
const calls = (p: PersonView) => p.name ?? p.display_name;

type Given = { name: string; link: string };

/** The page opened over an SSH tunnel is at an address nobody else has. */
const joinAt = ({ token, origin }: NewLink) => `${origin ?? location.origin}/join#${token}`;

export default function PeoplePage() {
  const t = useTranslations("login.people");
  const format = useFormatter();
  const [people, setPeople] = useState<PersonView[] | null>(null);
  const [on, setOn] = useState<boolean | null>(null);
  const [given, setGiven] = useState<Given | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      Promise.all([api.login.people(), api.login.settings()]).then(
        ([all, settings]) => {
          setPeople(all);
          setOn(settings.on);
        },
        (e) => setError(e instanceof ApiError && e.status === 403 ? t("refused") : said(e)),
      ),
    [t],
  );
  useEffect(() => void load(), [load]);

  async function act(work: () => Promise<void>) {
    setError(null);
    try {
      await work();
      await load();
    } catch (e) {
      setError(said(e));
    }
  }
  async function newLink(p: PersonView) {
    const name = calls(p);
    if (!(await confirmed({ title: t("newLinkTitle", { name }), body: t("newLinkBody"), action: t("newLink") }))) return;
    await act(async () => {
      setGiven({ name, link: joinAt(await api.login.newLink(p.id)) });
    });
  }
  async function setDisabled(p: PersonView, disabled: boolean) {
    const name = calls(p);
    if (
      disabled &&
      !(await confirmed({
        title: t("disableTitle", { name }),
        body: t("disableBody"),
        action: t("disable"),
        danger: true,
      }))
    ) {
      return;
    }
    await act(() => api.login.setDisabled(p.id, disabled));
  }
  const when = (seconds: number) => format.dateTime(seconds * 1000, { dateStyle: "medium", timeStyle: "short" });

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
      {people === null && !error && <SkeletonList />}
      {on === false && (
        <p className="mb-6 text-sm" style={muted}>
          {t.rich("off", {
            link: (chunks) => (
              <Link href="/settings" className="underline">
                {chunks}
              </Link>
            ),
          })}
        </p>
      )}
      {given && <GivenLink given={given} onDone={() => setGiven(null)} />}
      {on && (
        <Add
          onAdded={(next) => {
            setGiven(next);
            void load();
          }}
        />
      )}
      {people && (
        <section className="mt-8" aria-labelledby="accounts-title">
          <h2 id="accounts-title" className="display-h3 mb-3">
            {t("listTitle")}
          </h2>
          <ul className="grid gap-3">
            {people.map((p) => (
              <li key={p.id} className="card flex flex-wrap items-center justify-between gap-4 px-5 py-4">
                <div className="min-w-0 text-sm">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium wrap-anywhere">{calls(p)}</span>
                    {p.name && p.display_name !== p.name && <span style={muted}>{p.display_name}</span>}
                    {p.this && <span className="pill" style={PILL}>{t("you")}</span>}
                    {p.operator && (
                      <span className="pill" style={PILL} title={t("operatorTitle")}>
                        {t("operator")}
                      </span>
                    )}
                    {p.disabled && (
                      <span className="pill" style={{ ...PILL, color: "var(--color-ruby)" }}>
                        {t("disabled")}
                      </span>
                    )}
                    {p.reached_by_list && (
                      <span className="pill" style={PILL}>
                        {t("reachOn", {
                          count: p.reach_list.filter((id) => people.some((o) => o.id === id && !o.disabled)).length,
                        })}
                      </span>
                    )}
                  </div>
                  <p className="mt-1 text-xs" style={muted}>
                    {[
                      t("agents", { count: p.agents.length }),
                      p.last_seen_at === null ? t("never") : t("seen", { when: when(p.last_seen_at) }),
                      ...(p.has_password ? [] : [t("noPassword")]),
                      ...(p.link_until === null ? [] : [t("linkOpen", { when: when(p.link_until) })]),
                    ].join(" · ")}
                  </p>
                  <Reach person={p} people={people} onSaved={load} />
                  {p.agents.length > 0 && (
                    <ul className="mt-2 flex flex-wrap gap-1.5" aria-label={t("agentsOf", { name: calls(p) })}>
                      {p.agents.map((a) => (
                        <li key={a.name} className="pill text-xs" style={PILL}>
                          {a.name}
                          {a.main && ` · ${t("main")}`}
                          {` · ${a.running ? t("running") : t("stopped")}`}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                {on && (
                  <div className="flex shrink-0 gap-2">
                    {!p.disabled && p.name && (
                      <button type="button" className="btn-ghost" onClick={() => void newLink(p)}>
                        {t("newLink")}
                      </button>
                    )}
                    {!p.this && (
                      <button type="button" className="btn-ghost" onClick={() => void setDisabled(p, !p.disabled)}>
                        {p.disabled ? t("enable") : t("disable")}
                      </button>
                    )}
                  </div>
                )}
              </li>
            ))}
          </ul>
          <p className="mt-4 text-sm" style={muted}>
            {t.rich("teams", {
              link: (chunks) => (
                <Link href="/teams" className="underline">
                  {chunks}
                </Link>
              ),
            })}
          </p>
        </section>
      )}
    </div>
  );
}

/** Whether only the people on a list reach someone, and who is on it. */
function Reach({ person, people, onSaved }: { person: PersonView; people: PersonView[]; onSaved: () => Promise<void> }) {
  const t = useTranslations("login.people");
  const [byList, setByList] = useState(person.reached_by_list);
  const [allowed, setAllowed] = useState<string[]>(person.reach_list);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  // Who left stays listed while on it, to be taken off.
  const others = people.filter(
    (other) => other.id !== person.id && (!other.disabled || person.reach_list.includes(other.id)),
  );
  const toggle = (id: string) => setAllowed((now) => (now.includes(id) ? now.filter((x) => x !== id) : [...now, id]));
  async function save() {
    setBusy(true);
    setNote(null);
    try {
      await api.login.setReach(person.id, byList, allowed);
      setNote(t("reachSaved"));
      await onSaved();
    } catch (e) {
      setNote(said(e));
    }
    setBusy(false);
  }
  return (
    <details className="mt-2">
      <summary className="cursor-pointer text-xs" style={muted}>
        {t("reach")}
      </summary>
      <div className="mt-2 grid gap-2 text-sm">
        <label className="inline-flex items-center gap-2">
          <input type="checkbox" checked={byList} onChange={(e) => setByList(e.target.checked)} />
          {t("reachBy")}
        </label>
        <p className="text-xs" style={muted}>
          {t("reachHint")}
        </p>
        {byList && (
          <fieldset className="grid gap-1">
            <legend className="text-xs" style={muted}>
              {t("reachList")}
            </legend>
            {others.length === 0 && <p style={muted}>{t("reachNone")}</p>}
            <div className="flex flex-wrap gap-x-5 gap-y-1">
              {others.map((other) => (
                <label key={other.id} className="inline-flex items-center gap-2">
                  <input type="checkbox" checked={allowed.includes(other.id)} onChange={() => toggle(other.id)} />
                  {calls(other)}
                  {other.disabled && ` (${t("reachLeft")})`}
                </label>
              ))}
            </div>
          </fieldset>
        )}
        <div className="flex items-center gap-3">
          <button type="button" className="btn-ghost" disabled={busy} onClick={() => void save()}>
            {t("reachSave")}
          </button>
          {note && (
            <span className="text-xs" style={muted} role="status">
              {note}
            </span>
          )}
        </div>
      </div>
    </details>
  );
}

function Add({ onAdded }: { onAdded: (given: Given) => void }) {
  const t = useTranslations("login.people");
  const [name, setName] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const link = joinAt(await api.login.add(name, displayName));
      onAdded({ name: name.trim(), link });
      setName("");
      setDisplayName("");
    } catch (e) {
      setError(said(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="card px-5 py-4" aria-labelledby="add-title">
      <h2 id="add-title" className="display-h3 mb-1">
        {t("addTitle")}
      </h2>
      <p className="mb-4 text-sm" style={muted}>
        {t("addBody")}
      </p>
      <form onSubmit={onSubmit} className="grid gap-4 sm:grid-cols-2">
        <LoginField label={t("name")} value={name} onChange={setName} autoComplete="off" hint={t("nameHint")} />
        <div className="grid content-start gap-1 text-sm">
          <label htmlFor="display-name" style={{ color: "var(--color-label)" }}>
            {t("displayName")}
          </label>
          <input
            id="display-name"
            className="input"
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
            autoComplete="off"
          />
        </div>
        <div className="flex items-center gap-3 sm:col-span-2">
          <button type="submit" className="btn-primary" disabled={busy || !name.trim()}>
            {busy ? t("adding") : t("add")}
          </button>
          <LoginError>{error}</LoginError>
        </div>
      </form>
    </section>
  );
}

/** A link, shown this once: the gateway keeps a hash of it. */
function GivenLink({ given, onDone }: { given: Given; onDone: () => void }) {
  const t = useTranslations("login.people");
  const [copied, copy] = useCopy();
  const { link } = given;
  return (
    <section className="card mb-6 px-5 py-4" aria-labelledby="link-title" role="status">
      <h2 id="link-title" className="display-h3 mb-1 wrap-anywhere">
        {t("linkTitle", { name: given.name })}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t("linkBody")}
      </p>
      <p className="mb-3 text-sm wrap-anywhere">
        <code className="font-mono">{link}</code>
      </p>
      <div className="flex gap-2">
        <button type="button" className="btn-primary" onClick={(e) => void copy(link, e.currentTarget)}>
          {copied ? t("copied") : t("copy")}
        </button>
        <button type="button" className="btn-ghost" onClick={onDone}>
          {t("done")}
        </button>
      </div>
    </section>
  );
}
