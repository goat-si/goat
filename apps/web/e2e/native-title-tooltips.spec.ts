// Native title tooltips replaced by the app tooltip (HintTooltip): the Usage "Not set up" row, the thread window's
// terminal drawer and right panel toggles. Light/Dark screenshots for the PR, no native title left on these controls.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out", "native-title-tooltips");
mkdirSync(out, { recursive: true });

async function open(page: Page, theme: "light" | "dark", fake: string) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
  await page.goto(`/?fake=${fake}`);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
}

async function hoverHint(page: Page, trigger: Locator, hint: string | RegExp, shot: string) {
  await expect(trigger).toBeVisible();
  await expect(trigger).not.toHaveAttribute("title", /.*/u);
  await trigger.hover();
  const popup = page.locator("[data-slot='tooltip-popup'], [role='tooltip']").filter({ hasText: hint }).first();
  await expect(popup).toBeVisible();
  const box = await trigger.boundingBox();
  const pop = await popup.boundingBox();
  if (!box || !pop) throw new Error("tooltip geometry missing");
  const x = Math.max(0, Math.min(box.x, pop.x) - 120);
  const y = Math.max(0, Math.min(box.y, pop.y) - 60);
  const right = Math.min(1280, Math.max(box.x + box.width, pop.x + pop.width) + 40);
  await page.screenshot({ path: join(out, shot), clip: { x, y, width: right - x, height: 220 } });
  // Leave no fading popup behind for the next shot.
  await page.mouse.move(640, 500);
  await expect(page.locator("[data-slot='tooltip-popup'], [role='tooltip']")).toHaveCount(0);
}

for (const theme of ["light", "dark"] as const) {
  test(`thread window toggles use the app tooltip (${theme})`, async ({ page }) => {
    await open(page, theme, "1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
    await hoverHint(page, page.locator("[data-terminal-drawer-toggle]").first(), /terminal drawer/u, `terminal-${theme}.png`);
    await hoverHint(page, page.locator("[data-right-panel-toggle]").first(), "Toggle right panel", `right-panel-${theme}.png`);
  });

  test(`usage Not set up row uses the app tooltip (${theme})`, async ({ page }) => {
    await open(page, theme, "1");
    await page.locator("[data-rail-dest='usage'] [role='button']").first().click();
    await expect(page.locator("[data-goat2-usage]")).toBeVisible();
    await hoverHint(page, page.locator("[data-usage-nav-not-set-up]"), /Not set up on any machine/u, `usage-not-set-up-${theme}.png`);
  });
}
