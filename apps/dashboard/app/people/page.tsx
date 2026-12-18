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
import { ApiError, api, type LineView, type NewLink, type PersonReachView, type PersonView, type ReachedView, type TreeTeamView } from "@/lib/api";
import { basePath } from "@/lib/base";

const muted = { color: "var(--color-body)" };
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
const calls = (p: PersonView) => p.name ?? p.display_name;

type Given = { name: string; link: string };

/** The page opened over an SSH tunnel is at an address nobody else has. */
const joinAt = ({ token, origin }: NewLink) => `${origin ?? location.origin}${basePath()}/join#${token}`;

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
                      <span className="pill" style={{ ...PILL, color: "var(--color-danger)" }}>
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
                  <Reaches person={p} />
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
      {people && <Lines people={people} />}
      {people && <Teams />}
    </div>
  );
}

/** Whom someone reaches and who reaches them, with why, read when opened. */
function Reaches({ person }: { person: PersonView }) {
  const t = useTranslations("login.people");
  const [view, setView] = useState<PersonReachView | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const format = useFormatter();
  const why = (r: ReachedView) =>
    [
      ...r.teams,
      ...(r.line === null
        ? []
        : [
            [
              t("whyLine", { reason: r.line }),
              ...(r.line_by === null ? [] : [t("lineBy", { name: r.line_by })]),
              r.line_until === null
                ? t("lineNoEnd")
                : t("lineUntil", { when: format.dateTime(new Date(r.line_until), { dateStyle: "medium" }) }),
            ].join(", "),
          ]),
    ].join(" · ");
  const list = (rows: ReachedView[]) =>
    rows.length === 0 ? (
      <p style={muted}>{t("reachesNone")}</p>
    ) : (
      <ul className="grid gap-0.5">
        {rows.map((r) => (
          <li key={r.id}>
            {r.name} <span style={muted}>({why(r)})</span>
          </li>
        ))}
      </ul>
    );
  return (
    <details
      className="mt-2"
      onToggle={(e) => {
        // As it is now, each time it is opened.
        if ((e.target as HTMLDetailsElement).open) {
          setFailed(null);
          api.login.personReach(person.id).then(setView, (err) => setFailed(said(err)));
        }
      }}
    >
      <summary className="cursor-pointer text-xs" style={muted}>
        {t("reachesTitle")}
      </summary>
      {failed && <p className="mt-2 text-xs">{failed}</p>}
      {view && (
        <div className="mt-2 grid gap-3 text-xs sm:grid-cols-2">
          <div>
            <p className="mb-1 font-medium">{t("reachesThem")}</p>
            {list(view.reaches)}
          </div>
          <div>
            <p className="mb-1 font-medium">{t("reachedBy")}</p>
            {list(view.reached_by)}
          </div>
        </div>
      )}
    </details>
  );
}

/**
 * The teams as a tree (issue #459): a team whose lead is in another team is
 * under it. Each with its lead, its people, and whether it is open to all.
 */
