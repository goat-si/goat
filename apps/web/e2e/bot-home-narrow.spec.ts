// UX audit R13 (docs/design/devlog/2026-12-07-ux-bug-audit.md): at 768 px with the sidebar and the inspector both open,
// bot home's chat shrank to about 200 px (bot names vanished, "Submit answer" overlapped the composer icons). Coordinator
// decision 2026-12-07: below ~1024 px, or wherever docking would leave the chat under 480 px, the inspector opens as an
// overlay sheet (a modal dialog: focus inside, Tab stays inside, Esc closes and gives focus back).
import { expect, test, type Page } from "@playwright/test";

const chatWidth = async (page: Page) => (await page.locator("[data-split-main]").boundingBox())?.width ?? 0;
const focusInSheet = (page: Page) => page.evaluate(() => document.querySelector('[role="dialog"][data-right-panel-overlay="true"]')?.contains(document.activeElement) === true);

for (const scheme of ["light", "dark"] as const) {
  test(`${scheme}: at 768 px the inspector is a sheet over a chat at least 480 px wide`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 768, height: 900 });
    await page.goto("/?fake=2R-1");
    await expect(page.getByText("Choose an option above")).toBeVisible();
    expect(await chatWidth(page)).toBeGreaterThanOrEqual(480);
    await expect(page.locator('[data-bot-inspector="reviewer"]')).toBeHidden();
    await page.screenshot({ path: test.info().outputPath(`bot-home-768-${scheme}.png`) });

    const toggle = page.getByRole("button", { name: "Toggle right panel" });
    await toggle.click();
    const sheet = page.getByRole("dialog", { name: "Reviewer" });
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveAttribute("aria-modal", "true");
    await expect.poll(() => focusInSheet(page)).toBe(true);
    for (let i = 0; i < 24; i++) {
      await page.keyboard.press(i % 5 === 4 ? "Shift+Tab" : "Tab");
      expect(await focusInSheet(page)).toBe(true);
    }
    // The chat under the sheet keeps its width.
    expect(await chatWidth(page)).toBeGreaterThanOrEqual(480);
    await page.screenshot({ path: test.info().outputPath(`bot-home-768-sheet-${scheme}.png`) });
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
    await expect(toggle).toBeFocused();
  });
}

test("at 1024 px with the sidebar open the inspector is a sheet, since docking would leave the chat under 480 px", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 900 });
  await page.goto("/?fake=2R-1");
  await expect(page.getByText("Choose an option above")).toBeVisible();
  expect(await chatWidth(page)).toBeGreaterThanOrEqual(480);
  await expect(page.locator('[data-bot-inspector="reviewer"]')).toBeHidden();
  await page.screenshot({ path: test.info().outputPath("bot-home-1024.png") });
});

test("at 1280 px the inspector stays docked beside a chat at least 480 px wide", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/?fake=2R-1");
  await expect(page.locator('[data-bot-inspector="reviewer"]')).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Reviewer" })).toHaveCount(0);
  expect(await chatWidth(page)).toBeGreaterThanOrEqual(480);
  await page.screenshot({ path: test.info().outputPath("bot-home-1280.png") });
});
