import { expect, test, type Page, type Route } from "@playwright/test";

// GOAT2_AUDIT_HOST_WS and GOAT2_AUDIT_HOST_TOKEN identify an isolated running
// real host. GOAT2_AUDIT_THREAD_ID identifies an existing local
// thread in that host for the browser panel. No fake host or desktop is injected.
test.skip(process.env.GOAT2_LAZY_REAL_HOST_AUDIT !== "1", "Run with playwright.lazy-real-host.config.ts");

const settings = [
  ["General", "general"], ["Account", "account"], ["Appearance", "appearance"],
  ["Computer use", "computer-use"], ["Permissions", "permissions"], ["Notifications", "notifications"],
  ["Voice", "voice"], ["Shortcuts", "keybindings"], ["Providers", "providers", "[data-providers-main]"],
  ["Bots", "goat-bot", "[data-bot-settings]"], ["Skills & MCP", "integrations"], ["Channels", "channels"],
  ["Routines", "routines", "[data-routines-global-settings]"], ["Secrets", "secrets", "[data-secrets-settings]"],
  ["Machines", "machines"], ["Projects", "projects"], ["Source Control", "source-control"],
  ["Storage", "storage"], ["Memory", "memory"], ["Archived threads", "archived"],
  ["Snapshots", "snap-shot"], ["Developer", "developer"], ["About", "about"],
] as const;
type Setting = (typeof settings)[number];
const target = (item: Setting) => item.length === 3 ? item[2] : `[data-settings-page="${item[1]}"]`;
const missingPaletteSettings = new Set<string>(["account", "voice", "channels", "routines", "secrets"]);

async function boot(page: Page) {
  const url = process.env.GOAT2_AUDIT_HOST_WS;
  const token = process.env.GOAT2_AUDIT_HOST_TOKEN;
  if (!url || !token) throw new Error("Set GOAT2_AUDIT_HOST_WS and GOAT2_AUDIT_HOST_TOKEN for the isolated real host");
  const params = new URLSearchParams({ host: url, token });
  await page.goto(`/?${params}`);
  // A rendered shell alone can be an offline cache. Require an authenticated
  // subscription response from the supplied host on every fresh page.
  await page.evaluate(({ url, token }) => new Promise<void>((resolve, reject) => {
    const endpoint = new URL(url);
    endpoint.searchParams.set("token", token);
    const socket = new WebSocket(endpoint);
    const timer = setTimeout(() => { socket.close(); reject(new Error("host status timed out")); }, 15_000);
    socket.onerror = () => { clearTimeout(timer); reject(new Error("real host connection failed")); };
    socket.onclose = () => { clearTimeout(timer); reject(new Error("real host closed before host status")); };
    socket.onopen = () => socket.send(JSON.stringify({ type: "subscribe_host_status", subId: "lazy-audit" }));
    socket.onmessage = (event) => {
      const frame = JSON.parse(event.data);
      if (frame.type !== "host_status") return;
      clearTimeout(timer);
      socket.onclose = null;
      socket.close();
      resolve();
    };
  }), { url, token });
  await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
}

function errors(page: Page) {
  const found: string[] = [];
  page.on("pageerror", (error) => found.push(error.message));
  page.on("console", (message) => { if (message.type() === "error" && /chunk|dynamically imported module/i.test(message.text())) found.push(message.text()); });
  return found;
}

async function openSettings(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
}

async function requireSettingCapability(page: Page, item: Setting) {
  if (item[1] !== "permissions") return;
  const platform = await page.evaluate(() => window.goat2Desktop?.platform ?? null);
  test.skip(platform !== "darwin", `Permissions requires a macOS desktop bridge; observed platform: ${platform ?? "no desktop bridge"}`);
}

async function choosePaletteSetting(page: Page, item: Setting) {
  const palette = page.getByTestId("command-palette");
  const special = {
    general: ["General", "General Settings · General"],
    keybindings: ["Shortcuts", "Shortcuts Settings · Keybindings"],
    "goat-bot": ["Bots", "Bots Settings · Bots"],
  } as const;
  const selection = special[item[1] as keyof typeof special];
  await palette.getByRole("combobox").first().fill(selection?.[0] ?? item[0]);
  if (selection) await palette.getByRole("option", { name: selection[1], exact: true }).click();
  else await palette.getByRole("option").filter({ hasText: item[0] }).filter({ hasText: "Settings" }).first().click();
}

