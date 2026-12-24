// Owner report 2026-12-24: in Bot Chat a pull request link showed its card on hover and did nothing when clicked. Every
// link opens in the right panel of the conversation on screen, and where no panel can be shown it opens in a new tab (the
// system browser or another GOAT window on Desktop). Scene "link-parity" (src/host/demoLinkParity.ts).
import { expect, test, type BrowserContext, type Locator, type Page } from "@playwright/test";

const PR = "https://github.com/goat-si/goat/pull/7712";
const ISSUE = "https://github.com/goat-si/goat/issues/7688";
const WEB = "https://example.com/release-notes";
const OUTSIDE = "/Users/jun/Developer/codex/docs/native-sessions.md";

type Call = { readonly method: string; readonly arg: unknown };
const selectedTab = (page: Page) => page.getByRole("tablist", { name: "Panel tabs" }).locator('[role="tab"][aria-selected="true"]');
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __calls: Call[] }).__calls);

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

/** The desktop bridge's link and window calls, recorded (apps/desktop tests cover what they do). */
async function stubDesktop(page: Page) {
  await page.addInitScript(() => {
    const seen: Call[] = [];
    Object.assign(window, { __calls: seen });
    const record = (method: string, result: unknown) => (arg?: unknown) => { seen.push({ method, arg: arg ?? null }); return Promise.resolve(result); };
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: Object.freeze({
      platform: "darwin",
      revealWindow: () => Promise.resolve(),
      setNotificationBadge: () => Promise.resolve(),
      openExternal: record("openExternal", true),
      threadPopouts: Object.freeze({ open: record("open", { ok: true, focused: false }), close: record("close", { closed: true }), dock: record("dock", { closed: false }), list: () => Promise.resolve([]) }),
    }) });
  });
}

