import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

// Settings > Computer use > Strict input guards (cuaStrictInputGuards, host default off): its own card,
// off by default (opt-in), and a person can turn it on. UX_SHOT_DIR saves a screenshot per color scheme.
for (const scheme of ["light", "dark"] as const) {
  test(`strict input guards card (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=1");
    await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Computer use", exact: true }).click();
    const card = page.locator("[data-cua-input-guards-card]");
    await expect(card).toBeVisible();
    const guards = card.getByRole("switch", { name: "Strict input guards" });
    await expect(guards).toHaveAttribute("aria-checked", "false");
    await expect(guards).toBeEnabled();
    await card.scrollIntoViewIfNeeded();
    const dir = process.env.UX_SHOT_DIR;
    if (dir) {
      mkdirSync(dir, { recursive: true });
      await page.screenshot({ path: `${dir}/strict-input-guards-${scheme}.png` });
    }
    await guards.click();
    await expect(guards).toHaveAttribute("aria-checked", "true");
  });
}