for (const item of settings) {
  for (const entry of ["sidebar and reload", "command palette"] as const) {
    test(`Settings / ${item[0]}: ${entry}`, async ({ page }) => {
      test.skip(entry === "command palette" && missingPaletteSettings.has(item[1]), `${item[0]} is intentionally absent from the command palette`);
      const failures = errors(page);
      await boot(page);
      await requireSettingCapability(page, item);
      if (entry === "sidebar and reload") {
        await openSettings(page);
        await page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click();
      } else {
        await page.keyboard.press("ControlOrMeta+k");
        await choosePaletteSetting(page, item);
      }
      await expect(page.locator(target(item))).toBeVisible();
      if (entry === "sidebar and reload") {
        await page.reload();
        await expect(page.locator(target(item))).toBeVisible();
      }
      expect(failures).toEqual([]);
    });
  }
}

async function prepareBrowser(page: Page) {
  const threadId = process.env.GOAT2_AUDIT_THREAD_ID;
  if (!threadId) throw new Error("Set GOAT2_AUDIT_THREAD_ID to an existing local thread to audit the browser panel");
  await boot(page);
  await expect(page.locator("[data-browser-host-root]")).toBeAttached();
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  const settled = page.getByTestId("sidebar-settled-shelf-toggle");
  if (await settled.isVisible()) await settled.click();
  const key = JSON.stringify(`goat2-local:${threadId}`);
  const threadRow = page.locator(`[data-testid="sidebar-row-card"][data-sidebar-row=${key}]`);
  await expect(threadRow).toBeVisible();
  await threadRow.click();
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  const toggle = page.getByRole("button", { name: "Toggle right panel" });
  if (await toggle.getAttribute("aria-pressed") !== "true") await toggle.click();
}

test("Browser host and thread browser panel load and survive reload", async ({ page }) => {
  const failures = errors(page);
  await prepareBrowser(page);
  await page.getByRole("button", { name: /^Browser/ }).first().click();
  await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();
  await page.reload();
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();
  expect(failures).toEqual([]);
});

const modes = [
  { name: "Fleet", selector: "[data-fleet-screen]", open: async (page: Page) => { await page.getByRole("button", { name: "Fleet", exact: true }).click(); } },
  { name: "Usage and V1UsageScreen", selector: "[data-goat2-usage]", open: async (page: Page) => { await page.getByRole("button", { name: "Usage", exact: true }).click(); } },
  { name: "Routines", selector: "[data-routines-settings]", open: async (page: Page) => { await page.getByRole("button", { name: "Routines", exact: true }).click(); } },
] as const;

for (const mode of modes) {
  test(`${mode.name}: rail and reload`, async ({ page }) => {
    const failures = errors(page);
    await boot(page);
    await mode.open(page);
    await expect(page.locator(mode.selector)).toBeVisible();
    await page.reload();
    await expect(page.locator(mode.selector)).toBeVisible();
    expect(failures).toEqual([]);
  });
}

test("NewBotDialog loads from the sidebar", async ({ page }) => {
  const failures = errors(page);
  await boot(page);
  await page.getByRole("button", { name: "New bot", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "New bot" })).toBeVisible();
  expect(failures).toEqual([]);
});

// Only gate new JavaScript requests after the entry point and preparation are
// ready. The already-loaded entry point must remain available for recovery reloads.
async function gateChunks(page: Page, block: boolean) {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const requested: string[] = [];
  const loaded = new Set(await page.evaluate(() => performance.getEntriesByType("resource").map((entry) => entry.name)));
  const pattern = /\/assets\/[^/?]+\.js(?:\?.*)?$/;
  const handler = async (route: Route) => {
    if (loaded.has(route.request().url())) { await route.continue(); return; }
    requested.push(route.request().url());
    if (block) await route.abort("failed");
    else { await gate; await route.continue(); }
  };
  await page.route(pattern, handler);
  return { requested, release, remove: () => page.unroute(pattern, handler) };
}

async function exerciseChunk(page: Page, open: () => Promise<void>, selector: string, block: boolean) {
  const gate = await gateChunks(page, block);
  try {
    // Arm before opening: the first error can trigger a reload before its alert
    // is observable. Keep blocking until that reload has reached the guard.
    const reloaded = block ? page.waitForEvent("domcontentloaded") : null;
    const opening = open();
    await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
    if (block) {
      await opening;
      await reloaded;
      await expect.poll(async () => {
        try {
          // A set guard holds its owner: "1" or surface:<reloadGuard> (RootErrorBoundary.tsx).
          return await page.evaluate(() => Object.keys(sessionStorage).filter((key) => key.startsWith("goat2:chunk-reload:") && sessionStorage.getItem(key) !== null).length);
        } catch (error) {
          if (error instanceof Error && /execution context was destroyed/i.test(error.message)) return 0;
          throw error;
        }
      }).toBeGreaterThan(0);
      const alert = page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first();
      await expect(alert).toBeVisible();
      await gate.remove();
      await alert.getByRole("button", { name: /retry|try again|reload/i }).click();
    } else {
      await expect(page.getByRole("status").filter({ hasText: /^Loading/ }).first()).toBeVisible();
      gate.release();
      await opening;
    }
    await expect(page.locator(selector).first()).toBeVisible();
  } finally {
    gate.release();
    await gate.remove();
  }
}

