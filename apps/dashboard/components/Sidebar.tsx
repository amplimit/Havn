"use client";

/**
 * Persistent sidebar — agent list (DESIGN.md sidebar pattern §10.2).
 *
 * Polls `/agents` every 5 s so status pills (`running` / `connected`) reflect
 * lifecycle changes without a full reload. WebSocket-based push lands when
 * we ship `/ws/status` (spec §8.3) — for Phase 1 polling is acceptable.
 */

import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  BarChart3,
  BookOpen,
  Bot,
  Boxes,
  CircleUser,
  Contact,
  Image as ImageIcon,
  Inbox,
  ListChecks,
  KeyRound,
  LogOut,
  Menu,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  SlidersHorizontal,
  TriangleAlert,
  Users,
  X,
  type LucideIcon,
} from "lucide-react";
import { useTranslations } from "use-intl";
import { OpenToAll } from "@/components/OpenToAll";
import { ApiError, api, type AgentView, type MeView, type TeamView } from "@/lib/api";
import { isOutside } from "@/lib/login";
import { useLanguage } from "@/lib/i18n";
import { browserLanguage } from "@/lib/language";
import { LANGUAGES, type Language } from "@/messages";

const POLL_MS = 5000;
const DASHBOARD_VERSION = process.env.NEXT_PUBLIC_DASHBOARD_VERSION ?? "unknown";
const SOURCE_URL = process.env.NEXT_PUBLIC_SOURCE_URL;

const COUNT_STYLE = { backgroundColor: "var(--color-stripe-purple)", color: "#fff", border: "none" };
const ACTIVE_BG = "rgba(83, 58, 253, 0.07)";
/** Where the browser keeps whether the sidebar is narrowed to its icons. */
const NARROW_KEY = "havn.sidebar.narrow";
// Without storage, the choice lasts while the page is open.
let narrowHere = false;
const narrowListeners = new Set<() => void>();

function narrowStored(): boolean {
  try {
    const value = localStorage.getItem(NARROW_KEY);
    return value === null ? narrowHere : value === "1";
  } catch {
    return narrowHere;
  }
}

function storeNarrow(value: boolean) {
  narrowHere = value;
  try {
    localStorage.setItem(NARROW_KEY, value ? "1" : "0");
  } catch {
    // Kept for this page only.
  }
  for (const listener of narrowListeners) listener();
}

function onNarrow(listener: () => void): () => void {
  narrowListeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    narrowListeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}
// Read by the version line, which says it in the dashboard's language.
const NO_VERSION = "";

/** Each language by its own name, as one who reads it looks for it. */
const LANGUAGE_NAMES: Record<Language, string> = { en: "English", zh: "中文" };

/** The link past the navigation to the page, first for the keyboard. */
export function SkipLink() {
  const t = useTranslations("common");
  return (
    <a href="#main" className="skip-link">
      {t("skipToContent")}
    </a>
  );
}

/** Beside every page but those of someone who did not sign in yet. */
export function Sidebar() {
  return isOutside(usePathname()) ? null : <Bar />;
}

