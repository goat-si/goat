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

test("bulk selection confirms one delete for selected artifacts", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifacts-select-mode]")).toBeVisible({ timeout: 3000 });
  await page.locator("[data-artifacts-select-mode]").click();
  await page.locator("[data-artifact-select]").nth(0).check();
  await page.locator("[data-artifact-select]").nth(1).check();
  await expect(page.locator("[data-artifacts-bulk-delete]")).toContainText("2");
  await page.locator("[data-artifacts-bulk-delete]").click();
  await expect(page.locator("[data-artifacts-bulk-confirm]")).toContainText("2");
  await page.locator("[data-artifacts-bulk-confirm]").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.locator("[data-artifacts-count]")).toHaveText("2");
});

test("artifact rows offer quick actions", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const row = page.locator(".artifact-list-select-row").filter({ hasText: "Release checklist" });
  await row.hover();
  await expect(row.locator("[data-artifact-quick-actions]")).toBeVisible({ timeout: 3000 });
  await row.locator("[data-artifact-quick-actions] summary").click();
  await expect(row.getByRole("button", { name: "Rename", exact: true })).toBeVisible();
  await row.getByRole("button", { name: "Rename", exact: true }).click();
  await row.getByRole("textbox", { name: "Rename" }).fill("Updated checklist");
  await row.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("[data-artifact-row]").filter({ hasText: "Updated checklist" })).toBeVisible();
});