for (const item of settings) {
  for (const block of [false, true]) {
    test(`Settings / ${item[0]}: ${block ? "blocked route chunk recovers" : "delayed route chunk shows Loading"}`, async ({ page }) => {
      await boot(page);
      await requireSettingCapability(page, item);
      if (missingPaletteSettings.has(item[1])) {
        await exerciseChunk(page, () => openSettings(page), "[data-settings-nav]", block);
        await page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click();
        await expect(page.locator(target(item))).toBeVisible();
      } else {
        await page.keyboard.press("ControlOrMeta+k");
        await expect(page.getByTestId("command-palette")).toBeVisible();
        await exerciseChunk(page, () => choosePaletteSetting(page, item), target(item), block);
      }
    });
  }
}

const transitions = [
  { name: "SettingsRouteContent", open: openSettings, selector: "[data-settings-nav]" },
  ...modes,
  { name: "NewBotDialog", open: async (page: Page) => { await page.getByRole("button", { name: "New bot", exact: true }).click(); }, selector: "[data-new-bot]" },
];
for (const transition of transitions) {
  for (const block of [false, true]) {
    test(`${transition.name}: ${block ? "blocked chunk recovers" : "delayed chunk shows Loading"}`, async ({ page }) => {
      await boot(page);
      await exerciseChunk(page, () => transition.open(page), transition.selector, block);
    });
  }
}

const nestedSettings = settings.filter((item) => ["appearance", "notifications", "keybindings", "integrations", "developer", "about"].includes(item[1]));
for (const item of nestedSettings) {
  for (const block of [false, true]) {
    test(`Settings / ${item[0]}: ${block ? "blocked nested chunk recovers" : "delayed nested chunk shows Loading"}`, async ({ page }) => {
      await boot(page);
      await openSettings(page);
      await expect(page.locator("[data-settings-nav]")).toBeVisible();
      await exerciseChunk(page, () => page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click(), `${target(item)} > *`, block);
    });
  }
}

for (const block of [false, true]) {
  test(`V1BrowserTab: ${block ? "blocked chunk recovers" : "delayed chunk shows Loading"}`, async ({ page }) => {
    await prepareBrowser(page);
    await exerciseChunk(page, () => page.getByRole("button", { name: /^Browser/ }).first().click(), '[placeholder="Search or enter URL"]', block);
  });
}

// The browser host starts with the shell and intentionally renders nothing in
// a plain browser without the desktop preview bridge; its Suspense fallback is
// also null. Observe its named production chunk and boundary instead of faking
// a bridge or asserting a Loading indicator that this boundary does not show.
for (const block of [false, true]) {
  test(`Goat2BrowserHost: ${block ? "blocked startup chunk recovers" : "delayed startup chunk completes"}`, async ({ page }) => {
    const pattern = /\/assets\/Goat2BrowserHost-[^/?]+\.js(?:\?.*)?$/;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let requests = 0;
    const handler = async (route: Route) => {
      requests++;
      if (block) await route.abort("failed");
      else { await gate; await route.continue(); }
    };
    await page.route(pattern, handler);
    try {
      await boot(page);
      await expect.poll(() => requests).toBeGreaterThan(0);
      if (block) {
        const alert = page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first();
        await expect(alert).toBeVisible();
        await page.unroute(pattern, handler);
        const response = page.waitForResponse((res) => pattern.test(res.url()) && res.status() === 200);
        await alert.getByRole("button", { name: /retry|try again|reload/i }).click();
        await response;
        await expect(page.locator("[data-browser-host-root]")).toBeAttached();
        await expect(alert).toHaveCount(0);
      } else {
        await expect(page.locator("[data-browser-host-root]")).toBeAttached();
        const response = page.waitForResponse((res) => pattern.test(res.url()) && res.status() === 200);
        release();
        await response;
      }
    } finally {
      release();
      await page.unroute(pattern, handler);
    }
  });
}
