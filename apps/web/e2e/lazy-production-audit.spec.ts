import { expect, test, type Page, type Route } from "@playwright/test";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

test.skip(process.env.GOAT2_PRODUCTION_AUDIT !== "1", "Run with playwright.production.config.ts against a production build");

const dist = resolve(dirname(fileURLToPath(import.meta.url)), "../dist");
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

async function boot(page: Page, scene = "1", macPermissions = false) {
  // Permissions is macOS-only; the fake desktop also accepts badge updates.
  // All host data still comes from the existing fake scene.
  if (macPermissions) await page.addInitScript(() => { Object.defineProperty(window, "goat2Desktop", { value: { platform: "darwin", setNotificationBadge: async () => {} }, configurable: true }); });
  await page.goto(`/?fake=${scene}`);
  await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
}

async function openSettings(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
}

async function openSetting(page: Page, item: Setting) {
  await openSettings(page);
  await page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click();
}

async function openPaletteSetting(page: Page, item: Setting) {
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByTestId("command-palette");
  const special = {
    general: ["General", "General Settings · General"],
    keybindings: ["Shortcuts", "Shortcuts Settings · Keybindings"],
    "goat-bot": ["Bots", "Bots Settings · Bots"],
  } as const;
  const selection = special[item[1] as keyof typeof special];
  await palette.getByRole("combobox").first().fill(selection?.[0] ?? item[0]);
  if (selection) {
    await palette.getByRole("option", { name: selection[1], exact: true }).click();
  } else {
    await palette.getByRole("option").filter({ hasText: item[0] }).filter({ hasText: "Settings" }).first().click();
  }
}

function errors(page: Page) {
  const found: string[] = [];
  page.on("pageerror", (error) => found.push(error.message));
  page.on("console", (message) => { if (message.type() === "error" && /chunk|dynamically imported module/i.test(message.text())) found.push(message.text()); });
  return found;
}

