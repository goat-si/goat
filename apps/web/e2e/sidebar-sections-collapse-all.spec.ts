// #7001: one button in the sections header folds or opens every top section, as do the command palette and
// Cmd+Option+G / Ctrl+Alt+G. The folds survive a reload and the projects' own folds stay as they are.
import { expect, test, type Page } from "@playwright/test";

const storageKey = "goat2:sidebar:top-sections:v1";
const stored = JSON.stringify({ hideInProjects: true, sections: [
  { id: "rel", title: "Release", collapsed: false, members: ["t-billing", "t-csv"] },
  { id: "ops", title: "Ops", collapsed: true, members: ["t-mem", "t-cron"] },
  { id: "docs", title: "Docs", collapsed: false, members: ["t-copy", "t-auth"] },
] });

async function open(page: Page, scheme: "light" | "dark") {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=sidebar-sections");
  await page.evaluate(([key, value]) => localStorage.setItem(key!, value!), [storageKey, stored]);
  await page.reload();
  // The first page of a run waits for Vite to compile the app.
  await page.locator("[data-sidebar-row]").first().waitFor({ timeout: 30_000 });
  if (!await page.locator('[data-sidebar-view="projects"]').count()) {
    await page.locator("[data-sidebar-organize-trigger]").first().click();
    await page.locator('[data-organize-section="group-by"]').click();
    await page.locator('[data-organize-group="project"]').click();
    await page.keyboard.press("Escape");
    await expect(page.locator('[data-organize-section="group-by"]')).toBeHidden();
  }
  await expect(page.locator("[data-top-section]")).toHaveCount(3);
  await settle(page);
}
/** Drops focus and hover, whose tooltips would cover the sections in the screenshots. */
async function settle(page: Page) {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(900, 800);
  await expect(page.locator('[data-slot="tooltip-popup"]')).toHaveCount(0);
}
const folds = (page: Page) => page.locator("[data-top-toggle]").evaluateAll(rows => rows.map(row => row.getAttribute("aria-expanded") !== "true"));
const projectFolds = (page: Page) => page.locator("[data-project-group-toggle]").evaluateAll(rows => rows.map(row => row.getAttribute("aria-expanded")));
const toggle = (page: Page) => page.locator("[data-top-toggle-all]");
const shot = (page: Page, name: string, width = 340) => page.screenshot({ path: test.info().outputPath(name + ".png"), clip: { x: 0, y: 0, width, height: 560 } });
const ALL = [true, true, true];
const NONE = [false, false, false];

for (const scheme of ["light", "dark"] as const) {
  test(scheme + ": the header button folds a partly folded list, keeps it over a reload and opens it again", async ({ page }) => {
    await open(page, scheme);
    const projects = await projectFolds(page);
    expect(await folds(page)).toEqual([false, true, false]);
    await shot(page, "sections-partly-folded-" + scheme);
    await toggle(page).hover();
    await expect(page.locator('[data-slot="tooltip-popup"]')).toContainText("Collapse all sections");
    await shot(page, "sections-tooltip-" + scheme, 600);
    await toggle(page).click();
    await expect.poll(() => folds(page)).toEqual(ALL);
    await expect(page.locator("[data-top-member]")).toHaveCount(0);
    expect(await projectFolds(page)).toEqual(projects);
    await page.reload();
    await expect(page.locator("[data-top-section]")).toHaveCount(3);
    expect(await folds(page)).toEqual(ALL);
    await expect(toggle(page)).toHaveAccessibleName("Expand all sections");
    await settle(page);
    await shot(page, "sections-all-folded-" + scheme);
    await toggle(page).focus();
    await page.keyboard.press("Enter");
    await expect.poll(() => folds(page)).toEqual(NONE);
    await expect(toggle(page)).toBeFocused();
    await settle(page);
    await shot(page, "sections-all-open-" + scheme);
  });
}

test("the shortcut toggles from the composer and rests while the sidebar is closed", async ({ page }) => {
  await open(page, "light");
  await page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]').click();
  await page.keyboard.press("ControlOrMeta+Alt+KeyG");
  await expect.poll(() => folds(page)).toEqual(ALL);
  await page.keyboard.press("ControlOrMeta+Alt+KeyG");
  await expect.poll(() => folds(page)).toEqual(NONE);
  const saved = () => page.evaluate(key => localStorage.getItem(key), storageKey);
  const before = await saved();
  // Ctrl+B is bold while the composer has focus.
  await settle(page);
  await page.keyboard.press("ControlOrMeta+KeyB");
  await expect(toggle(page)).toBeHidden();
  await page.keyboard.press("ControlOrMeta+Alt+KeyG");
  expect(await saved()).toBe(before);
});

test("the command palette offers both directions for a partly folded list", async ({ page }) => {
  await open(page, "light");
  const palette = page.locator("[data-command-palette]");
  const run = async (query: string, name: string) => {
    await page.keyboard.press("ControlOrMeta+KeyK");
    await palette.locator("input").first().fill(query);
    await palette.getByText(name, { exact: true }).click();
    await expect(palette).toHaveCount(0);
  };
  await page.keyboard.press("ControlOrMeta+KeyK");
  await palette.locator("input").first().fill("all sections");
  await expect(palette.getByText("Collapse all sections", { exact: true })).toBeVisible();
  await expect(palette.getByText("Expand all sections", { exact: true })).toBeVisible();
  await page.screenshot({ path: test.info().outputPath("sections-palette.png") });
  await page.keyboard.press("Escape");
  await expect(palette).toHaveCount(0);
  await run("expand all sections", "Expand all sections");
  await expect.poll(() => folds(page)).toEqual(NONE);
  await run("collapse all sections", "Collapse all sections");
  await expect.poll(() => folds(page)).toEqual(ALL);
});
