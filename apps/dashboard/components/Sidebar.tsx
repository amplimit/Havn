"use client";

/**
 * Persistent sidebar — agent list.
 *
 * Polls `/agents` every 5 s so status pills (`running` / `connected`) reflect
 * lifecycle changes without a full reload. WebSocket-based push lands when
 * we ship `/ws/status`; until then polling is acceptable.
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
import { basePath, storageKey } from "@/lib/base";
import { isOutside } from "@/lib/login";
import { useLanguage } from "@/lib/i18n";
import { browserLanguage } from "@/lib/language";
import { chosen as chosenTheme, choose as chooseTheme, isTheme, onChange as onTheme } from "@/lib/theme";
import { LANGUAGES, type Language } from "@/messages";

const POLL_MS = 5000;
const DASHBOARD_VERSION = process.env.NEXT_PUBLIC_DASHBOARD_VERSION ?? "unknown";
const SOURCE_URL = process.env.NEXT_PUBLIC_SOURCE_URL;

const COUNT_STYLE = { backgroundColor: "var(--color-primary)", color: "var(--color-on-primary)", border: "none" };
const ACTIVE_BG = "var(--color-purple-tint)";
/** Where the browser keeps whether the sidebar is narrowed to its icons. */
const NARROW_KEY = storageKey("lanting.sidebar.narrow");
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
        <Link href="/" className="flex items-center gap-2" style={LOGO_STYLE}>
          <Lockup height={24} />
        </Link>
        <button
          ref={menuButton}
          type="button"
          onClick={() => setOpen(true)}
          aria-label={t("openNavigation")}
          aria-expanded={open}
          aria-controls="sidebar"
          className="-mr-2 flex h-11 w-11 items-center justify-center rounded"
          style={{ color: "var(--color-text)" }}
        >
          <Menu size={22} aria-hidden="true" />
        </button>
      </header>
      {open && (
        <div
          className="fixed inset-0 z-40 md:hidden"
          style={{ backgroundColor: "var(--color-backdrop)" }}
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
        <Link href="/" className={`flex items-center gap-2 px-5 py-5 ${narrow ? "md:hidden" : ""}`} style={LOGO_STYLE}>
          <Lockup height={24} />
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
          style={{ color: "var(--color-text)" }}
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
            <div role="alert" className="px-2 py-2 text-sm" style={{ color: "var(--color-danger)" }}>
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
                className={`flex items-center justify-between gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-purple-wash ${centred}`}
                style={{
                  backgroundColor: active ? ACTIVE_BG : undefined,
                  color: active ? "var(--color-purple)" : "var(--color-text)",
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
                  className={`flex items-center justify-between gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-purple-wash ${centred}`}
                  style={{
                    backgroundColor: active ? ACTIVE_BG : undefined,
                    color: active ? "var(--color-purple)" : "var(--color-text)",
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
                        background: "var(--color-purple-tint-strong)",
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
          <ThemeSelect />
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
  color: "var(--color-text)",
  fontWeight: 600,
  fontSize: 22,
  letterSpacing: "-0.4px",
  lineHeight: 1,
};

// The wordmarks of lockup-en-color.svg and lockup-zh-color.svg, beside the
// mark: Lanting in English, 兰亭 in Chinese, in the logo's ink.
const WORDMARKS = {
  en: { width: 394.9, at: "114 76.7", d: "M0.03 0V-57.4H11.27V-10.25H36.52V0ZM55.29 0.98Q47.91 0.98 43.85 -2.3Q39.79 -5.58 39.79 -11.56Q39.79 -18.12 44.18 -21.44Q48.57 -24.76 56.52 -24.76H66.2Q65.62 -28.54 63.82 -30.55Q62.02 -32.55 58.65 -32.55Q56.03 -32.55 53.9 -31.41Q51.77 -30.26 50.29 -27.88L40.78 -31.16Q41.93 -33.78 44.14 -36.28Q46.35 -38.79 49.92 -40.39Q53.49 -41.98 58.65 -41.98Q64.89 -41.98 69.03 -39.61Q73.17 -37.23 75.18 -32.92Q77.19 -28.62 77.1 -22.71L76.86 0H66.77L66.61 -4.76Q65.05 -1.97 62.22 -0.49Q59.39 0.98 55.29 0.98ZM57.1 -8.04Q59.72 -8.04 61.85 -9.27Q63.98 -10.5 65.21 -12.46Q66.44 -14.43 66.44 -16.56V-16.73H60.29Q54.96 -16.73 52.91 -15.46Q50.86 -14.19 50.86 -11.89Q50.86 -10.09 52.5 -9.06Q54.14 -8.04 57.1 -8.04ZM85.21 0V-41H95.38L95.87 -35.42Q97.84 -38.62 100.92 -40.3Q103.99 -41.98 107.93 -41.98Q112.77 -41.98 116.21 -40.02Q119.65 -38.05 121.46 -33.91Q123.26 -29.77 123.18 -23.21V0H112.36V-20.99Q112.36 -25.17 111.41 -27.47Q110.47 -29.77 108.75 -30.79Q107.03 -31.82 104.73 -31.82Q100.55 -31.9 98.29 -29.27Q96.04 -26.65 96.04 -21.48V0ZM148.18 0.98Q141.38 0.98 137.89 -2.38Q134.41 -5.74 134.41 -11.97V-31.82H127.76V-41H134.41V-53.79H145.23V-41H155.48V-31.82H145.23V-14.35Q145.23 -11.73 146.38 -10.37Q147.53 -9.02 149.74 -9.02Q150.56 -9.02 151.54 -9.39Q152.53 -9.76 153.59 -10.5L157.37 -2.38Q155.4 -0.9 152.98 0.04Q150.56 0.98 148.18 0.98ZM164.41 0V-41H175.23V0ZM169.82 -47.64Q167.36 -47.64 165.48 -49.49Q163.59 -51.33 163.59 -53.87Q163.59 -56.42 165.48 -58.26Q167.36 -60.11 169.82 -60.11Q172.36 -60.11 174.21 -58.26Q176.05 -56.42 176.05 -53.87Q176.05 -51.33 174.21 -49.49Q172.36 -47.64 169.82 -47.64ZM184.74 0V-41H194.91L195.4 -35.42Q197.37 -38.62 200.44 -40.3Q203.52 -41.98 207.45 -41.98Q212.29 -41.98 215.73 -40.02Q219.18 -38.05 220.98 -33.91Q222.79 -29.77 222.7 -23.21V0H211.88V-20.99Q211.88 -25.17 210.94 -27.47Q209.99 -29.77 208.27 -30.79Q206.55 -31.82 204.25 -31.82Q200.07 -31.9 197.82 -29.27Q195.56 -26.65 195.56 -21.48V0ZM249.26 17.47Q244.59 17.47 240.98 16.81Q237.37 16.15 234.91 15.09Q232.45 14.02 230.9 12.96L235.16 4.26Q236.31 4.92 238.19 5.78Q240.08 6.64 242.7 7.26Q245.33 7.87 248.77 7.87Q252.05 7.87 254.55 6.6Q257.05 5.33 258.49 2.67Q259.92 0 259.92 -4.1V-8.04Q257.87 -4.84 254.59 -2.99Q251.31 -1.15 247.13 -1.15Q241.47 -1.15 237.33 -3.61Q233.19 -6.07 230.9 -10.5Q228.6 -14.92 228.6 -20.99Q228.6 -27.39 230.9 -32.1Q233.19 -36.82 237.33 -39.4Q241.47 -41.98 247.13 -41.98Q251.31 -41.98 254.59 -40.06Q257.87 -38.13 259.92 -34.6V-41H270.75V-4.43Q270.75 2.46 268.12 7.42Q265.5 12.38 260.7 14.92Q255.91 17.47 249.26 17.47ZM250.25 -10.25Q253.04 -10.25 255.13 -11.69Q257.22 -13.12 258.37 -15.62Q259.51 -18.12 259.51 -21.32Q259.51 -24.6 258.32 -27.06Q257.14 -29.52 255.04 -30.91Q252.95 -32.31 250.17 -32.31Q247.3 -32.31 245.08 -30.91Q242.87 -29.52 241.64 -27.06Q240.41 -24.6 240.33 -21.32Q240.41 -18.12 241.64 -15.62Q242.87 -13.12 245.12 -11.69Q247.38 -10.25 250.25 -10.25Z" },
  zh: { width: 257.7, at: "114 73.5", d: "M10.74 -54.33 17.61 -57.66Q19.04 -55.9 20.54 -53.86Q22.03 -51.82 23.26 -49.78Q24.48 -47.74 25.23 -46.1L17.82 -42.36Q17.27 -44 16.12 -46.07Q14.96 -48.14 13.53 -50.32Q12.1 -52.5 10.74 -54.33ZM43.25 -57.8 51.75 -55.28Q50.32 -52.5 48.65 -49.71Q46.99 -46.92 45.39 -44.4Q43.79 -41.89 42.3 -39.98L35.29 -42.36Q36.72 -44.4 38.22 -47.09Q39.71 -49.78 41.04 -52.6Q42.36 -55.42 43.25 -57.8ZM5.98 -24.28H54.2V-16.25H5.98ZM0 -4.56H61.06V3.47H0ZM1.97 -43.25H59.43V-35.09H1.97ZM73.34 -52.77H134.13V-46.04H73.34ZM83.54 -16.59H123.66V-10H83.54ZM73.41 -25.98H133.79V-12.04H126.24V-19.79H80.62V-12.04H73.41ZM90.61 -38.08V-34.27H116.45V-38.08ZM82.45 -43.38H125.09V-28.9H82.45ZM100.06 -15.3H108.97V-2.11Q108.97 0.95 108.09 2.55Q107.2 4.15 104.76 4.96Q102.31 5.71 99.01 5.85Q95.71 5.98 91.36 5.98Q91.02 4.35 90.24 2.28Q89.46 0.2 88.64 -1.43Q90.48 -1.36 92.52 -1.29Q94.56 -1.22 96.22 -1.22Q97.89 -1.22 98.43 -1.22Q99.38 -1.29 99.72 -1.53Q100.06 -1.77 100.06 -2.45ZM97.41 -56.71 105.44 -58.62Q106.52 -56.92 107.65 -54.77Q108.77 -52.63 109.38 -51.07L100.95 -48.89Q100.47 -50.46 99.42 -52.67Q98.36 -54.88 97.41 -56.71Z" },
} as const;

/** The logo with the product's name, as the dashboard's language writes it. */
export function Lockup({ height }: { height: number }) {
  const { language } = useLanguage();
  const t = useTranslations("sidebar");
  const word = WORDMARKS[language === "zh" ? "zh" : "en"];
  return (
    <svg
      height={height}
      viewBox={`0 0 ${word.width} 96`}
      role="img"
      aria-label={t("product")}
      className="shrink-0"
    >
      <path
        d="M6 6H18V66A12 12.6 0 0 0 42 66V60A24 24 0 0 1 90 60V90H78V60A12 12.6 0 0 0 54 60V66A24 24.7 0 0 1 6 66Z"
        fill="var(--color-logo-ink)"
      />
      <circle cx="66" cy="17.8" r="12" fill="var(--color-logo-dot)" />
      <path d={word.d} transform={`translate(${word.at})`} fill="var(--color-logo-ink)" />
    </svg>
  );
}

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
    location.replace(`${basePath()}/login`);
  }
  return (
    <button
      type="button"
      onClick={() => void signOut()}
      title={narrow ? t("signOut") : undefined}
      className={`flex items-center gap-2 rounded px-2 py-1.5 text-left text-sm transition-colors hover:bg-purple-wash ${narrow ? "md:justify-center md:py-2" : ""}`}
      style={{ color: "var(--color-text)", borderRadius: "var(--radius-tight)" }}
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
      className={`flex items-center gap-2 rounded px-2 py-1.5 text-sm transition-colors hover:bg-purple-wash ${narrow ? "md:justify-center md:py-2" : ""}`}
      style={{
        backgroundColor: active ? ACTIVE_BG : undefined,
        color: active ? "var(--color-purple)" : "var(--color-text)",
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

/** The theme the user sees the dashboard in, or their system's. */
function ThemeSelect() {
  const t = useTranslations("sidebar");
  const theme = useSyncExternalStore(onTheme, chosenTheme, () => null);
  return (
    <label className="mt-2 flex items-center gap-2 px-2 text-xs" style={{ color: "var(--color-body)" }}>
      <span className="shrink-0 whitespace-nowrap">{t("theme")}</span>
      <select
        className="input min-w-0 py-0.5 text-xs"
        value={theme ?? ""}
        onChange={(e) => chooseTheme(isTheme(e.target.value) ? e.target.value : null)}
      >
        <option value="">{t("themeSystem")}</option>
        <option value="light">{t("themeLight")}</option>
        <option value="dark">{t("themeDark")}</option>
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
