import { expect, test } from "@playwright/test";
import { homedir } from "node:os";
import { mkdir } from "node:fs/promises";
import { join } from "node:path";

for (const scheme of ["light", "dark"] as const) {
  test(`memory v3 ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1440, height: 1500 });
    await page.goto("/?fake=memory");
    await expect(page.locator("[data-bot-row]").first()).toBeVisible();
    await page.keyboard.press("ControlOrMeta+,");
    await page.getByText("Memory & Storage", { exact: true }).first().click();
    await expect(page.locator("[data-memory-external-source]").first()).toBeVisible();
    await expect(page.locator('[data-memory-tree-group="people"]')).toBeVisible();
    await page.locator('[data-memory-file-item="work/research.md"]').click();
    const output = join(homedir(), ".cache", "goat2", "scratch", "memv3");
    await mkdir(output, { recursive: true });
    await page.screenshot({ path: join(output, `${scheme}.png`), fullPage: true });
  });
}