test("production index and chunk references use relative paths", () => {
  const index = readFileSync(join(dist, "index.html"), "utf8");
  const refs = [...index.matchAll(/(?:src|href)=["']([^"']+)["']/g)].map((match) => match[1]!);
  const assets = refs.filter((ref) => /\.(?:js|css)(?:\?|$)/.test(ref));
  expect(assets.length).toBeGreaterThan(0);
  for (const ref of assets) {
    expect(ref).toMatch(/^\.\//);
    expect(existsSync(resolve(dist, ref.split("?")[0]!))).toBe(true);
  }
  const chunks = readdirSync(join(dist, "assets")).filter((name) => name.endsWith(".js"));
  expect(chunks.length).toBeGreaterThan(1);
  for (const name of chunks) {
    const source = readFileSync(join(dist, "assets", name), "utf8");
    for (const match of source.matchAll(/(?:import\s*\(|from\s*)["']([^"']+\.js)["']/g)) {
      expect(match[1]).toMatch(/^\.\//);
      expect(existsSync(resolve(dist, "assets", match[1]!))).toBe(true);
    }
  }
});

for (const item of settings) {
  test(`Settings / ${item[0]}: sidebar and reload`, async ({ page }) => {
    const failures = errors(page);
    await boot(page, "1", item[1] === "permissions");
    await openSetting(page, item);
    await expect(page.locator(target(item))).toBeVisible();
    await page.reload();
    await expect(page.locator(target(item))).toBeVisible();
    expect(failures).toEqual([]);
  });

  test(`Settings / ${item[0]}: command palette`, async ({ page }) => {
    const failures = errors(page);
    await boot(page, "1", item[1] === "permissions");
    await openPaletteSetting(page, item);
    await expect(page.locator(target(item))).toBeVisible();
    expect(failures).toEqual([]);
  });
}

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

test("Goat2BrowserHost and V1BrowserTab load in a thread", async ({ page }) => {
  const failures = errors(page);
  await boot(page, "1NEM-1");
  await expect(page.locator("[data-browser-host-root]")).toBeAttached();
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
  await page.getByRole("button", { name: /^Browser/ }).first().click();
  await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();
  expect(failures).toEqual([]);
});

// Gate only requests made after the initial shell has loaded, keeping the fake host local.
async function gateChunks(page: Page, block: boolean) {
  // Perf-R6: the open palette's body is part of the shell, fetched by the idle preload (surfaces.ts
  // preloadDeferredSurfaces); these tests open Settings through the palette, so gate only after it is there.
  await expect.poll(() => page.evaluate(() => performance.getEntriesByType("resource").some((entry) => /\/OpenCommandPaletteDialog-[^/]+\.js/.test(entry.name)))).toBe(true);
  let release!: () => void;
  const gate = new Promise<void>((resolveGate) => { release = resolveGate; });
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

for (const item of settings) {
  test(`Settings / ${item[0]}: failed route chunk can recover`, async ({ page }) => {
    await boot(page, "1", item[1] === "permissions");
    const gate = await gateChunks(page, true);
    await openPaletteSetting(page, item);
    await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
    await expect(page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first()).toBeVisible();
    await gate.remove();
    await page.getByRole("button", { name: /retry|try again|reload/i }).first().click();
    await expect(page.locator(target(item))).toBeVisible();
  });
}

const transitions = [
  { name: "SettingsRouteContent", open: openSettings, selector: "[data-settings-nav]" },
  ...modes,
  { name: "NewBotDialog", open: async (page: Page) => { await page.getByRole("button", { name: "New bot", exact: true }).click(); }, selector: "[data-new-bot]" },
];

for (const transition of transitions) {
  test(`${transition.name}: delayed chunk shows Loading`, async ({ page }) => {
    await boot(page);
    const gate = await gateChunks(page, false);
    try {
      const opening = transition.open(page);
      await expect(page.getByRole("status").filter({ hasText: /^Loading/ }).first()).toBeVisible();
      expect(gate.requested.length).toBeGreaterThan(0);
      gate.release();
      await opening;
      await expect(page.locator(transition.selector)).toBeVisible();
    } finally { gate.release(); }
  });

  test(`${transition.name}: failed new chunk presents a recoverable error`, async ({ page }) => {
    await boot(page);
    const gate = await gateChunks(page, true);
    await transition.open(page);
    await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
    await expect(page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first()).toBeVisible();
    await gate.remove();
    await page.getByRole("button", { name: /retry|try again|reload/i }).first().click();
    await expect(page.locator(transition.selector)).toBeVisible();
  });
}

const nestedSettings = settings.filter((item) => ["appearance", "notifications", "keybindings", "integrations", "developer", "about"].includes(item[1]));
for (const item of nestedSettings) {
  test(`Settings / ${item[0]}: delayed nested chunk shows Loading`, async ({ page }) => {
    await boot(page);
    await openSettings(page);
    await expect(page.locator("[data-settings-nav]")).toBeVisible();
    const gate = await gateChunks(page, false);
    try {
      await page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click();
      await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
      await expect(page.getByRole("status").filter({ hasText: /^Loading/ }).first()).toBeVisible();
      gate.release();
      await expect(page.locator(target(item)).locator(":scope > *").first()).toBeVisible();
    } finally { gate.release(); }
  });

  test(`Settings / ${item[0]}: nested chunk failure can retry`, async ({ page }) => {
    await boot(page);
    await openSettings(page);
    await expect(page.locator("[data-settings-nav]")).toBeVisible();
    const gate = await gateChunks(page, true);
    await page.locator("[data-settings-nav]").getByRole("button", { name: item[0], exact: true }).click();
    await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
    await expect(page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first()).toBeVisible();
    await gate.remove();
    await page.getByRole("button", { name: /retry|try again|reload/i }).first().click();
    await expect(page.locator(target(item)).locator(":scope > *").first()).toBeVisible();
  });
}

async function prepareBrowser(page: Page) {
  await boot(page, "1NEM-1");
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
}

test("V1BrowserTab: delayed chunk shows Loading", async ({ page }) => {
  await prepareBrowser(page);
  const gate = await gateChunks(page, false);
  try {
    await page.getByRole("button", { name: /^Browser/ }).first().click();
    await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
    await expect(page.getByRole("status").filter({ hasText: /^Loading/ }).first()).toBeVisible();
    gate.release();
    await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();
  } finally { gate.release(); }
});

test("V1BrowserTab: failed chunk can retry", async ({ page }) => {
  await prepareBrowser(page);
  const gate = await gateChunks(page, true);
  await page.getByRole("button", { name: /^Browser/ }).first().click();
  await expect.poll(() => gate.requested.length).toBeGreaterThan(0);
  await expect(page.getByRole("alert").filter({ hasText: /error|went wrong|failed|could not be loaded/i }).first()).toBeVisible();
  await gate.remove();
  await page.getByRole("button", { name: /retry|try again|reload/i }).first().click();
  await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();
});
