// Owner report 2026-12-09: host wakes (a pull request watch update, a scheduled task) queued behind a running turn showed
// only Remove, so the person could not steer them in. This drives the demo host's queue with two system notices while a
// turn runs and checks each compact notice row offers Steer now (never Edit) next to Remove. The frame goes to
// ~/.cache/goat2/scratch/queue_steer/ (GOAT2_QUEUE_STEER_SHOTS overrides it).
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_QUEUE_STEER_SHOTS ?? join(homedir(), ".cache/goat2/scratch/queue_steer");

interface FakeWindow extends Window {
  __goat2Fake?: { opts: { startDelayMs: number; runStepMs: number } };
  __goat2FakeHost?: { world: { threads: Record<string, unknown> }; append: (t: unknown, ev: unknown) => void };
}

const hostWrites = (page: Page, threadId: string, ev: Record<string, unknown>) =>
  page.evaluate(([id, e]) => {
    const host = (window as FakeWindow).__goat2FakeHost!;
    host.append(host.world.threads[id as string], e);
  }, [threadId, ev] as const);

test.use({ channel: process.env.GOAT2_E2E_CHROME_CHANNEL ?? undefined });

test("queued system notices offer Steer now while a turn runs", async ({ page }) => {
  mkdirSync(SHOTS, { recursive: true });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await page.evaluate(() => Object.assign((window as FakeWindow).__goat2Fake!.opts, { startDelayMs: 0, runStepMs: 60_000 }));
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("Start a long run");
  await input.press("Enter");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();

  await hostWrites(page, "t-copy", {
    type: "input.accepted", inputId: "i-pr-watch", from: { kind: "system" }, mode: "followup", clientRequestId: "pr-watch:progress:demo",
    text: "Updates on 2 pull requests GOAT is watching for you, oldest first: #4741 checks passed; #4742 has a new review comment.",
  });
  await hostWrites(page, "t-copy", {
    type: "input.accepted", inputId: "i-schedule", from: { kind: "system" }, mode: "followup", clientRequestId: "fire_demo",
    text: "Check goat-si/goat Full CI run 48244085215",
  });

  const notices = page.locator('[data-queued-row-kind="system"]');
  await expect(notices).toHaveCount(2);
  for (const row of [notices.nth(0), notices.nth(1)]) {
    await expect(row.getByRole("button", { name: "Steer now" })).toBeVisible();
    await expect(row.getByRole("button", { name: "Delete queued message" })).toBeVisible();
    await expect(row.getByRole("button", { name: "Edit queued message" })).toHaveCount(0);
  }
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));
  await page.locator('[data-composer-queued-messages="true"]').screenshot({ path: join(SHOTS, "queued-system-steer.png") });
  await page.screenshot({ path: join(SHOTS, "queued-system-steer-full.png") });
  await notices.nth(0).getByRole("button", { name: "Steer now" }).click();
});
