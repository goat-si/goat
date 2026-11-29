// P3-R: v1's timeline minimap (lifted by lane F with MessagesTimeline) draws in a GOAT 2 thread: one strip per user
// message from two messages on (timelineMinimapGeometry.ts:2), and picking a strip jumps to that message.
import { expect, test } from "@playwright/test";

test("a thread with three turns shows three minimap strips; a strip jumps to its message", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 600 });
  await page.goto("/?fake=v1-minimap");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("Can you add a test for the keyed rows?");
  await expect(timeline.locator("[data-minimap-strip]")).toHaveCount(3);
  await page.waitForTimeout(1500);
  await page.screenshot({ path: "e2e/.results/minimap.png" });
  await timeline.locator("[data-minimap-strip]").first().click();
  await expect(timeline.locator('[data-timeline-row-kind="message"]').filter({ hasText: "The sidebar flickers when I switch threads quickly." })).toBeInViewport();
});

test("a thread with one user message shows no minimap", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 600 });
  await page.goto("/?fake=v1-toolcalls");
  await expect(page.locator("[data-timeline]")).toContainText("The sidebar flickers");
  await expect(page.locator("[data-timeline] [data-minimap-strip]")).toHaveCount(0);
});
