import { expect, test } from "@playwright/test";
import { homedir } from "node:os";
import { join } from "node:path";
import { readFile } from "node:fs/promises";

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
  await viewer.getByRole("button", { name: "Rename", exact: true }).click();
  await expect(viewer.locator("[data-artifact-rename-input]")).toBeVisible();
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

test("kind chips filter and reset the Studio list", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator('[data-artifact-kind-filter="markdown"]')).toBeVisible({ timeout: 3000 });
  await page.locator('[data-artifact-kind-filter="markdown"]').click();
  await expect(page.locator("[data-artifact-row]")).toHaveCount(1);
  await page.getByRole("button", { name: "Reset filters" }).click();
  await expect(page.locator("[data-artifact-row]")).toHaveCount(4);
});

test("sort orders artifacts across projects on each machine", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const local = page.locator('[data-artifact-machine-group="local"]');
  await expect(local.locator("[data-artifact-row]").first()).toContainText("Deploy flow");
  await page.getByRole("combobox", { name: "Sort by" }).selectOption("title");
  await expect(local.locator("[data-artifact-row]").first()).toContainText("Deploy flow");
  await expect(local.locator("[data-artifact-row]").nth(1)).toContainText("Release checklist");
});

test("viewer saves a new version and confirms workspace overwrite", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await viewer.locator('[data-artifact-tab="code"]').click();
  await viewer.locator("[data-artifact-edit]").click();
  await viewer.locator("[data-artifact-draft]").fill("<html><body>Edited</body></html>");
  await viewer.locator("[data-artifact-save]").click();
  await expect(viewer.locator("[data-artifact-version-picker]")).toHaveValue("4");
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.locator("[data-artifact-save-workspace]").click();
  await viewer.getByRole("button", { name: "Save", exact: true }).click();
  await expect(viewer.locator("[data-artifact-notice]")).toContainText("Saved to");
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.locator("[data-artifact-save-workspace]").click();
  await viewer.getByRole("button", { name: "Save", exact: true }).click();
  await expect(viewer.getByRole("alert")).toContainText("already exists");
  await viewer.getByRole("button", { name: "Overwrite", exact: true }).click();
  await expect(viewer.locator("[data-artifact-notice]")).toContainText("Saved to");
});

test("revision opens the source composer with an untrusted artifact reference", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.locator("[data-artifact-revise]").click();
  await expect(page.locator('[data-slot="composer-shell"]')).toContainText("untrusted data");
  await expect(page.locator('[data-slot="composer-shell"]')).toContainText("Sidebar flicker report");
});

test("exports the rendered diagram to PNG", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Deploy flow" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-body] svg").last()).toBeVisible();
  await viewer.locator(".artifact-actions-menu summary").click();
  const download = page.waitForEvent("download", { timeout: 8000 });
  await viewer.locator("[data-artifact-export-png]").click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/\.png$/);
  const png = await readFile((await file.path())!);
  expect(png.subarray(0, 8).toString("hex")).toBe("89504e470d0a1a0a");
  expect(png.readUInt32BE(16)).toBeGreaterThan(0);
  expect(png.readUInt32BE(20)).toBeGreaterThan(0);
});

test("exports a rendered chart to PNG", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await expect(page.locator('[data-rail-dest="artifacts"] .artifact-rail-item')).toBeVisible();
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { artifactsStore: { seed: (input: unknown) => void } } }).__goat2Fake;
    fake.artifactsStore.seed({ machine: null, title: "Chart export", kind: "chart_json", projectId: "api-server", createdAtMs: Date.now(), texts: [JSON.stringify({ type: "bar", title: "Chart", labels: ["A", "B"], values: [2, 4] })] });
  });
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Chart export" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator('[data-chart-json] svg[role="img"]')).toBeVisible();
  await viewer.locator(".artifact-actions-menu summary").click();
  const download = page.waitForEvent("download", { timeout: 8000 });
  await viewer.locator("[data-artifact-export-png]").click();
  const png = await readFile((await (await download).path())!);
  expect(png.subarray(0, 8).toString("hex")).toBe("89504e470d0a1a0a");
});

test("command palette opens the Artifacts studio", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?fake=artifacts");
  await expect(page.locator('[data-rail-dest="artifacts"] .artifact-rail-item')).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByTestId("command-palette");
  await expect(palette).toBeVisible();
  await palette.getByRole("combobox").fill("Artifacts: Open Studio");
  await expect(palette.getByText("Artifacts: Open Studio")).toBeVisible({ timeout: 3000 });
  await palette.getByText("Artifacts: Open Studio").click();
  await expect(page.locator("[data-artifacts-sidebar]")).toBeVisible();
  expect(errors).toEqual([]);
});

test("command palette renames the open artifact", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" }).click();
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByTestId("command-palette");
  await expect(palette).toBeVisible();
  await palette.getByRole("combobox").fill("Artifacts: Rename");
  await expect(palette.getByText("Artifacts: Rename")).toBeVisible({ timeout: 3000 });
  await palette.getByText("Artifacts: Rename").click();
  await expect(page.locator("[data-artifact-rename-input]")).toBeVisible();
});

test("opens Artifacts with the shortcut outside text inputs", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await expect(page.locator('[data-rail-dest="artifacts"] .artifact-rail-item')).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Shift+a");
  await expect(page.locator("[data-artifacts-sidebar]")).toBeVisible({ timeout: 3000 });
});

test("keeps the composer shortcut when the composer has focus", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  const composer = page.locator('[data-slot="composer-shell"]');
  const input = composer.locator('textarea, [contenteditable="true"]').first();
  await expect(input).toBeVisible();
  await input.focus();
  await page.keyboard.press("ControlOrMeta+Shift+a");
  await expect(page.locator("[data-artifacts-sidebar]")).toHaveCount(0);
  await expect(composer.locator('[data-composer-shortcut~="composer.mode"]')).toHaveAttribute("aria-expanded", "true");
});
