/**
 * Next.js config. `next build` exports static files to `out/`, which the
 * gateway embeds and serves with `/api/*` and `/ws/*` on the same origin.
 * In development `server.mjs` proxies those to the gateway instead.
 */
import { readFileSync } from "node:fs";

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

/** @type {import('next').NextConfig} */
const nextConfig = {
  reactStrictMode: true,
  output: "export",
  env: {
    NEXT_PUBLIC_DASHBOARD_VERSION: version,
    ...(source ? { NEXT_PUBLIC_SOURCE_URL: source } : {}),
  },
  // Pin the file-tracing root so Next doesn't pick a parent lockfile and
  // emit the multi-lockfile warning.
  outputFileTracingRoot: import.meta.dirname,
  // `npm run dev` only allows localhost by default; without this, opening
  // the dev server as 127.0.0.1 blocks its hot-reload socket and the page
  // never hydrates.
  allowedDevOrigins: ["127.0.0.1"],
};

export default nextConfig;
