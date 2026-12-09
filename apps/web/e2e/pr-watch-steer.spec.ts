// Owner report 2026-12-10: pull request watch updates (goat2-host-core core/pr_watch.rs) arrived as giant right-aligned
// "Steer" user bubbles with the agent's instructions and "(", the link and ")" on lines of their own. This drives the
// demo host through the real host's lines for such an update steered into a running turn (input.accepted from the
// system with a pr-watch: request id, input.steering, input.delivered, then the engine's echo of it) and proves it shows
// as one folded event row that opens to one link per pull request. Light and dark frames go to
// ~/.cache/goat2/scratch/pr_watch_steer/<GOAT2_PR_WATCH_SHOTS_TAG or "after">/.
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";

const SHOTS = join(homedir(), ".cache/goat2/scratch/pr_watch_steer", process.env.GOAT2_PR_WATCH_SHOTS_TAG ?? "after");
const url = (n: number) => `https://github.com/goat-si/goat/pull/${n}`;
const merged = (n: number) => `Pull request #${n} (${url(n)}) was merged, so GOAT stopped watching it.`;
const TEXT = `Updates on 4 pull requests GOAT is watching for you, oldest first:\n\n${[4833, 4844, 4849, 4854].map(merged).join("\n\n")}`;

interface FakeWindow extends Window {
  __goat2Fake?: { opts: { startDelayMs: number; runStepMs: number } };
  __goat2FakeHost?: { world: { threads: Record<string, { lines: Array<{ type: string; runId?: string; at?: string }> }> }; append: (t: unknown, ev: unknown) => void };
}

/** Append one line to the demo thread as the host would write it ("$RUN" is the running turn). */
const hostWrites = (page: Page, threadId: string, ev: Record<string, unknown>) =>
  page.evaluate(([id, e]) => {
    const host = (window as FakeWindow).__goat2FakeHost!;
    const t = host.world.threads[id as string]!;
    const run = [...t.lines].reverse().find((l) => l.type === "run.started")?.runId;
    host.append(t, JSON.parse(JSON.stringify(e).replaceAll('"$RUN"', JSON.stringify(run))));
  }, [threadId, ev] as const);

test.use({ channel: process.env.GOAT2_E2E_CHROME_CHANNEL ?? undefined });

for (const colorScheme of ["light", "dark"] as const) {
  test(`a pull request watch steer is one folded event row (${colorScheme})`, async ({ page }) => {
    mkdirSync(SHOTS, { recursive: true });
    await page.emulateMedia({ colorScheme });
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto("/?fake=1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
    const timeline = page.locator('[data-timeline="t-copy"]');
    await expect(timeline).toBeVisible();
    await page.evaluate(() => Object.assign((window as FakeWindow).__goat2Fake!.opts, { startDelayMs: 0, runStepMs: 60_000 }));
    const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
    await input.fill("Watch the open pull requests");
    await input.press("Enter");
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();

    const at = new Date().toISOString();
    await hostWrites(page, "t-copy", { type: "input.accepted", inputId: "i-pr-watch", from: { kind: "system" }, mode: "steer", text: TEXT, clientRequestId: "pr-watch:terminal:batch_1" });
    await hostWrites(page, "t-copy", { type: "input.steering", inputId: "i-pr-watch", runId: "$RUN" });
    await hostWrites(page, "t-copy", { type: "input.delivered", inputId: "i-pr-watch", runId: "$RUN", as: "steer", outcome: "accepted" });
    await hostWrites(page, "t-copy", {
      type: "item.completed", runId: "$RUN", engineLocator: null,
      item: { id: "echo-pr-watch", threadId: "t-copy", runId: "$RUN", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at, type: "user_message", messageId: "i-pr-watch", text: TEXT, attachments: [] },
    });
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(SHOTS, `${colorScheme}-collapsed.png`) });

    const row = timeline.locator("[data-pr-watch-wake]");
    await expect(row).toHaveCount(1);
    await expect(row).toContainText("4 PR updates · Merged #4833, #4844, #4849, #4854");
    await expect(timeline.locator('[data-timeline-row-kind="message"]', { hasText: "Updates on 4 pull requests" })).toHaveCount(0);
    await expect(timeline).not.toContainText("Look into each item");
    await row.getByRole("button").first().click();
    await expect(row.locator("[data-pr-watch-item]")).toHaveCount(4);
    await page.waitForTimeout(200);
    await page.screenshot({ path: join(SHOTS, `${colorScheme}-expanded.png`) });
    await expect(row.locator("[data-pr-watch-item] > div > a").first()).toHaveAttribute("href", url(4833));
    await expect(row).not.toContainText("https://");
  });
}
