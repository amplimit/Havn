/**
 * Next.js config. `next build` exports static files to `out/`, which the
 * gateway embeds and serves with `/api/*` and `/ws/*` on the same origin.
 * In development `server.mjs` proxies those to the gateway instead.
 */
import { readFileSync } from "node:fs";
import { PHASE_PRODUCTION_BUILD } from "next/constants.js";

const { version, repository } = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf8"),
);

// The source of the running version, linked from the sidebar, as the AGPL
// (section 13) asks of a modified Lanting: `LANTING_SOURCE_URL` at build time,
// which a modified Lanting sets to the source it runs, else this version's tag
// in `repository`. Empty is unset, as in the gateway's.
const source =
  process.env.LANTING_SOURCE_URL ||
  (typeof repository === "string" ? `${repository}/tree/v${version}` : undefined);

// The path the dashboard is served under (issue #502) is the proxy's to
// choose, in `X-Forwarded-Prefix`, and the export is one for every path: it
// is made under this one, which the gateway replaces in each file it serves
// (crates/lanting-gateway/src/dashboard.rs, MARK). `npm run dev` serves at
// the root.
const BASE_PATH_MARK = "/__lanting_base_path__";

/** @type {(phase: string) => import('next').NextConfig} */
const nextConfig = (phase) => ({
  reactStrictMode: true,
  output: "export",
  basePath: phase === PHASE_PRODUCTION_BUILD ? BASE_PATH_MARK : "",
  env: {
    NEXT_PUBLIC_DASHBOARD_VERSION: version,
    LANTING_BASE_PATH: phase === PHASE_PRODUCTION_BUILD ? BASE_PATH_MARK : "",
    ...(source ? { NEXT_PUBLIC_SOURCE_URL: source } : {}),
  },
  // Pin the file-tracing root so Next doesn't pick a parent lockfile and
  // emit the multi-lockfile warning.
  outputFileTracingRoot: import.meta.dirname,
  // `npm run dev` only allows localhost by default; without this, opening
  // the dev server as 127.0.0.1 blocks its hot-reload socket and the page
  // never hydrates.
  allowedDevOrigins: ["127.0.0.1"],
});

export default nextConfig;
