// P3-R: an html-render row (the agent published a page with goat html.render) shows the page in v1's sandboxed frame,
// loaded through create_asset_url.
import { expect, test } from "@playwright/test";

test("an html-render row loads its page through create_asset_url into a sandboxed frame", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-html-render");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("The sidebar flickers");
  const frame = timeline.locator('iframe[title="Sidebar flicker report"]');
  await expect(frame).toHaveCount(1);
  await expect(frame).toHaveAttribute("sandbox", "allow-scripts allow-forms");
  await expect(frame.contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await page.screenshot({ path: "e2e/.results/htmlrender.png" });
});
