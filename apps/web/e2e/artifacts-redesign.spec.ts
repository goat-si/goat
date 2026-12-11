import { expect, test } from "@playwright/test";

test("compact sidebar keeps filters in a popover and resets their badge", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const sidebar = page.locator("[data-artifacts-sidebar]");
  const first = sidebar.locator("[data-artifact-row]").first();
  await expect(first).toBeVisible();
  const sidebarBounds = await sidebar.boundingBox();
  const rowBounds = await first.boundingBox();
  expect(rowBounds!.y - sidebarBounds!.y).toBeLessThanOrEqual(88);
  const filter = sidebar.getByRole("button", { name: "Filters", exact: true });
  await filter.click();
  const popover = sidebar.locator(".artifact-filter-popover");
  const popoverBounds = await popover.boundingBox();
  expect(popoverBounds!.x).toBeGreaterThanOrEqual(sidebarBounds!.x);
  expect(popoverBounds!.x + popoverBounds!.width).toBeLessThanOrEqual(sidebarBounds!.x + sidebarBounds!.width);
  await sidebar.locator('[data-artifact-kind-filter="markdown"]').click();
  await expect(filter.locator("[data-artifact-filter-badge]")).toBeVisible();
  await sidebar.getByRole("button", { name: "Reset filters" }).click();
  await expect(filter.locator("[data-artifact-filter-badge]")).toHaveCount(0);
  await expect(sidebar.locator("[data-artifact-row]")).toHaveCount(4);
});

test("markdown preview uses a centered readable column", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" }).click();
  const body = page.locator("[data-artifact-body]");
  const column = body.locator("[data-artifact-text]");
  await expect(column).toBeVisible();
  const bodyBox = await body.boundingBox();
  const columnBox = await column.boundingBox();
  expect(columnBox!.width).toBeLessThanOrEqual(760);
  expect(Math.abs((columnBox!.x - bodyBox!.x) - (bodyBox!.x + bodyBox!.width - columnBox!.x - columnBox!.width))).toBeLessThan(4);
});

test("opens the most recently updated artifact when entering Studio", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText("Fleet load dashboard");
});

test("a single artifact has no tab strip and closing it shows recent artifacts", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifact-viewer]")).toBeVisible();
  await expect(page.locator("[data-artifacts-page-panel] [data-right-panel-tabbar]")).toHaveCount(0);
  await page.getByRole("button", { name: "Close artifact" }).click();
  await expect(page.locator("[data-artifacts-recent]")).toBeVisible();
  await expect(page.locator("[data-artifacts-recent] button")).toHaveCount(4);
});

test("bulk delete uses the destructive confirmation and cancelling keeps the artifacts", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifacts-select-mode]").click();
  await page.locator("[data-artifact-select]").first().check();
  await page.locator("[data-artifacts-bulk-delete]").click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("Files saved to the project will remain");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator("[data-artifact-row]")).toHaveCount(4);
});

test("row delete also uses the destructive confirmation", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const row = page.locator(".artifact-list-select-row").filter({ hasText: "Release checklist" });
  await row.hover();
  await row.locator("summary").click();
  await row.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("alertdialog")).toContainText("Release checklist");
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  await expect(row).toBeVisible();
});

for (const theme of ["light", "dark"] as const) test(`Studio uses the well surface in ${theme}`, async ({ page }) => {
  await page.emulateMedia({ colorScheme: theme });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const colors = await page.locator("[data-artifacts-page-row]").evaluate((element) => {
    const probe = document.createElement("div");
    probe.style.background = "var(--surface-well)";
    element.append(probe);
    const result = [getComputedStyle(element).backgroundColor, getComputedStyle(probe).backgroundColor];
    probe.remove();
    return result;
  });
  expect(colors[0]).toBe(colors[1]);
});
