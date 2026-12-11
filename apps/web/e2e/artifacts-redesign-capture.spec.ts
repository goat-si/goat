import { test, expect } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";

for (const theme of ["light", "dark"] as const) test(`capture ${theme}`, async ({ page }) => {
  const dir = join(homedir(), ".cache/goat2/scratch/artifacts-ux2");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: theme });
  await page.goto("/?fake=artifacts");
  await expect(page.locator('[data-rail-dest="artifacts"] .artifact-rail-item')).toBeVisible();
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { artifactsStore: { seed: (input: unknown) => void } } }).__goat2Fake;
    fake.artifactsStore.seed({ machine: null, title: "Design notes", kind: "markdown", projectId: "api-server", createdAtMs: new Date(2026, 10, 28, 15, 40).getTime(), texts: ["# Design notes\n\nA concise record of the work.\n\n- Review the layout\n- Share the next steps"] });
  });
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifact-title]")).toHaveText("Design notes");
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: join(dir, `studio-${theme}.png`), animations: "disabled" });
  if (theme === "light") {
    await page.getByRole("button", { name: "Filters", exact: true }).click();
    await page.screenshot({ path: join(dir, "filter-popover-light.png"), animations: "disabled" });
    await page.getByRole("button", { name: "Filters", exact: true }).click();
  }
  await page.locator("[data-artifact-viewer] .artifact-actions-menu summary").click();
  await page.locator("[data-artifact-delete]").click();
  await expect(page.getByRole("alertdialog")).toBeVisible();
  await expect(page.getByRole("alertdialog")).toHaveCSS("opacity", "1");
  await page.screenshot({ path: join(dir, `delete-confirm-${theme}.png`) });
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  await page.evaluate(() => { document.documentElement.lang = "ko"; });
  await expect(page.getByRole("button", { name: "필터", exact: true })).toBeVisible();
  await page.screenshot({ path: join(dir, `studio-ko-${theme}.png`), animations: "disabled" });
  if (theme === "dark") {
    await page.evaluate(() => { document.documentElement.lang = "en"; });
    await page.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" }).click();
    await expect(page.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
    await expect(page.locator('iframe[data-artifact-frame][data-shown="true"]')).toBeVisible();
    await page.screenshot({ path: join(dir, "viewer-html-dark.png"), animations: "disabled" });
  }
});
