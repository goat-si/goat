// P3-R: GOAT 2 reads and searches show v1's "Explored" summary, and Settings > General's v1 row (Tool calls in chat)
// switches the four tool-call visibility modes the lifted timeline applies (default Show all).
import { expect, test, type Page } from "@playwright/test";

const timeline = (page: Page) => page.locator("[data-timeline]");

async function open(page: Page, scene: string) {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=" + scene);
}

async function choose(page: Page, label: string) {
  await page.getByRole("combobox", { name: "Tool calls in chat" }).click();
  await page.getByRole("option", { name: label }).click();
  await expect(page.getByRole("combobox", { name: "Tool calls in chat" })).toContainText(label);
}

test("Explored summary by default; Hide all from Settings > General hides tool rows; Show all brings them back", async ({ page }) => {
  await open(page, "v1-toolcalls");
  await expect(timeline(page)).toContainText("Explored 2 files, 1 search");
  await expect(page.locator("[data-v1-undecodable]")).toHaveCount(0);

  await open(page, "settings-general");
  await expect(page.locator('[data-settings-page="general"]')).toContainText("Tool calls in chat");
  await expect(page.getByRole("combobox", { name: "Tool calls in chat" })).toContainText("Show all");
  await page.screenshot({ path: "e2e/.results/toolcalls-settings.png" });
  await choose(page, "Hide all");

  await open(page, "v1-toolcalls");
  await expect(timeline(page)).toContainText("The sidebar flickers");
  await expect(timeline(page)).not.toContainText("Explored");
  await page.screenshot({ path: "e2e/.results/toolcalls-hidden.png" });

  await open(page, "settings-general");
  await choose(page, "Show all");
  await open(page, "v1-toolcalls");
  await expect(timeline(page)).toContainText("Explored 2 files, 1 search");
  await page.screenshot({ path: "e2e/.results/toolcalls-shown.png" });
});
