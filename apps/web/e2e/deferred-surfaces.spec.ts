// Surfaces that load after the first frame (#7115), in light and dark: each opens and draws, none loses what the person is
// doing while its chunk is on the way, and one whose chunk fails says so with a retry. Also runs against a production
// build (vite preview with GOAT2_E2E_BASE_URL). DEFERRED_SHOT_DIR=<dir> keeps the pictures.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function shot(page: Page, name: string) {
  const dir = process.env.DEFERRED_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: dir + "/" + name + ".png" });
}

async function open(page: Page, scene: string, scheme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.goto("/?fake=" + scene);
  await expect(page.locator("[data-goat2-composer]").first()).toBeVisible({ timeout: 40_000 });
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
}

/** Answers every request for the module only once the returned function is called. */
async function hold(page: Page, module: RegExp) {
  let release!: () => void;
  const released = new Promise<void>((resolve) => { release = resolve; });
  await page.route(module, async (route) => { await released; await route.continue(); });
  return release;
}

type Thread = { card: Record<string, unknown>; lines: unknown[] };
type Fake = { world: { threads: Record<string, Thread> }; append(thread: Thread, event: Record<string, unknown>): void };

async function askApproval(page: Page, threadId: string, summary: string) {
  await page.evaluate(({ threadId, summary }) => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    const thread = fake.world.threads[threadId]!;
    const at = String(thread.card.updatedAt);
    fake.append(thread, { type: "request.opened", requestId: "a-1", runId: null, itemId: null, kind: "approval", summary, item: { id: "item-a-1", threadId, runId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "waiting", title: null, startedAt: at, completedAt: at, updatedAt: at, requestId: "a-1", type: "approval_request", requestKind: "command", prompt: summary, options: [{ decision: "decline", label: "Decline" }, { decision: "accept", label: "Approve" }] } });
  }, { threadId, summary });
}

let errors: string[] = [];
test.beforeEach(({ page }) => {
  errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
});

for (const scheme of ["light", "dark"] as const) {
  test("the needs-you panel arrives without taking the composer (" + scheme + ")", async ({ page }) => {
    const release = await hold(page, /\/dockPanels[-.]/);
    await open(page, "1NEM-1", scheme);
    const composer = page.locator("[data-goat2-composer]").first();
    const input = composer.locator('[role="textbox"]').first();
    await input.click();
    await page.keyboard.type("half a thought");
    await input.evaluate((node) => { (node as HTMLElement & { kept?: boolean }).kept = true; });
    await askApproval(page, "t-billing", "pnpm test:browser");
    await expect(composer.locator("[data-dock-defer]")).toBeVisible();
    await expect(composer).not.toContainText("pnpm test:browser");
    release();
    await expect(composer).toContainText("pnpm test:browser");
    await expect(composer.getByRole("button", { name: /Approve/ }).first()).toBeVisible();
    expect(await input.evaluate((node) => (node as HTMLElement & { kept?: boolean }).kept === true)).toBe(true);
    await expect(input).toHaveText("half a thought");
    await shot(page, "dock-" + scheme);
    expect(errors).toEqual([]);
  });

  test("a panel that did not load offers a retry (" + scheme + ")", async ({ page }) => {
    let offline = true;
    await page.route(/\/dockPanels[-.]/, (route) => (offline ? route.abort() : route.continue()));
    await open(page, "2R-1", scheme);
    const failed = page.locator('[data-composer-variant="bot"] [data-deferred-load-failed]');
    await expect(failed.first()).toBeVisible({ timeout: 15_000 });
    await shot(page, "dock-failed-" + scheme);
    offline = false;
    await failed.first().getByRole("button").click();
    await expect(page.locator('[data-composer-variant="bot"]')).toContainText("Merge PR #7712 into main?");
    await expect(failed).toHaveCount(0);
    expect(errors).toEqual([]);
  });

  test("an approval has its buttons again after a retry (" + scheme + ")", async ({ page }) => {
    let offline = true;
    await page.route(/\/dockPanels[-.]/, (route) => (offline ? route.abort() : route.continue()));
    await open(page, "1NEM-1", scheme);
    await askApproval(page, "t-billing", "pnpm test:browser");
    const composer = page.locator("[data-goat2-composer]").first();
    const failed = composer.locator("[data-deferred-load-failed]");
    await expect(failed).toHaveCount(1, { timeout: 15_000 });
    offline = false;
    await failed.getByRole("button").click();
    await expect(composer).toContainText("pnpm test:browser");
    for (const name of ["Decline", "Approve"]) await expect(composer.getByRole("button", { name, exact: true })).toBeVisible();
    expect(errors).toEqual([]);
  });

  test("thread details show the version control once it is there (" + scheme + ")", async ({ page }) => {
    const release = await hold(page, /\/V1GitActionsControl[-.]/);
    await open(page, "1NEM-1", scheme);
    const toggle = page.getByRole("button", { name: "Toggle thread details panel" });
    if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
    await expect(page.locator("[data-git-status-loading]")).toBeVisible();
    release();
    await expect(page.locator("[data-git-status-loading]")).toHaveCount(0);
    await expect(page.locator("[data-deferred-load-failed]")).toHaveCount(0);
    await shot(page, "details-" + scheme);
    expect(errors).toEqual([]);
  });
}
