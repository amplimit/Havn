/**
 * Next.js config. `next build` exports static files to `out/`, which the
 * gateway embeds and serves with `/api/*` and `/ws/*` on the same origin.
 * In development `server.mjs` proxies those to the gateway instead.
 */
import { readFileSync } from "node:fs";

const { version, repository } = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf8"),
);

/** @type {import('next').NextConfig} */
const nextConfig = {
  reactStrictMode: true,
  output: "export",
  // The source of the running version, linked from the sidebar: what the
  // AGPL (section 13) asks a modified Havn to offer its users. A fork sets
  // its own `repository`.
  env: {
    NEXT_PUBLIC_DASHBOARD_VERSION: version,
    NEXT_PUBLIC_SOURCE_URL: `${repository}/tree/v${version}`,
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
