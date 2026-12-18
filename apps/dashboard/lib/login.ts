import { basePath, inApp } from "@/lib/base";

/** The pages of someone who did not sign in yet (issue #453). */
const OUTSIDE = ["/login", "/join"];

export function isOutside(pathname: string | null): boolean {
  return pathname !== null && OUTSIDE.includes(pathname);
}

/** Whether `res` is the gateway's word that nobody is signed in here (any
 *  more), and not that of a proxy in front: the browser then goes to sign in. */
export function signedOut(res: Response): boolean {
  const out = res.status === 401 && res.headers.has("x-lanting-login");
  if (out) toLogin();
  return out;
}

/** Send the browser to sign in, and back here after. `next` is the page
 *  without the base path, as the gateway gives it too. */
function toLogin() {
  const page = inApp(location.pathname);
  if (isOutside(page)) return;
  location.replace(`${basePath()}/login?next=${encodeURIComponent(page + location.search)}`);
}

/** Where to after signing in: the page it was asked on, on this dashboard. */
export function afterLogin(): string {
  const next = new URLSearchParams(location.search).get("next") ?? "/";
  try {
    const to = new URL(next, location.origin);
    // No page's path starts with `//`, which by itself names another site.
    const here = to.origin === location.origin && !to.pathname.startsWith("//");
    if (here && !isOutside(to.pathname)) {
      return `${location.origin}${basePath()}${to.pathname}${to.search}${to.hash}`;
    }
  } catch {
    // Not an address.
  }
  return `${basePath()}/`;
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
