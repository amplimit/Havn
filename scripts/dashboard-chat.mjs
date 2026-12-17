// scripts/dashboard-chat.mjs - open a chat through the dashboard the
// gateway serves, in a headless browser, and wait for the agent's reply.
//
// For the length of the run it also serves a mock of the Anthropic
// Messages API, which the gateway reaches through `[llm.base_url]`
// (scripts/readme-deploy.sh sets that up). Checks that the reply shows up
// in the page, that it came over the dashboard's own `/ws`, that `/api`
// answers through the dashboard, and that the gateway called the mock with
// the credential that was added.
//
// Along the way it saves full-page screenshots of the main pages at a
// desktop and a phone width to $RUNNER_TEMP/dashboard-screens, for review.
//
// Env: PLAYWRIGHT_DIR (a directory with node_modules/playwright),
// LANTING_DASHBOARD_URL, LANTING_MOCK_LLM_PORT, LANTING_MOCK_LLM_KEY.

import { mkdirSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";

const { chromium } = createRequire(`${process.env.PLAYWRIGHT_DIR}/`)("playwright");

const DASHBOARD = process.env.LANTING_DASHBOARD_URL ?? "http://127.0.0.1:3000";
const MOCK_PORT = Number(process.env.LANTING_MOCK_LLM_PORT ?? 18090);
const MOCK_KEY = process.env.LANTING_MOCK_LLM_KEY ?? "";
const REPLY = "Hello from the mock provider.";
const TIMEOUT_MS = 120_000;

const calls = [];
const mock = createServer((req, res) => {
  let body = "";
  req.setEncoding("utf8");
  req.on("data", (chunk) => {
    body += chunk;
  });
  req.on("end", () => {
    if (req.method !== "POST" || req.url !== "/v1/messages") {
      res.writeHead(404).end();
      return;
    }
    let request;
    try {
      request = JSON.parse(body);
    } catch {
      res.writeHead(400).end();
      return;
    }
    calls.push({ key: req.headers["x-api-key"], model: request.model });
    res.writeHead(200, { "content-type": "application/json" });
    res.end(
      JSON.stringify({
        id: `msg_mock_${calls.length}`,
        type: "message",
        role: "assistant",
        model: request.model,
        content: [{ type: "text", text: REPLY }],
        stop_reason: "end_turn",
        stop_sequence: null,
        usage: { input_tokens: 12, output_tokens: 7 },
      }),
    );
  });
});
await new Promise((resolve) => mock.listen(MOCK_PORT, "127.0.0.1", resolve));

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const SCREENS = `${process.env.RUNNER_TEMP ?? "/tmp"}/dashboard-screens`;
const VIEWPORTS = [
  { name: "desktop", width: 1440, height: 900 },
  { name: "phone", width: 390, height: 844 },
];

// Screenshots only document the pages; a failure here does not fail the run.
async function screenshots(browser, pages) {
  try {
    mkdirSync(SCREENS, { recursive: true });
    for (const viewport of VIEWPORTS) {
      const context = await browser.newContext({ viewport, deviceScaleFactor: 1 });
      try {
        const page = await context.newPage();
        for (const [name, path] of pages) {
          try {
            await page.goto(`${DASHBOARD}${path}`, { waitUntil: "networkidle" });
            // A sheet the address opens slides in: shown once it is there.
            if (path.includes("#")) await page.waitForTimeout(1000);
            await page.screenshot({ path: `${SCREENS}/${name}-${viewport.name}.png`, fullPage: true });
          } catch (e) {
            console.error(`screenshot ${name} (${viewport.name}): ${e}`);
          }
        }
      } finally {
        await context.close().catch(() => {});
      }
    }
  } catch (e) {
    console.error(`screenshots: ${e}`);
  }
}

const browser = await chromium.launch();
let failure = null;
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(TIMEOUT_MS);
  const sockets = [];
  page.on("websocket", (ws) => {
    const entry = { url: ws.url(), received: [] };
    sockets.push(entry);
    ws.on("framereceived", (frame) => entry.received.push(String(frame.payload)));
  });
  page.on("console", (msg) => {
    if (msg.type() === "error") console.error(`[browser] ${msg.text()}`);
  });

  await screenshots(browser, [["home-empty", "/"]]);

  await page.goto(`${DASHBOARD}/agents/new`);
  await page.fill("#name", "readme-agent");
  const created = page.waitForResponse(
    (r) => new URL(r.url()).pathname === "/api/agents" && r.request().method() === "POST",
  );
  await page.getByRole("button", { name: "create agent" }).click();
  const createdStatus = (await created).status();
  check(createdStatus === 200 || createdStatus === 201, `POST /api/agents returned ${createdStatus}`);
  await page.waitForURL(/\/agent\?id=[0-9a-f-]{36}$/);
  const agent = new URL(page.url()).searchParams.get("id");

  const composer = page.locator("textarea:not([disabled])");
  await composer.waitFor();
  await composer.fill("Hello, are you there?");
  await page.getByRole("button", { name: "send", exact: true }).click();
  await page.getByText(REPLY).waitFor();

  const chat = sockets.find((s) => new URL(s.url).pathname.startsWith("/ws/chat/"));
  check(chat, `no chat WebSocket opened; saw ${JSON.stringify(sockets.map((s) => s.url))}`);
  check(
    new URL(chat.url).origin === new URL(DASHBOARD).origin.replace(/^http/, "ws"),
    `the chat WebSocket bypassed the dashboard: ${chat.url}`,
  );
  check(
    chat.received.some((payload) => payload.includes(REPLY)),
    "the reply did not arrive over the dashboard's own /ws",
  );

  const me = await page.evaluate(async () => {
    const res = await fetch("/api/me");
    return { status: res.status, body: await res.json().catch(() => null) };
  });
  check(me.status === 200 && typeof me.body?.ws_token === "string", `GET /api/me: ${JSON.stringify(me)}`);

  check(calls.length > 0, "the gateway never called the mock provider");
  check(
    calls.every((c) => c.key === MOCK_KEY),
    "the gateway called the mock without the credential that was added",
  );
  console.log(`chat reply received; mock provider served ${calls.length} call(s) for ${calls[0].model}`);

  // Topic pages through the dashboard's own API: written, read back with
  // the link between them, and a stale write refused.
  const pages = await page.evaluate(async (agentId) => {
    const put = (slug, body) =>
      fetch(`/api/agents/${agentId}/pages/${slug}`, {
        method: "PUT",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      }).then(async (r) => ({ status: r.status, body: await r.json().catch(() => null) }));
    const host = await put("kestrel-hosting", {
      title: "Kestrel hosting",
      summary: "The mini PC under the desk that runs the home services.",
      domain: "machines",
      body: "Ubuntu 24.04 on a mini PC. Backups go to [[backup-plan]] each night.",
    });
    const plan = await put("backup-plan", {
      title: "Backup plan",
      summary: "Nightly restic snapshots to the NAS, weekly to the cloud.",
      domain: "decisions",
      body: "Chosen over rsync for deduplication. Runs on [[kestrel-hosting]].",
    });
    const read = await fetch(`/api/agents/${agentId}/pages/backup-plan`).then((r) => r.json());
    const stale = await put("backup-plan", {
      title: "Backup plan",
      summary: "Nightly restic snapshots.",
      domain: "decisions",
      body: "Out of date.",
      version: "0.0",
    });
    return { host: host.status, plan: plan.status, read, stale: stale.status };
  }, agent);
  check(pages.host === 200 && pages.plan === 200, `PUT pages: ${JSON.stringify(pages)}`);
  check(
    pages.read.linked_from?.includes("kestrel-hosting") && pages.read.links?.includes("kestrel-hosting"),
    `GET page links: ${JSON.stringify(pages.read)}`,
  );
  check(pages.stale === 409, `a stale page write was not refused: ${pages.stale}`);

  await screenshots(browser, [
    ["home", "/"],
    ["new-agent", "/agents/new"],
    ["models", "/models"],
    ["credentials", "/credentials"],
    ["teams", "/teams"],
    ["chat", `/agent?id=${agent}`],
    ["settings", `/agent/settings?id=${agent}`],
    // A tile's sheet, as the address opens it.
    ["settings-memory", `/agent/settings?id=${agent}#memory`],
    ["settings-tools", `/agent/settings?id=${agent}#tools`],
    ["memory", `/agent/memory?id=${agent}`],
    ["memory-pages", `/agent/memory?id=${agent}#pages`],
    ["memory-page", `/agent/memory?id=${agent}#page=backup-plan`],
  ]);
} catch (e) {
  failure = e;
  const dir = process.env.RUNNER_TEMP ?? "/tmp";
  for (const page of browser.contexts().flatMap((c) => c.pages())) {
    await page.screenshot({ path: `${dir}/dashboard-chat.png`, fullPage: true }).catch(() => {});
  }
} finally {
  await browser.close();
  mock.close();
}
if (failure) {
  console.error(failure);
  process.exit(1);
}
