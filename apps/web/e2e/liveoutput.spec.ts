// P3-R: a running command row streams its output when expanded: the host sends the row as a running item (item_started)
// with its live output (text_append command_output), and v1's CommandOutputPanel shows it, then the next chunk.
import { expect, test } from "@playwright/test";

test("expanding a running command row streams its live output", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-live-output");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("The sidebar flickers");
  // v1 groups the running turn's tools under "Running bun"; open the group, then the command's own row.
  await timeline.getByRole("button", { name: "Running bun", exact: true }).click();
  await timeline.getByRole("button", { name: "Running bun test sidebar.test.ts" }).click();
  await expect(timeline).toContainText("ok 1 sidebar keeps rows mounted");
  await expect(timeline).toContainText("ok 2 sidebar switches threads quickly");
  await page.screenshot({ path: "e2e/.results/liveoutput.png" });
});
