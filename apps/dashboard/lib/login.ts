/** The pages of someone who did not sign in yet (issue #453). */
const OUTSIDE = ["/login", "/join"];

export function isOutside(pathname: string | null): boolean {
  return pathname !== null && OUTSIDE.includes(pathname);
}

/** Send the browser to sign in, and back here after. */
export function toLogin() {
  if (isOutside(location.pathname)) return;
  location.replace(`/login?next=${encodeURIComponent(location.pathname + location.search)}`);
}

/** Where to after signing in: the page it was asked on, on this dashboard. */
export function afterLogin(): string {
  const next = new URLSearchParams(location.search).get("next") ?? "/";
  try {
    const to = new URL(next, location.origin);
    if (to.origin === location.origin && !isOutside(to.pathname)) {
      return to.pathname + to.search;
    }
  } catch {
    // Not an address.
  }
  return "/";
}

/** A browser by its `User-Agent`, as short as people name it: "Firefox, Windows". */
export function browserName(agent: string): string | null {
  const first = (names: [string, string][]) => names.find(([mark]) => agent.includes(mark))?.[1];
  const browser = first([
    ["Edg", "Edge"],
    ["OPR/", "Opera"],
    ["Firefox/", "Firefox"],
    ["FxiOS/", "Firefox"],
    ["CriOS/", "Chrome"],
    ["Chrome/", "Chrome"],
    ["Safari/", "Safari"],
  ]);
  const system = first([
    ["iPhone", "iPhone"],
    ["iPad", "iPad"],
    ["Android", "Android"],
    ["Windows", "Windows"],
    ["Mac OS X", "macOS"],
    ["CrOS", "ChromeOS"],
    ["Linux", "Linux"],
  ]);
  const known = [browser, system].filter(Boolean);
  return known.length > 0 ? known.join(", ") : agent.slice(0, 60) || null;
}