function Teams() {
  const t = useTranslations("login.people");
  const [teams, setTeams] = useState<TreeTeamView[] | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const load = useCallback(() => api.login.tree().then(setTeams, (e) => setNote(said(e))), []);
  useEffect(() => void load(), [load]);
  async function act(work: () => Promise<void>) {
    setNote(null);
    try {
      await work();
      await load();
    } catch (e) {
      setNote(said(e));
    }
  }
  const all = teams ?? [];
  const below = (id: string) => all.filter((team) => team.under.includes(id));
  const tops = all.filter((team) => team.under.length === 0);
  const reached = new Set<string>();
  const walk = (id: string) => {
    if (reached.has(id)) return;
    reached.add(id);
    below(id).forEach((team) => walk(team.id));
  };
  tops.forEach((team) => walk(team.id));
  // Leads in each other's teams make a ring with no top: going up from a
  // team not reached comes round to the ring, one of which is shown on top.
  for (const team of all) {
    if (reached.has(team.id)) continue;
    const up = new Set<string>();
    let ring = team;
    while (!up.has(ring.id)) {
      up.add(ring.id);
      ring = all.find((other) => other.id === ring.under[0]) ?? ring;
    }
    tops.push(ring);
    walk(ring.id);
  }
  const node = (team: TreeTeamView, path: string[]) => {
    const under = below(team.id).filter((next) => !path.includes(next.id));
    return (
      <li key={team.id}>
        <div className="card flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-sm" data-team={team.name}>
          <div className="min-w-0">
            <span className="font-medium wrap-anywhere">{team.name}</span>{" "}
            <span className="text-xs" style={muted}>
              {t("treePeople", { count: team.people.length })}
              {team.people.length > 0 && `: ${team.people.map((p) => p.name).join(", ")}`}
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <select
              className="input"
              aria-label={t("treeLeadOf", { team: team.name })}
              value={team.lead?.id ?? ""}
              onChange={(e) => void act(() => api.teams.setLead(team.id, e.target.value || null))}
            >
              <option value="">{t("treeNoLead")}</option>
              {team.people.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <label className="inline-flex items-center gap-2">
              <input
                type="checkbox"
                checked={team.open_to_all}
                onChange={(e) => {
                  const open = e.target.checked;
                  void act(() => api.teams.setOpen(team.id, open));
                }}
              />
              {t("treeOpen")}
            </label>
          </div>
        </div>
        {under.length > 0 && (
          <ul className="mt-2 ml-4 grid gap-2 border-l pl-4" style={{ borderColor: "var(--color-border-default)" }}>
            {under.map((next) => node(next, [...path, next.id]))}
          </ul>
        )}
      </li>
    );
  };
  return (
    <section className="mt-10" aria-labelledby="tree-title">
      <h2 id="tree-title" className="display-h3 mb-1">
        {t("treeTitle")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t("treeIntro")}
      </p>
      {teams !== null && teams.length === 0 && (
        <p className="text-sm" style={muted}>
          {t("treeNone")}
        </p>
      )}
      <ul className="grid gap-2">{tops.map((team) => node(team, [team.id]))}</ul>
      {note && (
        <p className="mt-2 text-xs" style={muted} role="status">
          {note}
        </p>
      )}
    </section>
  );
}

const LINE_DAYS = [7, 30, 90, 365, 0];

/** The lines between people, beside the teams (issue #459): drawn, ended, taken away. */
function Lines({ people }: { people: PersonView[] }) {
  const t = useTranslations("login.people");
  const format = useFormatter();
  const [lines, setLines] = useState<LineView[] | null>(null);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [both, setBoth] = useState(false);
  const [reason, setReason] = useState("");
  const [days, setDays] = useState(30);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => api.login.lines().then(setLines, (e) => setNote(said(e))), []);
  useEffect(() => void load(), [load]);
  const here = people.filter((p) => !p.disabled);
  async function add(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setNote(null);
    try {
      await api.login.addLine({ from, to, both_ways: both, reason, days });
      setReason("");
      await load();
    } catch (err) {
      setNote(said(err));
    }
    setBusy(false);
  }
  async function remove(line: LineView) {
    if (
      !(await confirmed({
        title: t("lineRemoveTitle", { from: line.from_name, to: line.to_name }),
        body: t("lineRemoveBody"),
        action: t("lineRemove"),
      }))
    ) {
      return;
    }
    const id = line.id;
    setNote(null);
    try {
      await api.login.removeLine(id);
      await load();
    } catch (err) {
      setNote(said(err));
    }
  }
  async function keep(id: string) {
    setNote(null);
    try {
      await api.login.keepLine(id);
      await load();
    } catch (err) {
      setNote(said(err));
    }
  }
  const when = (at: string) => format.dateTime(new Date(at), { dateStyle: "medium" });
  return (
    <section className="mt-10" aria-labelledby="lines-title">
      <h2 id="lines-title" className="display-h3 mb-1">
        {t("linesTitle")}
      </h2>
      <p className="mb-3 text-sm" style={muted}>
        {t("linesIntro")}
      </p>
      {lines !== null && lines.length === 0 && (
        <p className="mb-3 text-sm" style={muted}>
          {t("linesNone")}
        </p>
      )}
      {lines !== null && lines.length > 0 && (
        <ul className="mb-4 grid gap-2">
          {lines.map((l) => (
            <li key={l.id} className="card flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-sm">
              <div className="min-w-0">
                <span className="font-medium">
                  {l.from_name} {l.both_ways ? "⇄" : "→"} {l.to_name}
                </span>{" "}
                {l.holds && l.review && (
                  <span className="pill" style={{ ...PILL, color: "var(--color-danger)" }} title={t("lineReviewWhy")}>
                    {t("lineReview")}
                  </span>
                )}{" "}
                <span style={muted}>{l.reason}</span>
                <p className="text-xs" style={muted}>
                  {[
                    l.ends_at === null ? t("lineNoEnd") : t(l.holds ? "lineUntil" : "lineEnded", { when: when(l.ends_at) }),
                    ...(l.made_by === null ? [] : [t("lineBy", { name: l.made_by })]),
                  ].join(" · ")}
                </p>
              </div>
              <div className="flex shrink-0 gap-2">
                {l.holds && l.review && (
                  <button type="button" className="btn-ghost" onClick={() => void keep(l.id)}>
                    {t("lineKeep")}
                  </button>
                )}
                <button type="button" className="btn-ghost" onClick={() => void remove(l)}>
                  {t("lineRemove")}
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
      <form className="card grid gap-3 px-4 py-4 text-sm" onSubmit={add}>
        <div className="grid gap-3 sm:grid-cols-2">
          <div className="grid gap-1">
            <label htmlFor="line-from" style={muted}>
              {t("lineFrom")}
            </label>
            <select id="line-from" className="input" value={from} onChange={(e) => setFrom(e.target.value)}>
              <option value="">—</option>
              {here.map((p) => (
                <option key={p.id} value={p.id}>
                  {calls(p)}
                </option>
              ))}
            </select>
          </div>
          <div className="grid gap-1">
            <label htmlFor="line-to" style={muted}>
              {t("lineTo")}
            </label>
            <select id="line-to" className="input" value={to} onChange={(e) => setTo(e.target.value)}>
              <option value="">—</option>
              {here.map((p) => (
                <option key={p.id} value={p.id}>
                  {calls(p)}
                </option>
              ))}
            </select>
          </div>
        </div>
        <label className="inline-flex items-center gap-2">
          <input type="checkbox" checked={both} onChange={(e) => setBoth(e.target.checked)} />
          {t("lineBoth")}
        </label>
        <label className="grid gap-1">
          <span style={muted}>{t("lineReason")}</span>
          <input className="input" maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} />
        </label>
        <div className="grid gap-1">
          <label htmlFor="line-days" style={muted}>
            {t("lineDays")}
          </label>
          <select id="line-days" className="input" value={days} onChange={(e) => setDays(Number(e.target.value))}>
            {LINE_DAYS.map((d) => (
              <option key={d} value={d}>
                {d === 0 ? t("lineNoEnd") : t("lineForDays", { days: d })}
              </option>
            ))}
          </select>
        </div>
        <div className="flex items-center gap-3">
          <button
            type="submit"
            className="btn-primary"
            disabled={busy || !from || !to || from === to || !reason.trim()}
          >
            {t("lineAdd")}
          </button>
          {note && (
            <span className="text-xs" style={muted} role="status">
              {note}
            </span>
          )}
        </div>
      </form>
    </section>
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
