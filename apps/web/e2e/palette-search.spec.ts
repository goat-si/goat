import { expect, test } from "@playwright/test";

for (const [mode, shortcut, label] of [
  ["files", "KeyP", "Search files"],
  ["content", "Shift+KeyF", "Search workspace contents"],
] as const) {
  test(`open ${mode} directly and return to the command palette`, async ({ page }) => {
    await page.goto("/?fake=1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
    await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
    const modifier = await page.evaluate(() => navigator.platform.includes("Mac") ? "Meta" : "Control");
    await page.keyboard.press(`${modifier}+${shortcut}`);
    const palette = page.getByTestId("command-palette");
    await expect(palette).toHaveAttribute("data-palette-mode", mode);
    const search = palette.getByRole("combobox", { name: label });
    await expect(search).toBeFocused();
    await page.keyboard.type("onboarding");
    await expect(search).toHaveValue("onboarding");
    await page.keyboard.press("Escape");
    await expect(palette).toHaveAttribute("data-palette-mode", "command");
    await expect(palette.getByRole("combobox")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(palette).toBeHidden();
  });
}