function Bar() {
  const t = useTranslations("sidebar");
  const pathname = usePathname();
  const current = useSearchParams().get("id");
  const onAgent = pathname === "/agent" || pathname?.startsWith("/agent/");
  const onTeam = pathname === "/team" || pathname?.startsWith("/team/");
  const [agents, setAgents] = useState<AgentView[] | null>(null);
  const [teams, setTeams] = useState<TeamView[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [gatewayVersion, setGatewayVersion] = useState<string | null>(null);
  const [newerRelease, setNewerRelease] = useState<string | null>(null);
  const [me, setMe] = useState<MeView | null>(null);
  // Answers to other people that wait for the reader (issue #463).
  const [waiting, setWaiting] = useState(0);
  // Tasks for the reader, while the gateway has them on (issue #465).
  const [tasks, setTasks] = useState<{ enabled: boolean; waiting: number }>({ enabled: false, waiting: 0 });
  // Below the md breakpoint the sidebar is a drawer behind a menu button.
  const [open, setOpen] = useState(false);
  // From md up it can be narrowed to its icons, as this browser remembers.
  const narrow = useSyncExternalStore(onNarrow, narrowStored, () => false);
  // Set after the first frame: a sidebar loaded narrow does not shrink on screen.
  const [moving, setMoving] = useState(false);
  useEffect(() => {
    const frame = requestAnimationFrame(() => setMoving(true));
    return () => cancelAnimationFrame(frame);
  }, []);
  const toggleNarrow = () => storeNarrow(!narrow);
  // Classes that apply from md up while narrowed.
  const wideOnly = narrow ? "md:sr-only" : "";
  const centred = narrow ? "md:justify-center md:px-0" : "";
  const menuButton = useRef<HTMLButtonElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const wasOpen = useRef(false);

  useEffect(() => {
    if (open) {
      const behind = [document.getElementById("main"), document.querySelector(".skip-link")];
      for (const el of behind) if (el instanceof HTMLElement) el.inert = true;
      const html = document.documentElement;
      const overflow = html.style.overflow;
      html.style.overflow = "hidden";
      closeButton.current?.focus();
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") setOpen(false);
      };
      document.addEventListener("keydown", onKey);
      // At md and up the drawer is the regular sidebar; a window widened
      // (or a tablet rotated) while it is open must not stay modal.
      const wide = window.matchMedia("(min-width: 48rem)");
      const onWide = (e: MediaQueryListEvent) => {
        if (e.matches) setOpen(false);
      };
      wide.addEventListener("change", onWide);
      return () => {
        wide.removeEventListener("change", onWide);
        document.removeEventListener("keydown", onKey);
        for (const el of behind) if (el instanceof HTMLElement) el.inert = false;
        html.style.overflow = overflow;
      };
    }
    if (wasOpen.current) menuButton.current?.focus();
  }, [open]);
  useEffect(() => {
    wasOpen.current = open;
  }, [open]);

  useEffect(() => {
    let cancelled = false;
    async function tick() {
      try {
        const [a, t, m] = await Promise.all([api.agents.list(), api.teams.list(), api.me()]);
        if (!cancelled) {
          setAgents(a);
          setTeams(t);
          setMe(m);
          setError(null);
        }
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      }
      try {
        const requests = await api.requests.waiting();
        if (!cancelled) setWaiting(requests.waiting);
      } catch {
        // A gateway from before requests has none.
      }
      try {
        const next = await api.tasks.waiting();
        if (!cancelled) setTasks(next);
      } catch {
        // A gateway from before tasks has none.
      }
      // Polled with the rest, so a gateway restarted on another release
      // shows up without a reload.
      try {
        const info = await api.authInfo();
        if (!cancelled) {
          setGatewayVersion(info.version ?? NO_VERSION);
          setNewerRelease(info.newer_release ?? null);
        }
      } catch (e) {
        // Gateways before /auth/info answer 404.
        if (!cancelled && e instanceof ApiError && e.status === 404) {
          setGatewayVersion(NO_VERSION);
        }
      }
    }
    tick();
    const id = setInterval(tick, POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, []);

  return (
    <>
      <header
        inert={open}
        className="sticky top-0 z-30 flex h-15 items-center justify-between border-b px-4 md:hidden"
        style={{
          borderColor: "var(--color-border-default)",
          backgroundColor: "var(--color-surface)",
        }}
      >
        {/* eslint-disable-next-line no-restricted-syntax -- the product's name */}
        <Link href="/" style={LOGO_STYLE}>
          havn
        </Link>
        <button
          ref={menuButton}
          type="button"
          onClick={() => setOpen(true)}
          aria-label={t("openNavigation")}
          aria-expanded={open}
          aria-controls="sidebar"
          className="-mr-2 flex h-11 w-11 items-center justify-center rounded"
          style={{ color: "var(--color-deep-navy)" }}
        >
          <Menu size={22} aria-hidden="true" />
        </button>
      </header>
      {open && (
        <div
          className="fixed inset-0 z-40 md:hidden"
          style={{ backgroundColor: "rgba(6, 27, 49, 0.35)" }}
          onClick={() => setOpen(false)}
          aria-hidden="true"
        />
      )}
      <aside
        id="sidebar"
        aria-label={t("navigation")}
        role={open ? "dialog" : undefined}
        aria-modal={open ? true : undefined}
        className={`fixed inset-y-0 left-0 z-50 flex w-72 max-w-[85vw] flex-col overflow-y-auto overflow-x-hidden overscroll-contain border-r transition-[translate] duration-200 md:sticky md:top-0 md:z-auto md:h-screen md:max-w-none md:shrink-0 md:translate-x-0 ${moving ? "md:transition-[width]" : ""} ${
          narrow ? "md:w-16" : "md:w-64"
        } ${
          open
            ? "translate-x-0"
            : "max-md:invisible max-md:-translate-x-full max-md:transition-[translate,visibility]"
        }`}
        style={{
          borderColor: "var(--color-border-default)",
          backgroundColor: "var(--color-surface)",
        }}
        onClick={(e) => {
          // Following a link closes the drawer.
          if ((e.target as HTMLElement).closest("a")) setOpen(false);
        }}
      >
      <div className={`flex items-center justify-between ${narrow ? "md:justify-center" : ""}`}>
        {/* eslint-disable-next-line no-restricted-syntax -- the product's name */}
        <Link href="/" className={`px-5 py-5 ${narrow ? "md:hidden" : ""}`} style={LOGO_STYLE}>
          havn
        </Link>
        <button
          type="button"
          onClick={toggleNarrow}
          aria-label={narrow ? t("widen") : t("narrow")}
          title={narrow ? t("widen") : t("narrow")}
          aria-expanded={!narrow}
          aria-controls="sidebar"
          className={`tool-button hidden md:inline-flex ${narrow ? "my-4" : "mr-2"}`}
        >
          {narrow ? (
            <PanelLeftOpen size={18} aria-hidden="true" />
          ) : (
            <PanelLeftClose size={18} aria-hidden="true" />
          )}
        </button>
        <button
          ref={closeButton}
          type="button"
          onClick={() => setOpen(false)}
          aria-label={t("closeNavigation")}
          className="mr-2 flex h-11 w-11 items-center justify-center rounded md:hidden"
          style={{ color: "var(--color-deep-navy)" }}
        >
          <X size={20} aria-hidden="true" />
        </button>
      </div>

      <div className={narrow ? "px-3 md:px-2" : "px-3"}>
        <SectionTitle className={wideOnly}>{t("agents")}</SectionTitle>
        <nav aria-label={t("agents")} className="flex flex-col gap-0.5">
          {agents === null && !error && (
            <div className="px-2 py-2 text-sm" style={{ color: "var(--color-body)" }}>
              {t("loading")}
            </div>
          )}
          {error && (
            <div role="alert" className="px-2 py-2 text-sm" style={{ color: "var(--color-ruby)" }}>
              {error}
            </div>
          )}
          {agents?.length === 0 && (
            <div className="px-2 py-2 text-sm" style={{ color: "var(--color-body)" }}>
              {t("noAgents")}
            </div>
          )}
          {agents?.map((a) => {
            const href = `/agent?id=${a.id}`;
            const active = onAgent && current === a.id;
            return (
              <Link
                key={a.id}
                href={href}
                title={narrow ? t("agentTitle", { name: a.name, status: t(`status.${pill(a.status, a.connected)}`) }) : undefined}
                aria-current={active && pathname === "/agent" ? "page" : active ? "true" : undefined}
                className={`flex items-center justify-between gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-[rgba(83,58,253,0.05)] ${centred}`}
                style={{
                  backgroundColor: active ? ACTIVE_BG : undefined,
                  color: active ? "var(--color-stripe-purple)" : "var(--color-deep-navy)",
                  borderRadius: "var(--radius-tight)",
                }}
              >
                {narrow && <Initial name={a.name} live={a.status === "running" && a.connected} />}
                <span className={`truncate ${wideOnly}`}>{a.name}</span>
                <span className={`${pillClass(a.status, a.connected)} ${narrow ? "md:hidden" : ""}`}>
                  {t(`status.${pill(a.status, a.connected)}`)}
                </span>
              </Link>
            );
          })}
        </nav>

        <div className={narrow ? "mt-3 px-1 md:px-0" : "mt-3 px-1"}>
          <Link
            href="/agents/new"
            title={narrow ? t("newAgent") : undefined}
            className={`btn-ghost flex w-full items-center justify-center gap-1.5 text-sm ${narrow ? "md:px-0" : ""}`}
          >
            <Plus size={16} className="shrink-0" aria-hidden="true" />
            <span className={wideOnly}>{t("newAgent")}</span>
          </Link>
        </div>
      </div>

      {teams.length > 0 && (
        <div className={narrow ? "mt-3 px-3 md:px-2" : "mt-3 px-3"}>
          <SectionTitle className={wideOnly}>{t("teams")}</SectionTitle>
          <nav aria-label={t("teams")} className="flex flex-col gap-0.5">
            {teams.map((team) => {
              const href = `/team?id=${team.id}`;
              const active = onTeam && current === team.id;
              return (
                <Link
                  key={team.id}
                  href={href}
                  title={narrow ? team.name : undefined}
                  aria-current={active && pathname === "/team" ? "page" : active ? "true" : undefined}
                  className={`flex items-center justify-between gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-[rgba(83,58,253,0.05)] ${centred}`}
                  style={{
                    backgroundColor: active ? ACTIVE_BG : undefined,
                    color: active ? "var(--color-stripe-purple)" : "var(--color-deep-navy)",
                    borderRadius: "var(--radius-tight)",
                  }}
                >
                  {narrow && <Initial name={team.name} />}
                  <span className={`truncate ${wideOnly}`}>{team.name}</span>
                  {team.is_admin && (
                    <span
                      className={`pill ${narrow ? "md:hidden" : ""}`}
                      title={t("teamAdminTitle")}
                      style={{
                        background: "rgba(83, 58, 253, 0.1)",
                        color: "var(--color-purple)",
                      }}
                    >
                      {t("teamAdmin")}
                    </span>
                  )}
                </Link>
              );
            })}
          </nav>
        </div>
      )}

      <div className={`mt-auto flex flex-col gap-0.5 pb-4 ${narrow ? "px-3 md:px-2" : "px-3"}`}>
        <SectionTitle className={wideOnly}>{t("manage")}</SectionTitle>
        <nav aria-label={t("manage")} className="flex flex-col gap-0.5">
          <SidebarLink href="/" pathname={pathname} icon={Bot} label={t("allAgents")} narrow={narrow} />
          <SidebarLink
            href="/requests"
            pathname={pathname}
            icon={Inbox}
            label={t("requests")}
            count={waiting}
            about={waiting > 0 ? t("requestsWaiting", { count: waiting }) : undefined}
            narrow={narrow}
          />
          {tasks.enabled && (
            <SidebarLink
              href="/tasks"
              pathname={pathname}
              icon={ListChecks}
              label={t("tasks")}
              count={tasks.waiting}
              about={tasks.waiting > 0 ? t("tasksWaiting", { count: tasks.waiting }) : undefined}
              narrow={narrow}
            />
          )}
          <SidebarLink href="/models" pathname={pathname} icon={Boxes} label={t("models")} narrow={narrow} />
          <SidebarLink href="/media" pathname={pathname} icon={ImageIcon} label={t("media")} narrow={narrow} />
          <SidebarLink href="/skills" pathname={pathname} icon={BookOpen} label={t("skills")} narrow={narrow} />
          <SidebarLink href="/credentials" pathname={pathname} icon={KeyRound} label={t("credentials")} narrow={narrow} />
          <SidebarLink href="/usage" pathname={pathname} icon={BarChart3} label={t("usage")} narrow={narrow} />
          <SidebarLink href="/teams" pathname={pathname} icon={Users} label={t("teamsLink")} narrow={narrow} />
          {me?.signed_in && me.operator && (
            <SidebarLink href="/people" pathname={pathname} icon={Contact} label={t("people")} narrow={narrow} />
          )}
          <SidebarLink href="/settings" pathname={pathname} icon={SlidersHorizontal} label={t("settings")} narrow={narrow} />
          {me?.signed_in && (
            <>
              <SidebarLink
                href="/account"
                pathname={pathname}
                icon={CircleUser}
                label={me.display_name}
                about={t("account")}
                narrow={narrow}
              />
              <SignOut narrow={narrow} />
            </>
          )}
        </nav>
        <div className={narrow ? "md:hidden" : ""}>
          {me?.open_to_all && <OpenToAll />}
          <LanguageSelect />
          <VersionLine gateway={gatewayVersion} newer={newerRelease} />
        </div>
      </div>
      </aside>
    </>
  );
}

/**
 * The page beside the sidebar: shown again with a short fade when the page
 * changes, while the sidebar stays as it is.
 */
export function PageContent({ children }: { children: React.ReactNode }) {
  const pathname = usePathname();
  return (
    <div key={pathname} className="page-enter">
      {children}
    </div>
  );
}

const LOGO_STYLE: React.CSSProperties = {
  color: "var(--color-deep-navy)",
  fontWeight: 600,
  fontSize: 22,
  letterSpacing: "-0.4px",
  lineHeight: 1,
};

/** An agent or team in the narrowed sidebar: its first letter, with a dot while it runs. */
function Initial({ name, live }: { name: string; live?: boolean }) {
  return (
    <span
      aria-hidden="true"
      className="relative hidden h-8 w-8 shrink-0 items-center justify-center rounded text-sm font-semibold md:flex"
      style={{ backgroundColor: "var(--color-surface-muted)", border: "1px solid var(--color-border-default)" }}
    >
      {name.trim().charAt(0).toUpperCase() || "?"}
      {live && (
        <span
          className="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full"
          style={{ backgroundColor: "var(--color-success)", border: "2px solid var(--color-surface)" }}
        />
      )}
    </span>
  );
}

function SignOut({ narrow }: { narrow: boolean }) {
  const t = useTranslations("sidebar");
  async function signOut() {
    // Signed out elsewhere already: the same to whoever asks.
    await api.login.signOut().catch(() => {});
    location.replace("/login");
  }
  return (
    <button
      type="button"
      onClick={() => void signOut()}
      title={narrow ? t("signOut") : undefined}
      className={`flex items-center gap-2 rounded px-2 py-1.5 text-left text-sm transition-colors hover:bg-[rgba(83,58,253,0.05)] ${narrow ? "md:justify-center md:py-2" : ""}`}
      style={{ color: "var(--color-deep-navy)", borderRadius: "var(--radius-tight)" }}
    >
      <LogOut size={16} className="shrink-0" aria-hidden="true" />
      <span className={narrow ? "md:sr-only" : ""}>{t("signOut")}</span>
    </button>
  );
}

function SectionTitle({ children, className = "" }: { children: React.ReactNode; className?: string }) {
  return (
    <div
      className={`mb-1 px-2 py-1 text-xs font-medium uppercase tracking-wider ${className}`}
      style={{ color: "var(--color-body)" }}
    >
      {children}
    </div>
  );
}

function SidebarLink({
  href,
  pathname,
  icon: Icon,
  label,
  about,
  count = 0,
  narrow,
}: {
  href: string;
  pathname: string | null;
  icon: LucideIcon;
  label: string;
  /** What it leads to, when the label does not say. */
  about?: string;
  /** How much there waits for the reader. */
  count?: number;
  /** Narrowed to its icon from md up. */
  narrow: boolean;
}) {
  const active = pathname === href;
  return (
    <Link
      href={href}
      title={about ?? (narrow ? label : undefined)}
      aria-label={about && `${label}, ${about}`}
      aria-current={active ? "page" : undefined}
      className={`flex items-center gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-[rgba(83,58,253,0.05)] ${narrow ? "md:justify-center md:py-2" : ""}`}
      style={{
        backgroundColor: active ? ACTIVE_BG : undefined,
        color: active ? "var(--color-stripe-purple)" : "var(--color-deep-navy)",
        borderRadius: "var(--radius-tight)",
      }}
    >
      <Icon size={16} className="shrink-0" aria-hidden="true" />
      <span className={narrow ? "md:sr-only" : ""}>{label}</span>
      {count > 0 && (
        <span className={`pill ml-auto text-xs ${narrow ? "md:hidden" : ""}`} style={COUNT_STYLE} aria-hidden="true">
          {count}
        </span>
      )}
    </Link>
  );
}

/** The language the user reads the dashboard in, or their browser's. */
function LanguageSelect() {
  const t = useTranslations("sidebar");
  const { language, chosen, choose } = useLanguage();
  return (
    <label className="mt-3 flex items-center gap-2 px-2 text-xs" style={{ color: "var(--color-body)" }}>
      <span className="shrink-0 whitespace-nowrap">{t("language")}</span>
      <select
        className="input min-w-0 py-0.5 text-xs"
        value={chosen ? language : ""}
        onChange={(e) => choose(e.target.value === "" ? null : (e.target.value as Language))}
      >
        <option value="">{t("languageBrowser", { name: LANGUAGE_NAMES[browserLanguage()] })}</option>
        {LANGUAGES.map((l) => (
          <option key={l} value={l} lang={l}>
            {LANGUAGE_NAMES[l]}
          </option>
        ))}
      </select>
    </label>
  );
}

// The gateway serves the dashboard of its own release, so a difference
// means a page loaded before an upgrade (or a dashboard run from source).
function VersionLine({ gateway, newer }: { gateway: string | null; newer: string | null }) {
  const t = useTranslations("sidebar");
  const mismatch = gateway !== null && gateway !== NO_VERSION && gateway !== DASHBOARD_VERSION;
  return (
    <div className="mt-3 px-2 text-xs tabular" style={{ color: "var(--color-body)" }}>
      <p>
        {t("versionDashboard", { version: DASHBOARD_VERSION })}
        {gateway !== null && (
          <> · {t("versionGateway", { version: gateway === NO_VERSION ? t("versionNotReported") : gateway })}</>
        )}
        {SOURCE_URL && (
          <>
            {" · "}
            <a href={SOURCE_URL} target="_blank" rel="noreferrer" className="underline">
              {t("source")}
            </a>
          </>
        )}
      </p>
      <div role="status">
        {mismatch && (
          <p className="mt-1 flex items-start gap-1" style={{ color: "var(--color-warning-text)" }}>
            <TriangleAlert size={12} className="mt-px shrink-0" aria-hidden="true" />
            <span>{t("differentReleases")}</span>
          </p>
        )}
        {newer && (
          <p className="mt-1">
            {t.rich("newerRelease", {
              version: newer,
              code: (chunks) => <span className="font-mono">{chunks}</span>,
            })}
          </p>
        )}
      </div>
    </div>
  );
}

/** The word for an agent's state in the sidebar: `status.<this>`. */
function pill(status: AgentView["status"], connected: boolean) {
  if (status === "running") return connected ? "live" : "starting";
  return status;
}

function pillClass(status: AgentView["status"], connected: boolean): string {
  if (status === "running" && connected) return "pill pill-running";
  if (status === "error") return "pill pill-error";
  return "pill pill-stopped";
}
