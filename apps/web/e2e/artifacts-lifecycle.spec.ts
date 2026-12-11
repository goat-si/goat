import { expect, test } from "@playwright/test";
import { readFile } from "node:fs/promises";

const SHOTS = "e2e/.results/artifacts-lifecycle";

test("filter popover is anchored, compact and restores focus on Escape", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const trigger = page.getByRole("button", { name: "Filters", exact: true });
  await trigger.click();
  const popup = page.locator('[data-slot="popover-popup"].artifact-filter-popover');
  await expect(popup).toBeVisible();
  expect((await popup.boundingBox())!.width).toBeLessThanOrEqual(260);
  await page.keyboard.press("Tab");
  await expect(popup.locator(":focus")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(popup).toBeHidden();
  await expect(trigger).toBeFocused();
});

test("viewer close is a named ghost icon matching the other actions", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const close = page.getByRole("button", { name: "Close artifact" });
  await expect(close).toHaveClass(/artifact-icon-action/);
  await expect(close.locator('svg[width="16"][height="16"]')).toBeVisible();
  await expect(close).toHaveAttribute("data-tooltip", "Close artifact");
});

test("compact kind chips use short labels", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.getByRole("button", { name: "Filters", exact: true }).click();
  const chips = page.locator("[data-artifact-kind-filter]");
  await expect(chips).toHaveText(["All", "HTML", "Markdown", "SVG", "Mermaid", "Chart", "Code"]);
  const tops = await chips.evaluateAll((items) => [...new Set(items.map((item) => item.getBoundingClientRect().top))]);
  expect(tops.length).toBeLessThanOrEqual(4);
});

test("row overflow icon stays within the selected row", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const row = page.locator(".artifact-list-select-row").filter({ hasText: "Release checklist" });
  await row.locator("[data-artifact-row]").click();
  const more = row.locator('[data-artifact-quick-trigger][aria-label="More"]');
  await expect(more.locator("svg")).toBeVisible();
  const bounds = await row.locator("[data-artifact-row]").boundingBox();
  const icon = await more.boundingBox();
  expect(icon!.x + icon!.width).toBeLessThanOrEqual(bounds!.x + bounds!.width);
});

test("viewer header exposes named actions and copy feedback", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" }).click();
  const header = page.locator(".artifact-viewer-title-row");
  for (const name of ["Star", "Copy source", "Download", "More"]) await expect(header.getByLabel(name, { exact: true })).toBeVisible();
  await header.getByLabel("Copy source", { exact: true }).click();
  await expect(header.getByLabel("Copied", { exact: true })).toBeVisible();
  await expect(header.getByRole("status")).toHaveText("Copied");
});

test("starred rows show an indicator and unstarred rows do not", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const row = page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" });
  await row.click();
  const viewer = page.locator("[data-artifact-viewer]");
  await viewer.locator("[data-artifact-star]").click();
  await expect(row.locator("[data-artifact-star-indicator]")).toBeVisible();
  await expect(page.locator("[data-artifact-row]").filter({ hasText: "Deploy flow" }).locator("[data-artifact-star-indicator]")).toHaveCount(0);
});

for (const theme of ["light", "dark"] as const) test(`artifact filters and viewer actions in ${theme}`, async ({ page }) => {
  await page.emulateMedia({ colorScheme: theme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const sidebar = page.locator("[data-artifacts-sidebar]");
  await expect(sidebar).toContainText("Sidebar flicker report");
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: `${SHOTS}-studio-${theme}.png`, animations: "disabled" });
  await sidebar.getByRole("button", { name: /Release checklist/ }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-title]")).toHaveText("Release checklist");
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: `${SHOTS}-viewer-${theme}.png`, animations: "disabled" });
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.getByRole("button", { name: "Rename", exact: true }).click();
  await expect(viewer.locator("[data-artifact-rename-input]")).toBeVisible();
  await viewer.locator(".artifact-actions-menu summary").click();
  await viewer.locator("[data-artifact-delete]").click();
  await expect(page.getByRole("alertdialog")).toContainText("Release checklist");
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: `${SHOTS}-rename-delete-${theme}.png`, animations: "disabled" });
});

