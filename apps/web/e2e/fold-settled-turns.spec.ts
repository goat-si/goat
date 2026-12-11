// Perf-R6a: the client subscribes with foldSettledTurns, so a settled turn's work stays on the host until its row opens.
import { expect, test, type Page } from "@playwright/test";

const sentFrames = (page: Page) => page.evaluate(() =>
  (window as unknown as { __goat2Fake: { received: Array<{ type: string; foldSettledTurns?: boolean; reqId?: string }> } }).__goat2Fake.received);

for (const scheme of ["light", "dark"] as const) {
  test(`a folded settled turn keeps its row and loads its work when opened (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto("/?fake=v1-minimap");
    const timeline = page.locator("[data-timeline]");
    await expect(timeline).toContainText("Can you add a test for the keyed rows?");
    const subscribes = (await sentFrames(page)).filter((frame) => frame.type === "subscribe_thread");
    expect(subscribes.length).toBeGreaterThan(0);
    expect(subscribes.every((frame) => frame.foldSettledTurns === true)).toBe(true);
    const fold = timeline.locator("button[aria-expanded]").filter({ hasText: /Worked for/ }).first();
    await expect(fold).toBeVisible();
    await expect(fold).toHaveAttribute("aria-expanded", "false");
    expect((await sentFrames(page)).filter((frame) => frame.type === "read_page")).toHaveLength(0);
    await page.waitForTimeout(500);
    await page.screenshot({ path: `e2e/.results/fold-settled-${scheme}-collapsed.png` });
    const rowsBefore = await timeline.locator("[data-timeline-row-kind]").count();
    await fold.click();
    await expect(fold).toHaveAttribute("aria-expanded", "true");
    await expect.poll(async () => (await sentFrames(page)).filter((frame) => frame.type === "read_page").length).toBeGreaterThan(0);
    await expect.poll(async () => timeline.locator("[data-timeline-row-kind]").count()).toBeGreaterThan(rowsBefore);
    await page.waitForTimeout(500);
    await page.screenshot({ path: `e2e/.results/fold-settled-${scheme}-expanded.png` });
  });
}
