import { expect, test } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";

for (const theme of ["light", "dark"] as const) test(`artifact filters and viewer actions in ${theme}`, async ({ page }) => {
  const destination = join(homedir(), ".cache/goat2/scratch/artifacts-ux");
  await page.emulateMedia({ colorScheme: theme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const sidebar = page.locator("[data-artifacts-sidebar]");
  await expect(sidebar).toContainText("Sidebar flicker report");
  await page.screenshot({ path: join(destination, `studio-${theme}.png`), animations: "disabled" });
  await sidebar.getByRole("button", { name: /Release checklist/ }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-title]")).toHaveText("Release checklist");
  await page.screenshot({ path: join(destination, `viewer-${theme}.png`), animations: "disabled" });
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.locator("[data-artifact-delete]").click();
  await expect(viewer.locator("[data-artifact-delete-confirm]")).toContainText("Release checklist");
  await page.screenshot({ path: join(destination, `rename-delete-${theme}.png`), animations: "disabled" });
});