for (const locale of ["ko", "ja"] as const) test(`Studio fits ${locale} text`, async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
  await page.evaluate((language) => { document.documentElement.lang = language; }, locale);
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator(".artifact-filter-trigger").click();
  const chips = page.locator("[data-artifact-kind-filter]");
  await expect(chips.first()).toHaveText(locale === "ko" ? "전체" : "すべて");
  const tops = await chips.evaluateAll((items) => [...new Set(items.map((item) => item.getBoundingClientRect().top))]);
  expect(tops.length).toBeLessThanOrEqual(4);
  const overflow = await page.locator("[data-artifacts-sidebar]").evaluate((sidebar) => [...sidebar.querySelectorAll("[data-artifact-kind-filter], [data-artifact-row]")].some((item) => item.getBoundingClientRect().right > sidebar.getBoundingClientRect().right || item.scrollWidth > item.clientWidth));
  expect(overflow).toBe(false);
  await page.mouse.move(1000, 800);
  await page.screenshot({ path: `${SHOTS}-fit-${locale}-light.png`, animations: "disabled" });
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
  await expect(page.getByRole("alertdialog")).toContainText("2");
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm", exact: true }).click();
  await expect(page.locator("[data-artifacts-count]")).toHaveText("2");
});

test("artifact rows offer quick actions", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const row = page.locator(".artifact-list-select-row").filter({ hasText: "Release checklist" });
  await row.hover();
  await expect(row.locator("[data-artifact-quick-actions]")).toBeVisible({ timeout: 3000 });
  await row.locator("[data-artifact-quick-trigger]").click();
  const menu = page.locator("[data-artifact-quick-menu]");
  await expect(menu.getByRole("button", { name: "Rename", exact: true })).toBeVisible();
  await menu.getByRole("button", { name: "Rename", exact: true }).click();
  await menu.getByRole("textbox", { name: "Rename" }).fill("Updated checklist");
  await menu.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator("[data-artifact-row]").filter({ hasText: "Updated checklist" })).toBeVisible();
});

test("the last row's menu opens fully visible, never clipped by the list", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const last = page.locator(".artifact-list-select-row").last();
  await last.hover();
  await last.locator("[data-artifact-quick-trigger]").click();
  await expect(page.locator("[data-artifact-quick-menu]").getByRole("button", { name: "Delete", exact: true })).toBeInViewport({ ratio: 1 });
});

test("kind chips filter and reset the Studio list", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.getByRole("button", { name: "Filters", exact: true }).click();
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
  await page.getByRole("button", { name: "Filters", exact: true }).click();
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

// A version written elsewhere while editing: one "Open latest" at a time (the header notice, then the conflict), and
// none once the latest text is on screen beside the draft.
test("an edit conflict offers one way to open the latest version", async ({ page }) => {
  await page.goto("/?fake=artifacts");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifact-row]").filter({ hasText: "Release checklist" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await viewer.locator('[data-artifact-tab="code"]').click();
  await viewer.locator("[data-artifact-edit]").click();
  await viewer.locator("[data-artifact-draft]").fill("# Release checklist\n\n- [ ] My edit\n");
  const artifactId = await viewer.getAttribute("data-artifact-id");
  await page.evaluate((id) => {
    const fake = (window as unknown as { __goat2Fake: { artifactsStore: { command(frame: Record<string, unknown>, origin: string): unknown } } }).__goat2Fake;
    fake.artifactsStore.command({ type: "artifact_update", clientRequestId: "elsewhere-1", artifactId: id, expectedVersion: 2, text: "# Release checklist\n\n- [x] Written elsewhere\n" }, location.origin);
  }, artifactId);
  const openLatest = viewer.getByRole("button", { name: "Open latest", exact: true });
  await expect(openLatest).toHaveCount(1);
  await viewer.locator("[data-artifact-save]").click();
  await expect(viewer.locator("[data-artifact-conflict]")).toBeVisible();
  await expect(openLatest).toHaveCount(1);
  await openLatest.click();
  await expect(viewer.locator("[data-artifact-latest]")).toContainText("Written elsewhere");
  await expect(openLatest).toHaveCount(0);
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
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press("ControlOrMeta+Alt+l");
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
