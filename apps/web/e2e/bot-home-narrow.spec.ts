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
    // Modal: the rest of the app is inert (screen readers and focus cannot reach it).
    expect(await page.locator("[data-split-main]").evaluate((el) => el.closest("[inert]") !== null)).toBe(true);
    expect(await toggle.evaluate((el) => el.closest("[inert]") !== null)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`bot-home-768-sheet-${scheme}.png`) });
    // From a control without a tooltip: with one open, the first Escape closes the tooltip.
    await sheet.locator('[data-inspector-tab="activity"]').focus();
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
    await expect(toggle).toBeFocused();
    expect(await page.locator("[data-split-main]").evaluate((el) => el.closest("[inert]") === null)).toBe(true);
    // Clicking the panel toggle again (under the inert top bar) closes the sheet, as before.
    await toggle.click();
    await expect(sheet).toBeVisible();
    const box = (await toggle.boundingBox())!;
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect(sheet).toBeHidden();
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

test("a menu portalled out of the sheet keeps its own Tab and Escape", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Toggle right panel" }).click();
  const sheet = page.getByRole("dialog", { name: "Reviewer" });
  await expect(sheet).toBeVisible();
  await expect.poll(() => focusInSheet(page)).toBe(true);
  // What the app's menus do: base-ui popups mount in the shared popup root under body (src/popup/popupRoot.ts), which
  // must stay live while the sheet is open.
  await page.evaluate(() => {
    let root = document.querySelector<HTMLElement>("body > [data-v1-portal]");
    if (root === null) {
      root = document.createElement("div");
      root.setAttribute("data-v1-portal", "");
      document.body.append(root);
    }
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    menu.id = "portalled-menu";
    menu.innerHTML = '<button role="menuitem">One</button><button role="menuitem">Two</button>';
    menu.addEventListener("keydown", (event) => { if (event.key === "Escape") menu.remove(); });
    root.append(menu);
  });
  expect(await page.locator("#portalled-menu").evaluate((el) => el.closest("[inert]") === null)).toBe(true);
  await page.getByRole("menuitem", { name: "One" }).focus();
  await page.keyboard.press("Tab");
  await expect(page.getByRole("menuitem", { name: "Two" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("#portalled-menu")).toHaveCount(0);
  await expect(sheet).toBeVisible();
});

test("Shift+Tab from the sheet's first tab stop wraps to its last, also after picking the Library tab", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Toggle right panel" }).click();
  const sheet = page.getByRole("dialog", { name: "Reviewer" });
  await expect(sheet).toBeVisible();
  await sheet.getByRole("tab", { name: "Library" }).click();
  // The roving tablist leaves Activity at tabindex -1: the first real tab stop is whatever Tab reaches first.
  const firstStop = await page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[role="dialog"][data-right-panel-overlay="true"]')!;
    const stops = [...el.querySelectorAll<HTMLElement>("a[href], button:not([disabled]), input:not([disabled]), select, textarea, [tabindex]")]
      .filter((node) => node.tabIndex >= 0 && node.getClientRects().length > 0);
    stops[0]!.focus();
    return stops.length;
  });
  expect(firstStop).toBeGreaterThan(1);
  await page.keyboard.press("Shift+Tab");
  expect(await focusInSheet(page)).toBe(true);
  await page.keyboard.press("Tab");
  expect(await focusInSheet(page)).toBe(true);
});

test("at 768 px Rename chat closes the sheet and puts the keyboard in the name of the only chat", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=2R-1");
  await expect(page.locator("[data-bot-chat-tabs][data-solo]")).toBeAttached();
  await page.getByRole("button", { name: "Toggle right panel" }).click();
  const sheet = page.getByRole("dialog", { name: "Reviewer" });
  await sheet.locator('[data-inspector-tab="settings"]').click();
  await sheet.locator('[data-settings-row="rename-chat"]').click();
  await expect(sheet).toBeHidden();
  const name = page.locator('[data-bot-chat-tab="t-reviewer"] input');
  await expect(name).toBeFocused();
  // It stays: the focus the closing sheet gives back must not end the rename.
  await page.waitForTimeout(400);
  await expect(name).toBeFocused();
  await page.keyboard.type("Release review");
  await page.keyboard.press("Enter");
  await expect(page.locator('[data-bot-chat-tab="t-reviewer"]')).toHaveText("Release review");
});
