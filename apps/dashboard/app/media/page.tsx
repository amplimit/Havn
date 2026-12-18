"use client";

/**
 * `/media`: the models and services that make pictures, transcribe speech
 * and watch videos for agents (issue #443), each turned on, changed and
 * tried here; on a gateway with `trust_header`, shown.
 */

import { useEffect, useId, useState } from "react";
import { useTranslations } from "use-intl";
import { SkeletonList } from "@/components/SkeletonList";
import {
  ApiError,
  api,
  type MediaCheck,
  type MediaSection,
  type MediaSettings,
  type TranscriptionSetting,
} from "@/lib/api";

const muted = { color: "var(--color-body)" };
const code = (chunks: React.ReactNode) => <code className="font-mono">{chunks}</code>;

export default function MediaPage() {
  const t = useTranslations("media");
  const [view, setView] = useState<MediaSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    api.media
      .get()
      .then((v) => !cancelled && setView(v))
      .catch((e) => !cancelled && setError(e instanceof Error ? e.message : String(e)));
    return () => {
      cancelled = true;
    };
  }, []);
  // What came of the last save, by section: kept here, as a card starts anew
  // from what was saved.
  const [notes, setNotes] = useState<Partial<Record<MediaSection, Note>>>({});
  const key = (what: MediaSection) => `${what}:${JSON.stringify(view?.[what])}`;
  const of = (what: MediaSection, view: MediaSettings) => ({
    view,
    onView: setView,
    note: notes[what] ?? null,
    onNote: (note: Note | null) => setNotes((all) => ({ ...all, [what]: note ?? undefined })),
  });
  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p className="mt-2" style={{ ...muted, fontSize: 18, lineHeight: 1.4 }}>
          {t("intro")}
        </p>
        {view && !view.editable && (
          <p className="mt-3 text-sm" style={{ color: "var(--color-danger)" }}>
            {t("readOnly")}
          </p>
        )}
      </header>
      {error && (
        <p className="card mb-6 px-4 py-3 text-sm" role="alert" style={{ color: "var(--color-danger)" }}>
          {error}
        </p>
      )}
      {!view && !error && <SkeletonList />}
      {view && (
        <div className="grid gap-6">
          <Images key={key("images")} {...of("images", view)} />
          <Transcription key={key("transcription")} {...of("transcription", view)} />
          <Video key={key("video")} {...of("video", view)} />
        </div>
      )}
    </div>
  );
}

type Note = { ok: boolean; text: string };
type CardProps = {
  view: MediaSettings;
  onView: (view: MediaSettings) => void;
  note: Note | null;
  onNote: (note: Note | null) => void;
};

function Images(card: CardProps) {
  const { view } = card;
  const t = useTranslations("media.images");
  const name = useTranslations("media")("model");
  const [model, setModel] = useState(view.images?.model ?? "");
  const [perDay, setPerDay] = useState(String(view.images?.per_day ?? 20));
  return (
    <Card
      what="images"
      title={t("title")}
      body={t.rich("body", { code })}
      {...card}
      set={{ model: model.trim(), per_day: Number(perDay) }}
      ready={model.trim() !== "" && Number.isInteger(Number(perDay)) && Number(perDay) > 0}
    >
      <Field label={name} hint={t("modelHint", { providers: view.image_providers.join(", ") })}>
        {(id, hint) => (
          <input id={id} aria-describedby={hint} className="input" value={model} onChange={(e) => setModel(e.target.value)} />
        )}
      </Field>
      <Field label={t("perDay")} hint={t("perDayHint")}>
        {(id, hint) => (
          <input
            id={id}
            aria-describedby={hint}
            className="input"
            type="number"
            min={1}
            value={perDay}
            onChange={(e) => setPerDay(e.target.value)}
          />
        )}
      </Field>
    </Card>
  );
}

