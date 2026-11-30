// P3-R: an MCP app row (a tool whose result names a ui:// app) shows the app in v1's sandboxed frame, loaded through
// create_asset_url, its requests answered through mcp_app_request.
import { expect, test } from "@playwright/test";

test("an MCP app row loads the kept app into a sandboxed frame", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-mcp-app");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("The sidebar flickers");
  const frame = timeline.locator('iframe[title="billing app"]');
  await expect(frame).toHaveCount(1);
  await expect(frame).toHaveAttribute("sandbox", "allow-scripts allow-forms");
  await expect(frame.contentFrame().locator("#t")).toHaveText("Billing chart app");
  await page.screenshot({ path: "e2e/.results/mcpapp.png" });
});
