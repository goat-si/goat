import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out", "help-global-rules-problem-report");
mkdirSync(out, { recursive: true });

async function setTheme(page: Page, theme: "light" | "dark") {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.locator(`[data-rail-account-theme="${theme}"]`).click();
  await page.keyboard.press("Escape");
}

for (const theme of ["light", "dark"] as const) {
  test(`Global Instructions, Help & Capabilities, and Report a Problem (${theme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 920 });
    await page.goto("/?fake=memory");

    // 1. Switch theme via RailAccountMenu
    await setTheme(page, theme);

    // 2. Open Settings › General › Global Instructions
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    const card = page.locator("[data-global-instructions-card]");
    await expect(card).toBeVisible();
    await card.scrollIntoViewIfNeeded();
    const input = page.locator("[data-global-instructions-input]");
    await expect(input).toBeVisible();
    await expect(page.locator("[data-global-instructions-count]")).toContainText("2,500");
    await page.screenshot({ path: join(out, `global-instructions-${theme}.png`) });

    // Edit & save Global Instructions
    await input.fill("Execute requested lookups and edits directly instead of stopping at a plan.");
    await page.locator("[data-global-instructions-save]").click();
    await expect(page.locator("[data-global-instructions-saved]")).toBeVisible();

    // 3. Open Help & Capabilities from bottom-left account menu
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.locator('[data-rail-account-action="help"]').click();
    const helpDialog = page.locator("[data-help-docs-dialog]");
    await expect(helpDialog).toBeVisible();
    await page.locator('[data-help-topic="connecting-computers"]').click();
    await expect(helpDialog).toContainText("no SSH setup needed");
    await page.screenshot({ path: join(out, `help-docs-${theme}.png`) });

    // Short-viewport scroll & footer reachability regression check (1100x420)
    await page.setViewportSize({ width: 1100, height: 420 });
    const footerBox = await page.locator("[data-help-docs-open-report]").boundingBox();
    expect(footerBox).not.toBeNull();
    expect((footerBox?.y ?? 999) + (footerBox?.height ?? 0)).toBeLessThanOrEqual(420);
    const bodyScrollable = await page.locator("[data-help-docs-body]").evaluate((el) => el.scrollHeight > el.clientHeight);
    expect(bodyScrollable).toBe(true);
    await page.setViewportSize({ width: 1440, height: 920 });

    // 4. Open Report a Problem directly from Help dialog and inspect bundle preview
    await page.locator("[data-help-docs-open-report]").click();
    const reportDialog = page.locator("[data-report-problem-dialog]");
    await expect(reportDialog).toBeVisible();
    await page.locator("[data-report-summary]").fill("GOAT Bot announced a plan instead of editing the file.");
    await page.locator("[data-report-preview-toggle]").click();
    await expect(page.locator("[data-report-preview]")).toBeVisible();
    await page.screenshot({ path: join(out, `report-problem-${theme}.png`) });

    // Live preview refresh regression check: switching category updates open JSON preview
    await page.locator('[data-report-preview-format="json"]').click();
    await expect(page.locator("[data-report-preview]")).toContainText('"category": "broken"');
    await page.locator('[data-report-category="other"]').click();
    await expect(page.locator("[data-report-preview]")).toContainText('"category": "other"');

    // Close cleanly with Escape
    await page.keyboard.press("Escape");
    await expect(reportDialog).toBeHidden();
  });
}
