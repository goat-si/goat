// Owner report 2026-12-04: a steer into a running turn (from this window, another client or a child report) flashed a
// full-width "Queued ... Steer" banner over the composer for a moment before the message showed in the timeline. GOAT 1
// kept the message in the timeline with its small inline "Steer" marker (v1 useComposerSend.ts:1236-1238). This drives
// the demo host through the real host's steer lines with real gaps between them (input.accepted, then input.steering
// after a durable write, then input.delivered after the engine answers) and counts every DOM change that leaves a
// Queued banner in the page, so a one-frame flash is caught. Frames go to ~/.cache/goat2/scratch/steer_flash/.
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const QUEUE = '[aria-label="Collapse queued messages"], [aria-label="Expand queued messages"]';
const SHOTS = process.env.GOAT2_STEER_FLASH_SHOTS ?? join(homedir(), ".cache/goat2/scratch/steer_flash/after");

interface FakeWindow extends Window {
  __goat2Fake?: { opts: { startDelayMs: number; runStepMs: number } };
  __goat2FakeHost?: { world: { threads: Record<string, { lines: Array<{ type: string; runId?: string }> }> }; append: (t: unknown, ev: unknown) => void };
  __queuedSeen?: number;
}

async function watchQueue(page: Page) {
  await page.evaluate((selector) => {
    const w = window as FakeWindow;
    w.__queuedSeen = document.querySelector(selector) ? 1 : 0;
    new MutationObserver(() => { if (document.querySelector(selector)) w.__queuedSeen = (w.__queuedSeen ?? 0) + 1; })
      .observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
  }, QUEUE);
}

/** Append one line to the demo thread as the host would write it (the demo host publishes it at once). */
const hostWrites = (page: Page, threadId: string, ev: Record<string, unknown>) =>
  page.evaluate(([id, e]) => {
    const host = (window as FakeWindow).__goat2FakeHost!;
    const t = host.world.threads[id as string]!;
    const run = [...t.lines].reverse().find((l) => l.type === "run.started")?.runId;
    host.append(t, JSON.parse(JSON.stringify(e).replace('"$RUN"', JSON.stringify(run))));
  }, [threadId, ev] as const);

test.use({ channel: process.env.GOAT2_E2E_CHROME_CHANNEL ?? undefined });

test("a steer from another client shows once in the timeline with its Steer marker and never opens the Queued banner", async ({ page }) => {
  mkdirSync(SHOTS, { recursive: true });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  const timeline = page.locator('[data-timeline="t-copy"]');
  await expect(timeline).toBeVisible();
  await page.evaluate(() => Object.assign((window as FakeWindow).__goat2Fake!.opts, { startDelayMs: 0, runStepMs: 60_000 }));
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("Start a long run");
  await input.press("Enter");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();
  await page.waitForTimeout(300);
  await watchQueue(page);

  const text = "Steer from another client: also check mobile";
  const bubbles = timeline.locator('[data-timeline-row-kind="message"]', { hasText: text });
  const seen: Array<{ step: string; bubbles: number; markers: number; queue: number }> = [];
  const capture = async (step: string) => {
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));
    await page.screenshot({ path: join(SHOTS, step + ".png") });
    seen.push({ step, bubbles: await bubbles.count(), markers: await bubbles.locator("[data-user-message-intent=steer]").count(), queue: await page.locator(QUEUE).count() });
  };

  await hostWrites(page, "t-copy", { type: "input.accepted", inputId: "i-remote-steer", from: { kind: "user" }, mode: "steer", text, clientRequestId: "c-remote-steer" });
  await capture("1-accepted");
  await page.waitForTimeout(40);
  await hostWrites(page, "t-copy", { type: "input.steering", inputId: "i-remote-steer", runId: "$RUN" });
  await capture("2-steering");
  await page.waitForTimeout(150);
  await hostWrites(page, "t-copy", { type: "input.delivered", inputId: "i-remote-steer", runId: "$RUN", as: "steer", outcome: "accepted" });
  await capture("3-delivered");

  const queuedSeen = await page.evaluate(() => (window as FakeWindow).__queuedSeen ?? 0);
  console.log(JSON.stringify({ queuedSeen, seen }));
  expect(seen).toEqual([
    { step: "1-accepted", bubbles: 1, markers: 1, queue: 0 },
    { step: "2-steering", bubbles: 1, markers: 1, queue: 0 },
    { step: "3-delivered", bubbles: 1, markers: 1, queue: 0 },
  ]);
  expect(queuedSeen, "DOM changes that left a Queued banner in the page").toBe(0);
});

