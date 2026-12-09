import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

// Part 5 (2026-12-10): a run stopped after editing files but before any assistant text keeps its changed-files card,
// drawn under its "Run interrupted" row (seam/components/chat/RunEndChangedFilesRow.tsx).
const threadId = "t-copy";
const runId = "stopped-run-edits";
const screenshots = join(homedir(), ".cache/goat2/scratch/part5/stopped-run-changed-files");
mkdirSync(screenshots, { recursive: true });
type FixtureHost = { world: { threads: Record<string, unknown> }; append: (thread: unknown, event: unknown) => void };

async function appendStoppedRun(page: Page) {
  await page.evaluate(async ({ threadId, runId }) => {
    const modulePath = "/src/host/fakeHost.ts";
    const { item } = await import(/* @vite-ignore */ modulePath);
    const fake = (window as unknown as { __goat2Fake: FixtureHost }).__goat2Fake;
    const thread = fake.world.threads[threadId];
    const at = new Date().toISOString();
    const append = (event: unknown) => fake.append(thread, event);
    append({ type: "input.accepted", inputId: "sr-input", from: { kind: "user" }, mode: "followup", text: "Rename the config loader", clientRequestId: "sr-input" });
    append({ type: "run.started", runId, inputIds: ["sr-input"], generation: 1, engineRef: null });
    append({ type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "sr-edit", at, { type: "file_change", fileName: "src/config/loader.ts", additions: 12, deletions: 4 }) });
    append({ type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "sr-edit-2", at, { type: "file_change", fileName: "src/config/index.ts", additions: 1, deletions: 1 }) });
    append({ type: "run.finished", runId, outcome: "interrupted", reason: "Stopped by you." });
  }, { threadId, runId });
}

for (const scheme of ["light", "dark"] as const) {
  test(`a run stopped before any assistant text keeps its changed files (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
    const timeline = page.locator(`[data-timeline="${threadId}"]`);
    await expect(timeline).toBeVisible();
    await appendStoppedRun(page);
    await expect(timeline).toContainText("Stopped by you.");
    const before = process.env.PART5_BEFORE === "1";
    const card = page.locator(`[data-changed-files-card="${runId}"]`);
    if (!before) {
      await expect(card).toHaveCount(1);
      await expect(timeline.locator('[data-timeline-row-kind="event"]').filter({ has: card })).toContainText("Stopped by you.");
      await expect(card).toContainText("2 files changed");
      await card.scrollIntoViewIfNeeded();
    } else {
      await expect(card).toHaveCount(0);
    }
    await page.screenshot({ path: join(screenshots, `${before ? "before" : "after"}-${scheme}.png`) });
  });
}

