// Lane SQ: a send with no active run starts right away and never renders in the Queued banner, also right after Stop
// and after a finished run; a send while a run is active still queues. The demo host stands in for the real host's
// start window (permit + engine start) with startDelayMs, stamping input.accepted startsRun as goat2-host does.
import { expect, test, type Page } from "@playwright/test";

interface SendIdleWindow extends Window {
  __goat2Fake?: { opts: { startDelayMs: number; runStepMs: number }; world: { threads: Record<string, { lines: Array<{ type: string }> }> } };
  __queuedSeen?: number;
}

const QUEUE = '[aria-label="Collapse queued messages"], [aria-label="Expand queued messages"]';

async function openThread(page: Page, threadId = "t-copy") {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  await expect(page.locator(`[data-timeline="${threadId}"]`)).toBeVisible();
}

/** Count every DOM change that leaves a Queued banner in the page, so even a one-frame flash is caught. */
async function watchQueue(page: Page) {
  await page.evaluate((selector) => {
    const w = window as SendIdleWindow;
    w.__queuedSeen = document.querySelector(selector) ? 1 : 0;
    new MutationObserver(() => { if (document.querySelector(selector)) w.__queuedSeen = (w.__queuedSeen ?? 0) + 1; })
      .observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
  }, QUEUE);
}
const queuedSeen = (page: Page) => page.evaluate(() => (window as SendIdleWindow).__queuedSeen ?? 0);
const setFake = (page: Page, o: { startDelayMs?: number; runStepMs?: number }) =>
  page.evaluate((v) => Object.assign((window as SendIdleWindow).__goat2Fake!.opts, v), o);
/** The demo host has no active run on the thread (every run.started has its run.finished). */
const idle = (page: Page, id: string) =>
  page.evaluate((t) => {
    const lines = (window as SendIdleWindow).__goat2Fake!.world.threads[t]!.lines;
    return lines.filter((l) => l.type === "run.started").length === lines.filter((l) => l.type === "run.finished").length;
  }, id);
const runsStarted = (page: Page, id: string) =>
  page.evaluate((t) => (window as SendIdleWindow).__goat2Fake!.world.threads[t]!.lines.filter((l) => l.type === "run.started").length, id);

test("send when idle: no Queued banner frame for an idle send, a send right after Stop, or after a finished run", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  const timeline = page.locator('[data-timeline="t-copy"]');
  await setFake(page, { startDelayMs: 900, runStepMs: 400 });
  await watchQueue(page);

  // 1. Idle send: shown at once in the timeline (Working), before the host's run.started, never queued.
  const before = await runsStarted(page, "t-copy");
  await input.fill("idle send");
  await input.press("Enter");
  await expect(timeline).toContainText("idle send", { timeout: 400 });
  expect(await runsStarted(page, "t-copy"), "still inside the start window").toBe(before);
  await expect.poll(() => runsStarted(page, "t-copy")).toBe(before + 1);
  await expect(timeline).toContainText("Demo host: no engine is connected here");
  expect(await queuedSeen(page)).toBe(0);

  // 2. After a finished run: the same.
  await expect.poll(() => idle(page, "t-copy")).toBe(true);
  await input.fill("after a finished run");
  await input.press("Enter");
  await expect(timeline).toContainText("after a finished run", { timeout: 400 });
  await expect.poll(() => runsStarted(page, "t-copy")).toBe(before + 2);
  expect(await queuedSeen(page)).toBe(0);

  // 3. Right after Stop: a long run, Stop, send at once.
  await expect.poll(() => idle(page, "t-copy")).toBe(true);
  await setFake(page, { startDelayMs: 0, runStepMs: 60_000 });
  await input.fill("long run");
  await input.press("Enter");
  await expect.poll(() => runsStarted(page, "t-copy")).toBe(before + 3);
  expect(await idle(page, "t-copy"), "the long run is active").toBe(false);
  const stop = page.getByRole("button", { name: "Stop" });
  await expect(stop).toBeVisible();
  await setFake(page, { startDelayMs: 900, runStepMs: 400 });
  await stop.click();
  await input.fill("right after stop");
  await input.press("Enter");
  await expect(timeline).toContainText("right after stop", { timeout: 400 });
  await expect.poll(() => runsStarted(page, "t-copy")).toBe(before + 4);
  expect(await queuedSeen(page)).toBe(0);
  expect(errors).toEqual([]);
});

test("a send while a run is active still shows the Queued banner", async ({ page }) => {
  await openThread(page);
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await setFake(page, { startDelayMs: 0, runStepMs: 60_000 });
  await input.fill("first");
  await input.press("Enter");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
  await input.fill("waits behind it");
  await input.press("Enter");
  await expect(page.locator(QUEUE)).toHaveCount(1);
});