function Transcription(card: CardProps) {
  const { view } = card;
  const t = useTranslations("media.transcription");
  const name = useTranslations("media")("model");
  const was = view.transcription;
  const [kind, setKind] = useState<TranscriptionSetting["kind"]>(was?.kind ?? "endpoint");
  const of = was?.kind === "endpoint" ? was : null;
  const [service, setService] = useState({
    // Not told where one cannot change them.
    base_url: of ? (of.base_url ?? "") : "https://api.openai.com/v1",
    model: of?.model ?? "gpt-4o-mini-transcribe",
    api_key_env: of ? (of.api_key_env ?? "") : "OPENAI_API_KEY",
  });
  const [model, setModel] = useState(was?.kind === "model" ? was.model : "");
  const text = (field: keyof typeof service, label: string, hint?: string) => (
    <Field label={label} hint={hint}>
      {(id, described) => (
        <input
          id={id}
          aria-describedby={described}
          className="input"
          value={service[field]}
          onChange={(e) => setService({ ...service, [field]: e.target.value })}
        />
      )}
    </Field>
  );
  return (
    <Card
      what="transcription"
      title={t("title")}
      body={t.rich("body", { code })}
      {...card}
      set={kind === "endpoint" ? { kind, ...service } : { kind, model }}
      ready={kind === "endpoint" ? service.base_url.trim() !== "" && service.model.trim() !== "" : model !== ""}
      told={(check) => (check.said === "" ? t("heardNothing") : null)}
      costs={was?.kind === "endpoint" ? t("checkCosts") : undefined}
    >
      <Field label={t("kind")}>
        {(id) => (
          <select id={id} className="input" value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
            <option value="endpoint">{t("kinds.endpoint")}</option>
            <option value="model">{t("kinds.model")}</option>
          </select>
        )}
      </Field>
      {kind === "endpoint" ? (
        <>
          {view.editable && text("base_url", t("baseUrl"), t("baseUrlHint"))}
          {text("model", name)}
          {view.editable && text("api_key_env", t("keyEnv"), t("keyEnvHint"))}
        </>
      ) : (
        <Listed models={view.models} value={model} hint={t("modelHint")} onChange={setModel} />
      )}
    </Card>
  );
}

function Video(card: CardProps) {
  const { view } = card;
  const t = useTranslations("media.video");
  const [model, setModel] = useState(view.video?.model ?? "");
  const [maxMb, setMaxMb] = useState(String(view.video?.max_mb ?? 20));
  const size = Number(maxMb);
  return (
    <Card
      what="video"
      title={t("title")}
      body={t.rich("body", { code })}
      {...card}
      set={{ kind: "model", model, max_mb: size }}
      ready={model !== "" && Number.isInteger(size) && size >= 1 && size <= 30}
    >
      <Listed models={view.models} value={model} hint={t("modelHint")} onChange={setModel} />
      <Field label={t("maxMb")} hint={t("maxMbHint")}>
        {(id, hint) => (
          <input
            id={id}
            aria-describedby={hint}
            className="input"
            type="number"
            min={1}
            max={30}
            value={maxMb}
            onChange={(e) => setMaxMb(e.target.value)}
          />
        )}
      </Field>
    </Card>
  );
}

/** A model of the list; one set by hand that is not on it stays shown. */
function Listed({
  models,
  value,
  hint,
  onChange,
}: {
  models: string[];
  value: string;
  hint: string;
  onChange: (model: string) => void;
}) {
  const t = useTranslations("media");
  // Also once another is picked: it can be gone back to.
  const [first] = useState(value);
  const all = first && !models.includes(first) ? [first, ...models] : models;
  return (
    <Field label={t("model")} hint={hint}>
      {(id, described) => (
        <select
          id={id}
          aria-describedby={described}
          className="input"
          value={value}
          onChange={(e) => onChange(e.target.value)}
        >
          <option value="" />
          {all.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      )}
    </Field>
  );
}

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: (id: string, hint: string | undefined) => React.ReactNode;
}) {
  const id = useId();
  return (
    <div className="grid gap-1 text-sm">
      <label htmlFor={id} style={{ color: "var(--color-label)" }}>
        {label}
      </label>
      {children(id, hint ? `${id}-hint` : undefined)}
      {hint && (
        <p id={`${id}-hint`} className="text-xs wrap-anywhere" style={muted}>
          {hint}
        </p>
      )}
    </div>
  );
}

