import { expect, test } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";

const destination = join(homedir(), ".cache/goat2/scratch/artifacts-ux3");

for (const theme of ["light", "dark"] as const) test(`polish evidence in ${theme}`, async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: theme });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.getByRole("button", { name: "Close artifact" })).toBeVisible();
  await expect(page.frameLocator("[data-artifact-frame]").locator("body")).toContainText("Served by Mac Studio");
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: join(destination, `studio-${theme}.png`), animations: "disabled" });
  await page.getByRole("button", { name: "Filters", exact: true }).click();
  await expect(page.locator(".artifact-filter-popover")).toBeVisible();
  await expect(page.locator(".artifact-filter-popover")).toHaveCSS("opacity", "1");
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: join(destination, `filter-popover-${theme}.png`), animations: "disabled" });
  await page.keyboard.press("Escape");
  if (theme === "light") {
    await page.locator("[data-artifact-viewer] .artifact-actions-menu summary").click();
    await page.locator("[data-artifact-delete]").click();
    await expect(page.getByRole("alertdialog")).toBeVisible();
    await expect(page.getByRole("alertdialog")).toContainText("Versions: 1");
    await page.getByRole("alertdialog").evaluate(async (node) => { await Promise.all(node.getAnimations({ subtree: true }).map((animation) => animation.finished)); });
    await page.screenshot({ path: join(destination, "delete-confirm-light.png"), animations: "disabled" });
    await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  }
  await page.getByRole("button", { name: "Close artifact" }).click();
  await expect(page.locator("[data-artifacts-recent]")).toBeVisible();
  await page.screenshot({ path: join(destination, `recent-${theme}.png`), animations: "disabled" });
  {
    await page.locator("[data-artifacts-select-mode]").click();
    const boxes = page.locator("[data-artifact-select]");
    for (let i = 0; i < await boxes.count(); i++) await boxes.nth(i).check();
    await page.locator("[data-artifacts-bulk-delete]").click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
    await expect(page.locator("[data-artifacts-well-empty]")).toBeVisible();
    await page.locator("[data-artifacts-select-mode]").click();
    await page.mouse.move(1000, 800);
    await page.screenshot({ path: join(destination, `empty-${theme}.png`), animations: "disabled" });
  }
});

test("Korean studio evidence", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/?fake=artifacts");
  await page.evaluate(() => { document.documentElement.lang = "ko"; });
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifacts-sidebar]")).toContainText("아티팩트");
  await expect(page.frameLocator("[data-artifact-frame]").locator("body")).toContainText("Served by Mac Studio");
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: join(destination, "studio-ko-light.png"), animations: "disabled" });
});