/** Pages outside the app answer from here: a test never leaves the machine. */
async function stubWeb(context: BrowserContext) {
  await context.route(/^https:\/\/(github\.com|example\.com)\//, (route) => route.fulfill({ contentType: "text/html", body: "<title>outside</title>" }));
}

const start = async (page: Page, path: string) => {
  await stubWeb(page.context());
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(path);
};

const link = (scope: Locator, href: string) => scope.locator('a[href="' + href + '"]').last();
const file = (scope: Locator, name: string) => scope.locator('[data-markdown-file-link$="' + name + '"]').last();

/** The click opens a new browser tab at an address holding `part`. */
async function expectNewTab(page: Page, target: Locator, part: string): Promise<Page> {
  const opened = page.context().waitForEvent("page", { timeout: 6000 });
  await target.click();
  const tab = await opened;
  await expect.poll(() => decodeURIComponent(tab.url())).toContain(part);
  return tab;
}

async function openBot(page: Page): Promise<Locator> {
  await start(page, "/?fake=link-parity");
  const chat = page.locator("[data-bot-chat-column]");
  await expect(link(chat, PR)).toBeVisible({ timeout: 40_000 });
  return chat;
}

async function openThread(page: Page): Promise<Locator> {
  await start(page, "/threads/t-links?fake=link-parity");
  const thread = page.locator('[data-timeline="t-links"]');
  await expect(link(thread, PR)).toBeVisible({ timeout: 40_000 });
  return thread;
}

async function openWorker(page: Page): Promise<Locator> {
  await openBot(page);
  await page.locator('[data-task="t-worker-links"]').click();
  const panel = page.locator("[data-worker-panel=t-worker-links], [data-worker-frame]").first();
  await expect(link(panel, PR)).toBeVisible();
  return panel;
}

async function expectPanelLinks(page: Page, scope: Locator) {
  await link(scope, PR).click();
  await expect(selectedTab(page)).toHaveAttribute("aria-label", /7712/);
}

for (const scheme of ["light", "dark"] as const) {
  test("a pull request link in Bot Chat opens in the right panel (" + scheme + ")", async ({ page }) => {
    const chat = await openBot(page);
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await shot(page, "bot-pr-link-before-click-" + scheme);
    await link(chat, PR).click();
    await expect(selectedTab(page)).toHaveAttribute("aria-label", /7712/);
    await expect(page.getByText("Keeps per-account provider model lists")).toBeVisible();
    await shot(page, "bot-pr-link-after-click-" + scheme);
    // Back returns to the bot's overview, and the same link opens the panel again.
    await page.getByRole("button", { name: "Back to Overview" }).click();
    await expect(page.locator('[data-task="t-worker-links"]')).toBeVisible();
    await expectPanelLinks(page, chat);
  });
}

test("a thread and its side chat open a pull request link in the right panel", async ({ page }) => {
  await expectPanelLinks(page, await openThread(page));
  await page.keyboard.press("ControlOrMeta+Slash");
  const side = page.locator("[data-side-chat-surface]");
  await expect(link(side, PR)).toBeVisible();
  await expectPanelLinks(page, side);
});

test("web: Bot Chat opens issues and web pages in a new tab, files in the panel", async ({ page }) => {
  const chat = await openBot(page);
  await expectNewTab(page, link(chat, ISSUE), ISSUE);
  await expectNewTab(page, link(chat, WEB), WEB);
  await file(chat, "format.ts").click();
  await expect(selectedTab(page)).toHaveAttribute("aria-label", /format\.ts/);
});

test("web: a worker's panel in Bot Chat opens its links in a new tab", async ({ page }) => {
  const worker = await openWorker(page);
  await expectNewTab(page, link(worker, PR), PR);
  await expectNewTab(page, link(worker, WEB), WEB);
  await expectNewTab(page, file(worker, "format.ts"), "surface=file");
  // Outside the workspace: the thread itself opens in the new tab, with the file in its panel.
  const tab = await expectNewTab(page, file(worker, "native-sessions.md"), "fake=link-parity");
  await expect(tab.locator("[data-files-surface]")).toContainText("The session id is read from the rollout file.", { timeout: 40_000 });
  await expect(worker).toBeVisible();
});

test("web: the thread beside a Bot Chat opens its links in a new tab and stays open", async ({ page }) => {
  await openBot(page);
  await page.getByRole("button", { name: "Split thread" }).click();
  await page.getByRole("dialog", { name: "Split thread" }).locator("button.goat2-modal-row").filter({ hasText: "Every kind of link" }).first().click();
  const pane = page.locator("[data-split-thread-pane]");
  await expect(link(pane, PR)).toBeVisible();
  await expectNewTab(page, link(pane, PR), PR);
  await expectNewTab(page, file(pane, "format.ts"), "surface=file");
  const tab = await expectNewTab(page, pane.locator("button[data-artifact-chip]").last(), "fake=link-parity");
  await expect(tab.locator("[data-right-panel-column] [data-artifact-viewer]")).toBeVisible({ timeout: 40_000 });
  await expect(pane).toBeVisible();
});

test("desktop: a popped-out thread opens its links outside its window", async ({ page }) => {
  await stubDesktop(page);
  await start(page, "/popout/thread/t-links?fake=link-parity");
  const popout = page.locator("[data-thread-popout]");
  await expect(link(popout, PR)).toBeVisible({ timeout: 40_000 });
  await link(popout, PR).click();
  await link(popout, WEB).click();
  await file(popout, "format.ts").click();
  await file(popout, "native-sessions.md").click();
  await popout.locator("button[data-artifact-chip]").last().click();
  await popout.locator('[data-markdown-thread-link="t-copy"]').last().click();
  await expect.poll(() => calls(page)).toEqual([
    { method: "openExternal", arg: PR },
    { method: "openExternal", arg: WEB },
    { method: "open", arg: { threadId: "t-links", machineId: null, surface: "file", environmentId: "goat2-local", targetPath: "src/lib/format.ts", line: 3 } },
    { method: "dock", arg: { threadId: "t-links", machineId: null, keepOpen: true, panelTab: expect.stringContaining(OUTSIDE) } },
    { method: "dock", arg: { threadId: "t-links", machineId: null, keepOpen: true, panelTab: expect.stringContaining("Sidebar flicker report") } },
    { method: "dock", arg: { threadId: "t-copy", machineId: null, keepOpen: true } },
  ]);
});

test("desktop: a worker's panel opens web links in the system browser and files in their own window", async ({ page }) => {
  await stubDesktop(page);
  const worker = await openWorker(page);
  await link(worker, PR).click();
  await link(worker, ISSUE).click();
  await file(worker, "format.ts").click();
  await expect.poll(() => calls(page)).toEqual([
    { method: "openExternal", arg: PR },
    { method: "openExternal", arg: ISSUE },
    { method: "open", arg: { threadId: "t-worker-links", machineId: null, surface: "file", environmentId: "goat2-local", targetPath: "src/lib/format.ts", line: 3 } },
  ]);
  // Outside the workspace: this window shows the thread with the file in its panel.
  await file(worker, "native-sessions.md").click();
  await expect(page.locator('[data-timeline="t-worker-links"]')).toBeVisible();
  await expect(page.locator("[data-files-surface]")).toContainText("The session id is read from the rollout file.");
});
