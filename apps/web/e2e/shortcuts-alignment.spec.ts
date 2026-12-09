import { expect, test } from "@playwright/test";

const MOD = process.platform === "darwin" ? "Meta" : "Control";

test("opens and toggles the Keyboard Shortcuts cheatsheet, navigates history, and jumps to Settings › Shortcuts", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();

  // Cmd/Ctrl+Shift+/ opens the Keyboard Shortcuts cheatsheet dialog.
  await page.keyboard.press(`${MOD}+Shift+Slash`);
  const cheatsheet = page.locator("[data-shortcuts-cheatsheet]");
  await expect(cheatsheet).toBeVisible();
  await expect(cheatsheet.locator('[data-cheatsheet-command="settings.open"]')).toBeVisible();
  await expect(cheatsheet.locator('[data-cheatsheet-command="navigation.back"]')).toBeVisible();
  await expect(cheatsheet.locator('[data-cheatsheet-command="chat.find"]')).toBeVisible();
  await expect(cheatsheet.locator('[data-cheatsheet-builtin="builtin.stopTurn"]')).toBeVisible();

  // Capture Light theme cheatsheet screenshot when requested.
  if (process.env.GOAT2_SHORTCUTS_SHOT_DIR) {
    await page.screenshot({
      path: `${process.env.GOAT2_SHORTCUTS_SHOT_DIR}/cheatsheet-light.png`,
      animations: "disabled",
    });
  }

  // Filtering narrows active rows and Escape clears search first, then closes dialog.
  const search = cheatsheet.getByRole("searchbox");
  await search.fill("Settings: Open");
  await expect(cheatsheet.locator('[data-cheatsheet-command="settings.open"]')).toBeVisible();
  await expect(cheatsheet.locator('[data-cheatsheet-command="diff.toggle"]')).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(search).toHaveValue("");
  await page.keyboard.press("Escape");
  await expect(cheatsheet).toHaveCount(0);

  // Re-open cheatsheet and click Customize in Settings -> Settings › Shortcuts.
  await page.keyboard.press(`${MOD}+Shift+Slash`);
  await expect(cheatsheet).toBeVisible();
  await cheatsheet.locator("[data-cheatsheet-customize]").click();
  await expect(cheatsheet).toHaveCount(0);
  await expect(page.locator('[data-settings-page="keybindings"]')).toBeVisible();
  await expect(page.locator("#keybinding-settings\\.open")).toBeVisible();
  await expect(page.locator("#keybinding-shortcuts\\.help")).toBeVisible();

  if (process.env.GOAT2_SHORTCUTS_SHOT_DIR) {
    await page.screenshot({
      path: `${process.env.GOAT2_SHORTCUTS_SHOT_DIR}/settings-shortcuts-light.png`,
      animations: "disabled",
    });
  }

  // Cmd/Ctrl+[ steps back to the thread, and Cmd/Ctrl+] steps forward back to Settings › Shortcuts.
  await page.keyboard.press(`${MOD}+BracketLeft`);
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press(`${MOD}+BracketRight`);
  await expect(page.locator('[data-settings-page="keybindings"]')).toBeVisible();
});

test("renders Keyboard Shortcuts cheatsheet and Settings › Shortcuts cleanly in Dark mode", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();

  await page.keyboard.press(`${MOD}+Shift+Slash`);
  const cheatsheet = page.locator("[data-shortcuts-cheatsheet]");
  await expect(cheatsheet).toBeVisible();
  if (process.env.GOAT2_SHORTCUTS_SHOT_DIR) {
    await page.screenshot({
      path: `${process.env.GOAT2_SHORTCUTS_SHOT_DIR}/cheatsheet-dark.png`,
      animations: "disabled",
    });
  }

  await cheatsheet.locator("[data-cheatsheet-customize]").click();
  await expect(page.locator('[data-settings-page="keybindings"]')).toBeVisible();
  await expect(page.locator("#keybinding-settings\\.open")).toBeVisible();
  await expect(page.locator("#keybinding-shortcuts\\.help")).toBeVisible();
  if (process.env.GOAT2_SHORTCUTS_SHOT_DIR) {
    await page.screenshot({
      path: `${process.env.GOAT2_SHORTCUTS_SHOT_DIR}/settings-shortcuts-dark.png`,
      animations: "disabled",
    });
  }
});
