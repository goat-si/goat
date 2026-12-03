import { expect, test } from "@playwright/test";

test("opens a usable split thread and restores it after reload", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Split thread" }).click();
  const dialog = page.getByRole("dialog", { name: "Split thread" });
  const thread = dialog.locator("button").filter({ hasNotText: "×" }).first();
  const title = await thread.innerText();
  await thread.click();
  const pane = page.locator("[data-split-thread-pane]");
  await expect(pane).toBeVisible();
  await expect(pane).toContainText(title);
  await expect(pane.getByRole("textbox", { name: "Message" })).toBeVisible();
  await page.reload();
  await expect(pane).toBeVisible();
  await expect(pane).toContainText(title);
  await pane.getByRole("button", { name: "Close split thread" }).click();
  await expect(pane).toHaveCount(0);
});

test("opens the split as a narrow takeover and returns focus", async ({ page }) => {
  await page.setViewportSize({ width: 700, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Split thread" }).click();
  await page.getByRole("dialog", { name: "Split thread" }).locator("button").filter({ hasNotText: "×" }).first().click();
  await expect(page.locator("[data-split-panel] [data-split-thread-pane]")).toBeVisible();
  await expect(page.locator("[data-split-main]")).toHaveAttribute("inert", "");
  await expect(page.getByRole("separator", { name: "Resize thread pane" })).toHaveCount(0);
  await page.reload();
  await expect(page.locator("[data-split-panel] [data-split-thread-pane]")).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.locator("[data-split-thread-pane]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Split thread" })).toBeFocused();
});
