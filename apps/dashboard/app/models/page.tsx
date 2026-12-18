"use client";

import { useEffect, useRef, useState } from "react";
import { MoreHorizontal } from "lucide-react";
import { useFormatter, useTranslations } from "use-intl";
import {
  ApiError,
  LLM_PROVIDERS as PROVIDERS,
  api,
  endpointOf,
  modelName,
  thinkingChoices,
  type ModelCheck,
  type ModelEntry,
  type ModelsView,
  type ThinkingSpec,
} from "@/lib/api";
import { SkeletonList } from "@/components/SkeletonList";

type Price = NonNullable<ModelEntry["price"]>;
type ModelsT = ReturnType<typeof useTranslations<"models">>;

// As the usage page shows dollars: with no grouping, so what it shows can
// be typed back.
function perMillion(n: number, format: ReturnType<typeof useFormatter>): string {
  return format.number(n, {
    style: "currency",
    currency: "USD",
    currencyDisplay: "narrowSymbol",
    minimumFractionDigits: 2,
    maximumFractionDigits: 6,
    useGrouping: false,
  });
}

// A thinking choice as read: "on" and "off" in the dashboard's language,
// levels and budgets as the provider names them.
function choiceName(choice: string, t: ModelsT): string {
  if (choice === "on") return t("thinking.on");
  if (choice === "off") return t("thinking.off");
  return choice;
}

