// The 1Password accounts in Settings and the six digits of a machine check, drawn in Light and Dark.
import { expect, test, type Page } from "@playwright/test";
import path from "node:path";

const shotDir = process.env.GOAT2_SHOT_DIR;
const shoot = async (page: Page, name: string) => {
  if (shotDir) await page.screenshot({ path: path.join(shotDir, name + ".png") });
};

async function openSecrets(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  // The first Settings page of a run waits for the dev server to compile its chunk.
  const nav = page.locator("[data-settings-nav]");
  await expect(nav).toBeVisible({ timeout: 30_000 });
  await nav.getByRole("button", { name: /Secrets/ }).first().click();
}

for (const scheme of ["light", "dark"] as const) {
  test("1Password accounts are listed, used and edited (" + scheme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=1&demo=one-password");
    await openSecrets(page);
    const section = page.locator("[data-one-password-accounts]");
    await expect(section.locator("[data-one-password-account]")).toHaveCount(2);
    const work = section.locator('[data-one-password-account="work"]');
    await work.getByRole("button", { name: "Test" }).click();
    await expect(work.locator('[data-one-password-test="ok"]')).toBeVisible();
    await section.scrollIntoViewIfNeeded();
    await shoot(page, "web-one-password-" + scheme);

    await work.getByRole("button", { name: "Remove" }).click();
    await expect(work.locator("[data-one-password-uses]")).toContainText("search");
    await section.evaluate((element) => element.scrollIntoView({ block: "center" }));
    await shoot(page, "web-one-password-remove-" + scheme);
    await work.getByRole("button", { name: "Cancel" }).click();

    await section.getByRole("button", { name: "Add account" }).click();
    await expect(section.locator("[data-one-password-form]")).toBeVisible();
    await shoot(page, "web-one-password-add-" + scheme);
    // Nothing is cut off at the page's width.
    expect(await section.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
  });

  test("the digits of a machine check are shown until the person closes them (" + scheme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=1&demo=machine-check");
    const check = page.locator("[data-machine-check]");
    await expect(check.locator("[data-machine-check-code]")).toHaveText("482 913");
    await shoot(page, "web-machine-check-" + scheme);
    await check.getByRole("button", { name: "Close" }).click();
    await expect(check).toHaveCount(0);
  });
}
