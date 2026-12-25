import { expect, test } from "@playwright/test";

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

test("a single artifact has no tab strip and closing it shows the library", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Fleet load dashboard" }).click();
  await expect(page.locator("[data-artifact-viewer]")).toBeVisible();
  await expect(page.locator("[data-artifacts-page-panel] [data-right-panel-tabbar]")).toHaveCount(0);
  await page.getByRole("button", { name: "Close artifact" }).click();
  await expect(page.locator("[data-artifacts-library] [data-artifact-row]")).toHaveCount(4);
});

// Owner 2026-12-11: a plain click in the list shows that artifact in place of the open one (one calm header, no tab
// strip); Cmd/Ctrl-click opens it in another tab.
test("a plain click replaces the open artifact and Cmd/Ctrl-click opens a new tab", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Fleet load dashboard" }).click();
  await expect(page.locator("[data-artifact-viewer]")).toBeVisible();
  const tabbar = page.locator("[data-artifacts-page-panel] [data-right-panel-tabbar]");
  const title = page.locator("[data-artifact-viewer] [data-artifact-title]");
  for (const name of ["Release checklist", "Deploy flow"]) {
    await page.locator("[data-artifact-row]").filter({ hasText: name }).click();
    await expect(title).toHaveText(name);
    await expect(tabbar).toHaveCount(0);
  }
  await page.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" }).click({ modifiers: ["ControlOrMeta"] });
  await expect(title).toHaveText("Sidebar flicker report");
  await expect(tabbar).toHaveCount(1);
  await expect(tabbar.getByRole("tab")).toHaveCount(2);
});

// Opening an artifact moves focus into the panel; it lands on the content, so a mouse click leaves no focus ring on the
// version picker and the keyboard continues from the artifact itself.
test("opening an artifact from the list focuses its content, not the version picker", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Fleet load dashboard" }).click();
  await expect(page.locator("[data-artifact-title]")).toHaveText("Fleet load dashboard");
  await page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" }).click();
  await expect(page.locator("[data-artifact-title]")).toHaveText("Release checklist");
  await expect(page.locator("[data-artifact-viewer] [data-artifact-body]")).toBeFocused();
  await expect(page.locator("[data-artifact-version-picker]")).not.toBeFocused();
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