/** One of the three: its fields, saved as `set`, turned off and tried. */
function Card({
  what,
  title,
  body,
  view,
  onView,
  note,
  onNote,
  set,
  ready,
  told,
  costs,
  children,
}: CardProps & {
  what: MediaSection;
  title: string;
  body: React.ReactNode;
  set: object;
  ready: boolean;
  /** What to say of a check that worked, in place of its answer. */
  told?: (check: MediaCheck) => string | null;
  /** On whose account it is tried, when not on the caller's. */
  costs?: string;
  children: React.ReactNode;
}) {
  const t = useTranslations("media");
  const [busy, setBusy] = useState<"saving" | "checking" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [check, setCheck] = useState<MediaCheck | null>(null);
  const on = view[what] !== null;

  async function save(value: object | null) {
    setBusy("saving");
    setError(null);
    setCheck(null);
    onNote(null);
    try {
      onView(await api.media.put(what, view.version, value));
      onNote({ ok: true, text: value === null ? t("turnedOff") : t("saved") });
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        await api.media.get().then(onView).catch(() => {});
        onNote({ ok: false, text: t("conflict") });
      } else {
        onNote({ ok: false, text: e instanceof Error ? e.message : String(e) });
      }
    } finally {
      setBusy(null);
    }
  }
  async function tryIt() {
    setBusy("checking");
    setError(null);
    setCheck(null);
    onNote(null);
    try {
      setCheck(await api.media.check(what, view.version));
    } catch (e) {
      const now =
        e instanceof ApiError && e.status === 409
          ? await api.media.get().catch(() => null)
          : null;
      if (now) onView(now);
      if (now && now.version !== view.version) {
        onNote({ ok: false, text: t("conflict") });
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setBusy(null);
    }
  }

  return (
    <section className="card px-4 py-4" aria-labelledby={`${what}-title`}>
      <div className="flex items-center gap-3">
        <h2 id={`${what}-title`} className="display-h3">
          {title}
        </h2>
        <span
          className="pill"
          style={
            on
              ? { background: "var(--color-success-tint)", color: "var(--color-success-text)" }
              : { background: "var(--color-neutral-tint)", color: "var(--color-body)" }
          }
        >
          {on ? t("on") : t("off")}
        </span>
      </div>
      <p className="mt-2 text-sm" style={muted}>
        {body}
      </p>
      <form
        className="mt-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void save(set);
        }}
      >
        <fieldset className="grid gap-4" disabled={!view.editable || busy !== null}>
          {children}
          {view.editable && (
            <div className="flex flex-wrap items-center gap-3">
              <button type="submit" className="btn-primary" disabled={!ready}>
                {busy === "saving" ? t("saving") : t("save")}
              </button>
              {on && (
                <>
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={view.waiting.includes(what)}
                    onClick={() => void tryIt()}
                  >
                    {busy === "checking" ? t("checking") : t("check")}
                  </button>
                  <button type="button" className="btn-ghost" onClick={() => void save(null)}>
                    {t("turnOff")}
                  </button>
                  <span className="text-xs" style={muted}>
                    {costs ?? t("checkCosts")}
                  </span>
                </>
              )}
            </div>
          )}
        </fieldset>
      </form>
      {view.waiting.includes(what) && (
        <p className="mt-3 text-sm" style={{ color: "var(--color-danger)" }}>
          {t("waiting")}
        </p>
      )}
      <div role="status" className="mt-3 text-sm empty:mt-0">
        {note && (
          <p
            className="wrap-anywhere"
            style={{ color: note.ok ? "var(--color-success-text)" : "var(--color-danger)" }}
          >
            {note.text}
          </p>
        )}
        {error && (
          <p className="wrap-anywhere" style={{ color: "var(--color-danger)" }}>
            {error}
          </p>
        )}
        {check &&
          (check.ok ? (
            <>
              <p className="wrap-anywhere" style={{ color: "var(--color-success-text)" }}>
                {t("worked")} {told?.(check) ?? t("said", { said: check.said })}
              </p>
              {check.picture && (
                // eslint-disable-next-line @next/next/no-img-element -- a data URL, made just now
                <img src={check.picture} alt={t("images.made")} className="mt-2 rounded" style={{ maxWidth: 240 }} />
              )}
            </>
          ) : (
            <p className="wrap-anywhere" style={{ color: "var(--color-danger)" }}>
              {t("failed", { why: check.said })}
            </p>
          ))}
      </div>
    </section>
  );
}
