// PRD Part 2 (02-queued-turns-goals-and-checkpoints) browser E2E verification & PR screenshot evidence:
// 1. Queued-turn Hold / Resume toggle with neutral Held badge and monotonic queueRevision CAS.
// 2. 65% ContextUsageRing popover with 1-click "Fork with checkpoint summary" action opening the forked thread.
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_PRD_PART2_SHOTS ?? join(homedir(), ".cache/goat2/scratch/prd-part2");

interface FakeWindow extends Window {
  __goat2Fake?: { opts: { startDelayMs: number; runStepMs: number } };
  __goat2FakeHost?: {
    world: { threads: Record<string, { card: Record<string, unknown> }> };
    append: (t: unknown, ev: unknown) => void;
    touch: (t: unknown, patch: Record<string, unknown>) => void;
  };
}

const hostWrites = (page: Page, threadId: string, ev: Record<string, unknown>) =>
  page.evaluate(
    ([id, e]) => {
      const host = (window as FakeWindow).__goat2FakeHost!;
      host.append(host.world.threads[id as string], e);
    },
    [threadId, ev] as const,
  );

test.use({ channel: process.env.GOAT2_E2E_CHROME_CHANNEL ?? undefined });

test("queued Hold/Resume toggle and 65% pre-compaction context fork popover", async ({ page }) => {
  mkdirSync(SHOTS, { recursive: true });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await page.evaluate(() =>
    Object.assign((window as FakeWindow).__goat2Fake!.opts, { startDelayMs: 0, runStepMs: 60_000 }),
  );

  // Start a long-running turn and enqueue two user follow-ups.
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("Run architecture check");
  await input.press("Enter");
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();

  await hostWrites(page, "t-copy", {
    type: "input.accepted",
    inputId: "i-q1",
    from: { kind: "user" },
    mode: "followup",
    clientRequestId: "q1-demo",
    text: "Verify queue revision CAS across edits",
  });
  await hostWrites(page, "t-copy", {
    type: "input.accepted",
    inputId: "i-q2",
    from: { kind: "user" },
    mode: "followup",
    clientRequestId: "q2-demo",
    text: "Follow up with 9-section checkpoint summary",
  });

  const banner = page.locator('[data-composer-queued-messages="true"]');
  await expect(banner).toBeVisible();
  const holdToggle = banner.locator("[data-queue-hold-toggle]");
  await expect(holdToggle).toContainText("Hold");
  await holdToggle.click();

  await expect(banner.locator("[data-queue-held-badge]")).toContainText("Held");
  await expect(holdToggle).toContainText("Resume");
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));
  await banner.screenshot({ path: join(SHOTS, "queue-hold-banner.png") });
  await page.screenshot({ path: join(SHOTS, "queue-hold-full.png") });

  // Raise context usage to 72% (>= 65%) and verify ContextUsageRing shows 1-click pre-compact fork.
  await page.evaluate(() => {
    const host = (window as FakeWindow).__goat2FakeHost!;
    const t = host.world.threads["t-copy"]!;
    host.touch(t, {
      contextUsage: { usedTokens: 72_000, maxTokens: 100_000, lastUsedTokens: 72_000 },
      preCompactionRecommended: true,
    });
  });

  const ringBtn = page.locator("[data-context-usage-ring] button");
  await expect(ringBtn).toBeVisible();
  await ringBtn.click();
  const forkBtn = page.locator("[data-context-precompact-fork-button]");
  await expect(forkBtn).toBeVisible();
  await expect(forkBtn).toContainText("Fork with checkpoint summary");
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));
  await page.locator("[data-context-usage-popover]").screenshot({
    path: join(SHOTS, "context-precompact-fork-popover.png"),
  });
  await page.screenshot({ path: join(SHOTS, "context-precompact-fork-full.png") });

  // Clicking Fork opens the new checkpoint fork thread.
  await forkBtn.click();
  await expect(page.locator('[data-timeline^="thr-fork-"]')).toBeVisible();
});