// A price as typed: decimal digits, with a point or a comma; nothing a
// `Number` would read otherwise (0x10, 0b11). "1,500" could be either a
// thousand and a half or one and a half, so it is refused.
function parsePrice(typed: string): number | null {
  const trimmed = typed.trim();
  if (/^[1-9]\d{0,2},\d{3}$/.test(trimmed)) return null;
  const t = trimmed.replace(/^(\d*),(\d+)$/, "$1.$2");
  if (!/^(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(t)) return null;
  const n = Number(t);
  return Number.isFinite(n) ? n : null;
}

export default function ModelsPage() {
  const t = useTranslations("models");
  const format = useFormatter();
  const [view, setView] = useState<ModelsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [provider, setProvider] = useState("anthropic");
  const [name, setName] = useState("");
  const [label, setLabel] = useState("");
  const [maxOutput, setMaxOutput] = useState("");
  const [makeDefault, setMakeDefault] = useState(false);
  const [vision, setVision] = useState<"" | "yes" | "no">("");
  const [video, setVideo] = useState<"" | "yes" | "no">("");
  // Only OpenRouter and Gemini models are sent videos (issue #355).
  const sendsVideo = provider === "openrouter" || provider === "gemini";

  useEffect(() => {
    api.models
      .get()
      .then(setView)
      .catch((e) => setError(e instanceof Error ? e.message : String(e)));
  }, []);

  async function save(
    defaultModel: string | null,
    models: ModelEntry[],
    titleModel: string | null = view?.title_model ?? null,
  ) {
    setBusy(true);
    setError(null);
    try {
      setView(
        await api.models.put({
          version: view?.version ?? "",
          default_model: defaultModel,
          // A model no longer listed no longer titles chats.
          title_model: titleModel && models.some((m) => m.id === titleModel) ? titleModel : null,
          models,
        }),
      );
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        setError(t("conflict"));
        api.models.get().then(setView).catch(() => {});
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function onAdd(e: React.FormEvent) {
    e.preventDefault();
    if (!view) return;
    const id = `${provider}:${name.trim()}`;
    const entry: ModelEntry = { id };
    if (label.trim()) entry.label = label.trim();
    if (vision) entry.vision = vision === "yes";
    if (video && sendsVideo) entry.video = video === "yes";
    if (maxOutput.trim()) {
      const n = Number(maxOutput);
      if (!Number.isInteger(n) || n <= 0) {
        setError(t("add.maxOutputInvalid"));
        return;
      }
      entry.max_output_tokens = n;
    }
    const saved = await save(makeDefault ? id : view.default_model, [
      ...view.models,
      entry,
    ]);
    if (saved) {
      setName("");
      setLabel("");
      setMaxOutput("");
      setMakeDefault(false);
      setVision("");
      setVideo("");
    }
  }

  function remove(id: string) {
    if (!view) return;
    save(
      view.default_model === id ? null : view.default_model,
      view.models.filter((m) => m.id !== id),
    );
  }

  function move(index: number, by: number) {
    if (!view) return;
    const models = [...view.models];
    const [m] = models.splice(index, 1);
    models.splice(index + by, 0, m);
    save(view.default_model, models);
  }

  const editable = view?.editable ?? false;
  const endpoints = view?.endpoints ?? [];

  return (
    <div className="mx-auto max-w-4xl px-4 py-8 sm:px-8 sm:py-12">
      <header className="mb-8">
        <h1 className="display-h1">{t("title")}</h1>
        <p className="mt-2" style={{ color: "var(--color-body)", fontSize: 18 }}>
          {t.rich("intro", {
            code: (chunks) => <code className="font-mono">{chunks}</code>,
          })}
        </p>
        {view && editable && view.default_model && (
          <p className="mt-3 text-sm" style={{ color: "var(--color-body)" }}>
            {t.rich("defaultSet", {
              model: view.default_model,
              button: (chunks) => (
                <button
                  type="button"
                  className="underline"
                  disabled={busy}
                  onClick={() => save(null, view.models)}
                >
                  {chunks}
                </button>
              ),
            })}
          </p>
        )}
        {view && editable && !view.default_model && view.models.length > 1 && (
          <p className="mt-3 text-sm" style={{ color: "var(--color-body)" }}>
            {t("noDefault")}
          </p>
        )}
        {view && !editable && (
          <p className="mt-3 text-sm" style={{ color: "var(--color-danger)" }}>
            {t("readOnly")}
          </p>
        )}
        {view && view.models.length > 0 && (
          <label className="mt-3 flex flex-wrap items-center gap-2 text-sm" style={{ color: "var(--color-body)" }}>
            {t.rich("titleModel.label", {
              choice: () => (
                <select
                  className="input"
                  value={view.title_model ?? ""}
                  disabled={busy || !editable}
                  onChange={(e) => void save(view.default_model, view.models, e.target.value || null)}
                  aria-label={t("titleModel.aria")}
                >
                  <option value="">{t("titleModel.ownModel")}</option>
                  {view.models.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.label ? t("labelled", { label: m.label, id: m.id }) : m.id}
                    </option>
                  ))}
                </select>
              ),
            })}
            <span>
              {t.rich("titleModel.note", {
                code: (chunks) => <code className="font-mono">{chunks}</code>,
              })}
            </span>
          </label>
        )}
      </header>

      {error && (
        <div
          className="card mb-6 px-4 py-3 text-sm"
          style={{ color: "var(--color-danger)", borderColor: "var(--color-danger-border)" }}
        >
          {error}
        </div>
      )}

      {editable && (
        <div className="card-elevated mb-8 p-6">
          <h2 className="display-h3 mb-4">{t("add.title")}</h2>
          <form onSubmit={onAdd} className="grid grid-cols-1 gap-4 md:grid-cols-4">
            <div>
              <label className="label" htmlFor="provider">{t("add.provider")}</label>
              <select
                id="provider"
                value={provider}
                onChange={(e) => setProvider(e.target.value)}
                className="input"
              >
                {endpoints.length === 0 ? (
                  PROVIDERS.map((p) => (
                    <option key={p} value={p}>
                      {p}
                    </option>
                  ))
                ) : (
                  <>
                    <optgroup label={t("add.builtIn")}>
                      {PROVIDERS.map((p) => (
                        <option key={p} value={p}>
                          {p}
                        </option>
                      ))}
                    </optgroup>
                    <optgroup label="[llm.endpoints]">
                      {endpoints.map((e) => (
                        <option key={e.name} value={e.name}>
                          {t("add.endpoint", { name: e.name, api: e.api })}
                        </option>
                      ))}
                    </optgroup>
                  </>
                )}
              </select>
            </div>
            <div className="md:col-span-3">
              <label className="label" htmlFor="model-name">{t("add.name")}</label>
              <input
                id="model-name"
                required
                spellCheck={false}
                placeholder={
                  provider === "openrouter"
                    ? "deepseek/deepseek-v4.1-flash-1017"
                    : endpointOf(view, provider)
                      ? t("add.endpointPlaceholder")
                      : "claude-sonnet-4-6"
                }
                value={name}
                onChange={(e) => setName(e.target.value)}
                className="input font-mono"
              />
            </div>
            <div className="md:col-span-2">
              <label className="label" htmlFor="model-label">{t("add.label")}</label>
              <input
                id="model-label"
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                className="input"
              />
            </div>
            <div>
              <label className="label" htmlFor="max-output">{t("add.maxOutput")}</label>
              <input
                id="max-output"
                type="number"
                min={1}
                step={1}
                placeholder={t("add.maxOutputPlaceholder")}
                value={maxOutput}
                onChange={(e) => setMaxOutput(e.target.value)}
                className="input tabular"
              />
            </div>
            <div title={t("add.imagesTitle")}>
              <label className="label" htmlFor="model-vision">{t("add.images")}</label>
              <select
                id="model-vision"
                className="input"
                value={vision}
                onChange={(e) => setVision(e.target.value as "" | "yes" | "no")}
              >
                <option value="">{t("add.imagesTried")}</option>
                <option value="yes">{t("add.imagesShown")}</option>
                <option value="no">{t("add.imagesNever")}</option>
              </select>
            </div>
            {sendsVideo && (
              <div title={t("add.videosTitle")}>
                <label className="label" htmlFor="model-video">{t("add.videos")}</label>
                <select
                  id="model-video"
                  className="input"
                  value={video}
                  onChange={(e) => setVideo(e.target.value as "" | "yes" | "no")}
                >
                  <option value="">{t("add.videosListed")}</option>
                  <option value="yes">{t("add.videosSent")}</option>
                  <option value="no">{t("add.videosNever")}</option>
                </select>
              </div>
            )}
            <div className="flex flex-wrap items-center justify-between gap-3 md:col-span-4">
              <label className="flex items-center gap-2 text-sm" style={{ color: "var(--color-label)" }}>
                <input
                  type="checkbox"
                  checked={makeDefault}
                  onChange={(e) => setMakeDefault(e.target.checked)}
                />
                {t("add.makeDefault")}
              </label>
              <button type="submit" className="btn-primary" disabled={busy || !name.trim()}>
                {busy ? t("add.saving") : t("add.submit")}
              </button>
            </div>
          </form>
        </div>
      )}

      <h2 className="display-h2 mb-4">{t("listed", { count: String(view?.models.length ?? "…") })}</h2>

      {view === null && !error && (
        <SkeletonList />
      )}

      {view?.models.length === 0 && (
        <div className="card px-5 py-10 text-center" style={{ color: "var(--color-body)" }}>
          {t("empty")}
        </div>
      )}

      <ul className="grid gap-3">
        {view?.models.map((m, i) => (
          <li key={m.id} className="card flex flex-wrap items-center justify-between gap-3 px-5 py-4">
            <div className="min-w-[14rem] flex-1">
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <span className="display-h3 wrap-anywhere">{modelName(m.id, m.label)}</span>
                {view.effective_default === m.id && (
                  <span className="pill pill-running">{t("item.default")}</span>
                )}
                {m.max_output_tokens && (
                  <span className="pill pill-stopped tabular">
                    {t("item.maxOutput", { count: m.max_output_tokens })}
                  </span>
                )}
                {m.vision === true && <span className="pill pill-stopped">{t("item.seesImages")}</span>}
                {m.vision === false && <span className="pill pill-stopped">{t("item.noImages")}</span>}
                {m.video === true && <span className="pill pill-stopped">{t("item.watchesVideo")}</span>}
                {m.video === false && <span className="pill pill-stopped">{t("item.noVideo")}</span>}
                {m.thinking && (
                  <span className="pill pill-stopped">
                    {t("item.thinks", {
                      choices: thinkingChoices(m.thinking)
                        .map((c) => choiceName(c, t))
                        .join(" / "),
                    })}
                  </span>
                )}
                {m.price && (
                  <span
                    className="pill pill-stopped tabular"
                    title={t("item.priceTitle", {
                      read: perMillion(m.price.cache_read ?? m.price.input, format),
                      write: perMillion(m.price.cache_write ?? m.price.input, format),
                    })}
                  >
                    {t("item.price", {
                      input: perMillion(m.price.input, format),
                      output: perMillion(m.price.output, format),
                    })}
                  </span>
                )}
              </div>
              <p className="mt-1 font-mono text-xs wrap-anywhere" style={{ color: "var(--color-body)" }}>
                {m.id}
              </p>
              <ThinkingEditor
                entry={m}
                api={endpointOf(view, m.id.split(":")[0])?.api ?? m.id.split(":")[0]}
                editable={editable && !busy}
                onSave={(thinking) =>
                  save(
                    view.default_model,
                    view.models.map((x) => (x.id === m.id ? { ...x, thinking } : x)),
                  )
                }
              />
              <PriceEditor
                entry={m}
                editable={editable}
                busy={busy}
                onSave={(price) =>
                  save(
                    view.default_model,
                    view.models.map((x) => (x.id === m.id ? { ...x, price } : x)),
                  )
                }
              />
            </div>
            {editable && (
              <div className="flex items-center gap-1 self-start">
                {view.effective_default !== m.id && (
                  <button
                    type="button"
                    className="tool-button text-sm"
                    disabled={busy}
                    onClick={() => save(m.id, view.models)}
                  >
                    {t("item.makeDefault")}
                  </button>
                )}
                <MoreMenu label={t("item.moreFor", { id: m.id })}>
                  <button
                    type="button"
                    className="menu-item"
                    disabled={busy || i === 0}
                    onClick={() => move(i, -1)}
                  >
                    {t("item.moveUp")}
                  </button>
                  <button
                    type="button"
                    className="menu-item"
                    disabled={busy || i === view.models.length - 1}
                    onClick={() => move(i, 1)}
                  >
                    {t("item.moveDown")}
                  </button>
                  <button
                    type="button"
                    className="menu-item"
                    style={{ color: "var(--color-danger)" }}
                    disabled={busy}
                    onClick={() => remove(m.id)}
                  >
                    {t("item.remove")}
                  </button>
                </MoreMenu>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

/**
 * Actions used now and then, behind a button: a menu that closes on a
 * choice, on Escape, or on a click elsewhere.
 */
function MoreMenu({ label, children }: { label: string; children: React.ReactNode }) {
  const t = useTranslations("models");
  const menu = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    const close = (e: Event) => {
      const el = menu.current;
      if (!el?.open) return;
      if (e instanceof KeyboardEvent) {
        if (e.key !== "Escape") return;
        el.open = false;
        el.querySelector("summary")?.focus();
      } else if (!el.contains(e.target as Node)) {
        el.open = false;
      }
    };
    document.addEventListener("click", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("click", close);
      document.removeEventListener("keydown", close);
    };
  }, []);
  return (
    <details ref={menu} className="relative">
      <summary className="tool-button list-none [&::-webkit-details-marker]:hidden" aria-label={label} title={t("item.more")}>
        <MoreHorizontal size={18} aria-hidden="true" />
      </summary>
      <div
        className="menu enter absolute right-0 z-20 mt-1 flex min-w-40 flex-col py-1"
        onClick={(e) => {
          if ((e.target as HTMLElement).closest("button")) {
            menu.current?.removeAttribute("open");
            menu.current?.querySelector("summary")?.focus();
          }
        }}
      >
        {children}
      </div>
    </details>
  );
}

/**
 * How a model thinks, as its admin sets it: the style its provider takes
 * (on/off, levels, or token budgets), the choices, the default; and a
 * check that sends it a very short request with it.
 */
function ThinkingEditor({
  entry,
  api: speaks,
  editable,
  onSave,
}: {
  entry: ModelEntry;
  /** The built-in provider whose API the model's provider speaks. */
  api: string;
  editable: boolean;
  onSave: (thinking: ThinkingSpec | undefined) => Promise<boolean>;
}) {
  const t = useTranslations("models");
  const spec = entry.thinking;
  const [open, setOpen] = useState(false);
  const [style, setStyle] = useState<"none" | ThinkingSpec["style"]>(spec?.style ?? "none");
  const [list, setList] = useState(
    spec?.style === "budget" ? (spec.budgets ?? []).join(", ") : (spec?.levels ?? []).join(", "),
  );
  const [defaultChoice, setDefaultChoice] = useState(spec?.default ?? "");
  const [mandatory, setMandatory] = useState(spec?.mandatory ?? false);
  const [check, setCheck] = useState<ModelCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function draft(): ThinkingSpec | undefined {
    if (style === "none") return undefined;
    const items = list.split(/[\s,]+/).filter(Boolean);
    const out: ThinkingSpec = { style };
    if (style === "effort") out.levels = items;
    if (style === "budget") out.budgets = items.map(Number);
    if (defaultChoice) out.default = defaultChoice;
    if (mandatory) out.mandatory = true;
    return out;
  }

  async function runCheck() {
    setChecking(true);
    setError(null);
    setCheck(null);
    try {
      setCheck(await api.models.check({ ...entry, thinking: draft() }));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setChecking(false);
    }
  }

  const muted = { color: "var(--color-body)" };
  if (!open) {
    return (
      <button type="button" className="mt-2 mr-3 text-xs underline" style={muted} onClick={() => setOpen(true)}>
        {spec ? t("thinking.settings") : t("thinking.setUp")}
      </button>
    );
  }
  const current = draft();
  return (
    <div className="mt-3 grid gap-2 text-sm" style={muted}>
      <label className="flex flex-wrap items-center gap-2">
        {t("thinking.label")}
        <select
          className="input"
          value={style}
          disabled={!editable}
          onChange={(e) => setStyle(e.target.value as typeof style)}
          aria-label={t("thinking.aria", { id: entry.id })}
        >
          <option value="none">{t("thinking.none")}</option>
          {/* `claude` takes an effort only. */}
          {speaks !== "claude-cli" && <option value="toggle">{t("thinking.toggle")}</option>}
          <option value="effort">{t("thinking.effort")}</option>
          {speaks !== "openai" && speaks !== "claude-cli" && (
            <option value="budget">{t("thinking.budget")}</option>
          )}
        </select>
      </label>
      {speaks === "claude-cli" && <p className="text-xs">{t("thinking.claudeCli")}</p>}
      {(style === "effort" || style === "budget") && (
        <label className="flex flex-wrap items-center gap-2">
          {style === "effort" ? t("thinking.levels") : t("thinking.budgets")}
          <input
            className="input"
            value={list}
            disabled={!editable}
            placeholder={style === "effort" ? "low, medium, high" : "1024, 4096, 16384"}
            onChange={(e) => setList(e.target.value)}
          />
        </label>
      )}
      {current && (
        <label className="flex flex-wrap items-center gap-2">
          {t("thinking.defaultChoice")}
          <select
            className="input"
            value={defaultChoice}
            disabled={!editable}
            onChange={(e) => setDefaultChoice(e.target.value)}
          >
            <option value="">{mandatory ? t("thinking.first") : t("thinking.off")}</option>
            {thinkingChoices(current)
              .filter((c) => c !== "off")
              .map((c) => (
                <option key={c} value={c}>
                  {choiceName(c, t)}
                </option>
              ))}
          </select>
        </label>
      )}
      {current && (
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={mandatory} disabled={!editable} onChange={(e) => setMandatory(e.target.checked)} />
          {t("thinking.mandatory")}
        </label>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className="btn-ghost"
          disabled={!editable}
          onClick={() => void onSave(current).then((ok) => ok && setOpen(false))}
        >
          {t("thinking.save")}
        </button>
        <button type="button" className="btn-ghost" disabled={checking} onClick={() => void runCheck()}>
          {checking ? t("thinking.checking") : t("thinking.check")}
        </button>
        <button type="button" className="text-xs underline" onClick={() => setOpen(false)}>
          {t("thinking.close")}
        </button>
      </div>
      {error && <p role="alert" style={{ color: "var(--color-danger)" }}>{error}</p>}
      {check && (
        <p role="status" className="text-xs">
          {check.outcome === "reasoning" &&
            t("thinking.reasoning", { reasoning: check.reasoning ?? "", reply: check.reply ?? "" })}
          {check.outcome === "no_reasoning" &&
            t(speaks === "claude-cli" ? "thinking.claudeCliAnswered" : "thinking.noReasoning", {
              reply: check.reply ?? "",
            })}
          {check.outcome === "error" && t("thinking.refused", { error: check.error ?? "" })}
        </p>
      )}
    </div>
  );
}

/**
 * What a model's tokens cost, in US dollars per million (issue #282): input
 * and output, and its prompt cache's reads and writes, which cost what
 * input does when left blank. All blank, it has no price.
 */
function PriceEditor({
  entry,
  editable,
  busy,
  onSave,
}: {
  entry: ModelEntry;
  /** Whether the list may be changed here (not with trust_header). */
  editable: boolean;
  busy: boolean;
  onSave: (price: Price | undefined) => Promise<boolean>;
}) {
  const t = useTranslations("models");
  const price = entry.price;
  const shown = (n: number | undefined) => (n === undefined ? "" : String(n));
  const [open, setOpen] = useState(false);
  const [input, setInput] = useState("");
  const [output, setOutput] = useState("");
  const [cacheRead, setCacheRead] = useState("");
  const [cacheWrite, setCacheWrite] = useState("");
  const [error, setError] = useState<string | null>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const firstField = useRef<HTMLInputElement>(null);
  // Where focus goes once React has rendered: back to the link on close,
  // back to the first field after a save that failed.
  const focusToggle = useRef(false);
  const focusFirst = useRef(false);

  useEffect(() => {
    if (!open && focusToggle.current) {
      focusToggle.current = false;
      toggle.current?.focus();
    }
  }, [open]);

  useEffect(() => {
    if (open && !busy && focusFirst.current) {
      focusFirst.current = false;
      firstField.current?.focus();
    }
  }, [open, busy]);

  function draft(): Price | undefined | string {
    const fields = [input, output, cacheRead, cacheWrite].map((f) => f.trim());
    if (fields.every((f) => f === "")) return undefined;
    if (fields[0] === "" || fields[1] === "") return t("price.bothNeeded");
    const numbers = fields.map((f) => (f === "" ? undefined : parsePrice(f)));
    if (numbers.some((n) => n === null)) {
      return t("price.notNumber");
    }
    const [i, o, r, w] = numbers as Array<number | undefined>;
    const out: Price = { input: i as number, output: o as number };
    if (r !== undefined) out.cache_read = r;
    if (w !== undefined) out.cache_write = w;
    return out;
  }

  function reset() {
    setInput(shown(price?.input));
    setOutput(shown(price?.output));
    setCacheRead(shown(price?.cache_read));
    setCacheWrite(shown(price?.cache_write));
    setError(null);
  }

  function close() {
    focusToggle.current = true;
    setOpen(false);
  }

  async function submit(next: Price | undefined | string) {
    if (typeof next === "string") {
      setError(next);
      return;
    }
    setError(null);
    if (await onSave(next)) {
      close();
    } else {
      setError(t("price.notSaved"));
      focusFirst.current = true;
    }
  }

  const muted = { color: "var(--color-body)" };
  // Where only config.toml may change it, a model without one has nothing to show.
  if (!editable && !price) return null;
  if (!open) {
    return (
      <button
        ref={toggle}
        type="button"
        className="mt-2 text-xs underline"
        style={muted}
        aria-label={price ? t("price.priceOf", { id: entry.id }) : t("price.setPriceOf", { id: entry.id })}
        onClick={() => {
          reset();
          setOpen(true);
        }}
      >
        {price ? t("price.price") : t("price.setPrice")}
      </button>
    );
  }
  const field = (label: string, value: string, set: (v: string) => void, placeholder: string, first = false) => (
    <label className="flex flex-wrap items-center gap-2">
      <span className="w-28">{label}</span>
      <input
        ref={first ? firstField : undefined}
        className="input tabular"
        style={{ maxWidth: 140 }}
        inputMode="decimal"
        value={value}
        placeholder={placeholder}
        disabled={!editable || busy}
        autoFocus={first && editable}
        onChange={(e) => set(e.target.value)}
        aria-label={t("price.fieldAria", { field: label, id: entry.id })}
      />
    </label>
  );
  return (
    <form
      className="mt-3 grid gap-2 text-sm"
      style={muted}
      aria-label={t("price.priceOf", { id: entry.id })}
      onSubmit={(e) => {
        e.preventDefault();
        if (editable && !busy) void submit(draft());
      }}
    >
      <p className="text-xs">{t("price.unit")}</p>
      {field(t("price.input"), input, setInput, "3", true)}
      {field(t("price.output"), output, setOutput, "15")}
      {field(t("price.cacheRead"), cacheRead, setCacheRead, t("price.asInput"))}
      {field(t("price.cacheWrite"), cacheWrite, setCacheWrite, t("price.asInput"))}
      <div className="flex flex-wrap items-center gap-2">
        {editable && (
          <button type="submit" className="btn-ghost" disabled={busy}>
            {t("price.save")}
          </button>
        )}
        {editable && price && (
          <button type="button" className="btn-ghost" disabled={busy} onClick={() => void submit(undefined)}>
            {t("price.clear")}
          </button>
        )}
        {editable && (
          <button type="button" className="text-xs underline" onClick={reset}>
            {t("price.reset")}
          </button>
        )}
        <button type="button" className="text-xs underline" autoFocus={!editable} onClick={close}>
          {t("price.close")}
        </button>
      </div>
      {error && <p role="alert" style={{ color: "var(--color-danger)" }}>{error}</p>}
    </form>
  );
}
