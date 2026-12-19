/**
 * The path the dashboard is served under (issue #502): "" at the root of
 * its host, else the one the proxy in front of the gateway put it under,
 * such as "/schen". The gateway writes it into each page it serves, as
 * `<html data-base>`; links of Next's (`<Link>`, the router) have it by
 * themselves, the dashboard's own addresses take it from here.
 */

export function basePath(): string {
  if (typeof document === "undefined") return process.env.LANTING_BASE_PATH ?? "";
  return document.documentElement.dataset.base ?? "";
}

/** `pathname` of the address bar without the base path. */
export function inApp(pathname: string): string {
  const base = basePath();
  if (!base || (pathname !== base && !pathname.startsWith(`${base}/`))) return pathname;
  return pathname.slice(base.length) || "/";
}

/**
 * The key this dashboard keeps `key` under in the browser's storage, which
 * the dashboards of every path on its host share.
 */
export function storageKey(key: string): string {
  const base = basePath();
  return base ? `${base}:${key}` : key;
}
