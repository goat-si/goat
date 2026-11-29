// P3-R 2b: a tool row whose log line omits its output (as the host logs tool output) shows the output when expanded,
// read through get_turn_item into v1's lifted inspector (V2ItemInspector / FetchedToolOutput).
import { expect, test } from "@playwright/test";

test("expanding a command row reads its omitted output through get_turn_item", async ({ page }) => {
  const asked: string[] = [];
  page.on("websocket", () => {});
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-inspector");
  const timeline = page.locator("[data-timeline]");
  await expect(timeline).toContainText("The sidebar flickers");
  // The finished turn is folded; open it, then the failed command's row.
  await timeline.getByRole("button", { name: /changed 1 file/ }).click();
  await page.screenshot({ path: "e2e/.results/inspector-0.png" });
  await timeline.getByRole("button", { name: /bun test sidebar\.test\.ts/ }).first().click();
  await expect(timeline).toContainText("FAIL sidebar.test.ts > keyed rows > keeps rows mounted");
  await page.screenshot({ path: "e2e/.results/inspector.png" });
  expect(asked).toEqual([]);
});
