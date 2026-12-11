import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["dark", "light"] as const) {
  test(`/clear, bot session reset, and bot memory reset dialog (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=2R-1");
    await expect
      .poll(() => page.evaluate(() => document.documentElement.classList.contains("dark")))
      .toBe(scheme === "dark");

    // 1. Select the idle GOAT bot so its composer is active and open Settings in Bot Inspector.
    await page.getByRole("list", { name: "Pinned bots" }).getByRole("button", { name: "GOAT", exact: true }).click();
    const settingsTab = page.locator('[data-inspector-tab="settings"]');
    await expect(settingsTab).toBeVisible();
    await settingsTab.click();
    await expect(page.locator('[data-settings-row="reset-session"]')).toBeVisible();
    await expect(page.locator('[data-settings-row="reset-memory"]')).toBeVisible();

    // 2. Type `/clear` in Bot composer -> slash menu offers `/clear`, submit appends hairline divider.
    const botEditor = page.getByRole("textbox").first();
    await expect(botEditor).toBeVisible();
    await botEditor.click();
    await page.keyboard.type("/clear");
    await expect(page.getByText("/clear", { exact: true }).first()).toBeVisible();
    await saveShot(page, `web-bot-clear-menu-${scheme}`);

    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    const botDivider = page.locator('[data-session-cleared-divider="bot_session_reset"]').first();
    await expect(botDivider).toBeVisible();

    // 3. Open Bot Memory Reset confirmation dialog -> verify explicit wipe vs keep explanation, screenshot, then confirm.
    await page.locator('[data-settings-row="reset-memory"]').click();
    const dialog = page.locator('[role="alertdialog"][data-reset-bot-memory-dialog]');
    await expect(dialog).toBeVisible();
    await expect(dialog).not.toContainText("{name}");
    await expect(dialog).toContainText("GOAT");
    await saveShot(page, `web-bot-reset-dialog-${scheme}`);

    // Confirm wipe and verify feedback.
    const confirmButton = dialog.locator("button").last();
    await confirmButton.click();
    await expect(dialog).toBeHidden();
    await expect(page.locator('[data-bot-inspector-reset-feedback="ok"]')).toBeVisible();

    // 4. Switch to regular Threads view -> select an existing thread, run `/clear`, verify hairline divider preserves history.
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /Fix flaky auth redirect test/ }).click();
    const threadEditor = page.getByRole("textbox").first();
    await expect(threadEditor).toBeVisible();
    await threadEditor.click();
    await page.keyboard.type("/clear");
    await expect(page.getByText("/clear", { exact: true }).first()).toBeVisible();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    const threadDivider = page.locator('[data-session-cleared-divider="user_clear"]').first();
    await expect(threadDivider).toBeVisible();
    await saveShot(page, `web-thread-clear-divider-${scheme}`);
  });
}
