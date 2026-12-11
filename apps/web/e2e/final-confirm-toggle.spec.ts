import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

// Settings > General and Settings > Bots & Channels > Final confirmation before external actions:
// default OFF, toggles cleanly to ON. UX_SHOT_DIR captures light and dark screenshots for both.
for (const scheme of ["light", "dark"] as const) {
  test(`final confirm toggle in General and Bot settings (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=1");
    await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();

    // 1. General Settings (thread default finalConfirm)
    await page.locator("[data-settings-nav]").getByRole("button", { name: "General", exact: true }).click();
    const generalToggle = page.getByRole("switch", { name: "Final confirmation before external actions" });
    await expect(generalToggle).toBeVisible();
    await expect(generalToggle).toHaveAttribute("aria-checked", "false");
    await generalToggle.scrollIntoViewIfNeeded();
    const dir = process.env.UX_SHOT_DIR;
    if (dir) {
      mkdirSync(dir, { recursive: true });
      await page.screenshot({ path: `${dir}/general-final-confirm-${scheme}.png` });
    }
    await generalToggle.click();
    await expect(generalToggle).toHaveAttribute("aria-checked", "true");

    // 2. Bot Settings (per-bot finalConfirm)
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Bots & Channels", exact: true }).click();
    await page.locator("[data-bot-row]").first().click();
    const botCard = page.locator('[data-bot-card="runtime-mode"]');
    await expect(botCard).toBeVisible();
    const botToggle = botCard.getByRole("switch", { name: "Final confirmation before external actions" });
    await expect(botToggle).toHaveAttribute("aria-checked", "false");
    await botCard.scrollIntoViewIfNeeded();
    if (dir) {
      await page.screenshot({ path: `${dir}/bot-final-confirm-${scheme}.png` });
    }
    await botToggle.click();
    await expect(botToggle).toHaveAttribute("aria-checked", "true");
  });
}
