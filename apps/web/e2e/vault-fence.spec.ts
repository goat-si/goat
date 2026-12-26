// The switch of the Vault fence in Settings, off and on, drawn in Light and Dark.
import { expect, test, type Page } from "@playwright/test";
import path from "node:path";

const shotDir = process.env.GOAT2_SHOT_DIR;
const shoot = async (page: Page, name: string) => {
  if (shotDir) await page.screenshot({ path: path.join(shotDir, name + ".png"), animations: "disabled" });
};

for (const scheme of ["light", "dark"] as const) {
  test("a person turns the Vault fence on and sees what runs without it (" + scheme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=1&demo=vault-fence");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    // The first Settings page of a run waits for the dev server to compile its chunk.
    const nav = page.locator("[data-settings-nav]");
    await expect(nav).toBeVisible({ timeout: 30_000 });
    await nav.getByRole("button", { name: /Secrets/ }).first().click();
    const card = page.locator("[data-vault-fence]");
    const toggle = card.getByRole("switch");
    await expect(toggle).toHaveAttribute("aria-checked", "false");
    await expect(card.locator("[data-vault-fence-count]")).toHaveCount(0);
    await shoot(page, "web-vault-fence-off-" + scheme);

    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-checked", "true");
    await expect(card.locator("[data-vault-fence-count]")).toContainText("2");
    await expect(card.locator("[data-vault-fence-gaps]")).toContainText("Review the docs");
    await card.locator("summary").click();
    await shoot(page, "web-vault-fence-on-" + scheme);
    // Nothing is cut off at the page's width.
    expect(await card.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
  });
}
