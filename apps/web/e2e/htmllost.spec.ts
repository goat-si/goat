// P3-R: an html.render row whose engine lost the result (as Antigravity threads were logged before the host recovered
// pages: target input, output omitted, no outputMeta, no engine locator) is a plain tool row whose expanded output says
// it is not available, never a page frame and never a row left loading.
import { expect, test } from "@playwright/test";

test("a lost html.render row says its output is not available", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-html-lost");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("The sidebar flickers");
  await timeline.getByRole("button", { name: /rendered 1 HTML page/ }).click();
  await timeline.getByRole("button", { name: /Rendered an HTML page/ }).click();
  // Output an older run never kept is a calm muted line, not v1's red failure (owner P1 2026-12-01, seam OutputLoadError).
  await expect(timeline.locator("[data-output-not-kept]")).toHaveText("This run's output wasn't kept.");
  await expect(timeline.locator("[data-output-not-kept]")).toHaveClass(/text-muted-foreground/);
  await expect(timeline).not.toContainText("Couldn't load output");
  await expect(timeline).not.toContainText("Loading output");
  await expect(timeline.locator("iframe")).toHaveCount(0);
  await page.screenshot({ path: "e2e/.results/htmllost.png" });
});
