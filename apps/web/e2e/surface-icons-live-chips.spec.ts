import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["dark", "light"] as const) {
  test(`bespoke single-line surface icons, live 3-Use activity rows, and @phone/@computer picker (${scheme})`, async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    page.on("pageerror", (err) => consoleErrors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });

    await page.setViewportSize({ width: 1280, height: 820 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=v1-3use-chips");
    await expect
      .poll(() => page.evaluate(() => document.documentElement.classList.contains("dark")))
      .toBe(scheme === "dark");

    // 1. Expand the completed turn's work log to inspect the 3-Use rows inside goat_screen_run.
    const workGroupToggle = page
      .getByRole("button", { name: /updated environment preferences 3 times/i })
      .first();
    await expect(workGroupToggle).toBeVisible();
    await workGroupToggle.click();

    const browserRow = page
      .locator("[data-work-entry-id]")
      .filter({ has: page.locator('[data-screen-target-kind="tab"]') })
      .first();
    const computerRow = page
      .locator("[data-work-entry-id]")
      .filter({ has: page.locator('[data-screen-target-kind="app"]') })
      .first();
    const phoneRow = page
      .locator("[data-work-entry-id]")
      .filter({ has: page.locator('[data-screen-target-kind="phone"]') })
      .first();

    await expect(browserRow).toBeVisible();
    await expect(computerRow).toBeVisible();
    await expect(phoneRow).toBeVisible();

    // ZERO indented second-line meta strips while collapsed.
    await expect(page.locator("[data-screen-run-meta]")).toHaveCount(0);

    // Leading icon slot shows real site favicon (Browser), real app icon (Computer), and bespoke
    // fallback SVG (Phone when no real icon exists) — ZERO goat-horn GoatWordmark SVG on any row.
    await expect(browserRow.locator('svg[viewBox="2 2 20 20"]')).toHaveCount(0);
    const browserRealImg = browserRow.locator('img[data-surface-real-icon="browser"]');
    await expect(browserRealImg).toBeVisible();
    expect(
      await browserRealImg.evaluate((el) => (el as HTMLImageElement).naturalWidth),
    ).toBeGreaterThanOrEqual(16);
    await expect(browserRow).toContainText("github.com");
    await expect(browserRow).toContainText("Navigated");
    await expect(browserRow).toContainText("2 actions");
    await expect(browserRow).toContainText("1.2s");
    await expect(browserRow).not.toContainText("confirmed");

    await expect(computerRow.locator('svg[viewBox="2 2 20 20"]')).toHaveCount(0);
    const computerRealImg = computerRow.locator('img[data-surface-real-icon="computer"]');
    await expect(computerRealImg).toBeVisible();
    expect(
      await computerRealImg.evaluate((el) => (el as HTMLImageElement).naturalWidth),
    ).toBeGreaterThanOrEqual(16);
    await expect(computerRow).toContainText("Notes");
    await expect(computerRow).toContainText("Clicked");
    await expect(computerRow).toContainText("3 actions");
    await expect(computerRow).toContainText("890ms");
    await expect(computerRow).not.toContainText("confirmed");

    await expect(phoneRow.locator('svg[viewBox="2 2 20 20"]')).toHaveCount(0);
    await expect(phoneRow.locator("svg").first()).toHaveAttribute("data-surface-icon", "phone");
    await expect(phoneRow.locator('[data-surface-icon="phone"]')).toHaveCount(1);
    await expect(phoneRow).toContainText("GOAT Dev iPhone · Settings");
    await expect(phoneRow).toContainText("Tapping");
    await expect(phoneRow).toContainText("2 actions");
    await expect(phoneRow).toContainText("2.1s");
    await expect(phoneRow.locator("[data-screen-activity-live-dot]")).toHaveCount(1);

    // Every surface row stays strictly on ONE compact line aligned flush with sibling work rows.
    const siblingRow = page
      .locator("[data-work-entry-id]")
      .filter({ hasText: /Edited Sidebar\.tsx/i })
      .first();
    const siblingBox = await siblingRow.boundingBox();
    if (!siblingBox) throw new Error("Missing sibling row bounding box");

    for (const row of [browserRow, computerRow, phoneRow]) {
      const box = await row.boundingBox();
      if (!box) throw new Error("Missing surface row bounding box");
      expect(box.height).toBeLessThanOrEqual(36);
      expect(Math.abs(box.x - siblingBox.x)).toBeLessThanOrEqual(1);
      const inline = row.locator("[data-screen-run-inline]");
      const fontSize = await inline.evaluate((el) => parseFloat(getComputedStyle(el).fontSize));
      expect(fontSize).toBeGreaterThanOrEqual(12);
    }

    await saveShot(page, `3use-live-chips-${scheme}`);

    // Clicking a surface row header expands its per-call receipts, and clicking again collapses cleanly.
    const browserRowToggle = browserRow.locator('[role="button"]').first();
    await browserRowToggle.click();
    await expect(browserRow.locator("[data-screen-run-calls]")).toBeVisible();
    await expect(browserRow.locator("[data-screen-run-calls]")).toContainText("navigate_tab");
    await browserRowToggle.click();
    await expect(browserRow.locator("[data-screen-run-calls]")).toHaveCount(0);

    // 2. Composer @ mention picker shows Browser, Computer, and Phone with bespoke SVGs.
    const editor = page.locator('[data-chat-composer-form="true"] [contenteditable="true"]').first();
    await expect(editor).toBeVisible();
    await editor.click();
    await page.keyboard.type("@");

    const browserOpt = page.locator('[data-composer-item-id="capability_browser"]');
    const computerOpt = page.locator('[data-composer-item-id="capability_computer-use"]');
    const phoneOpt = page.locator('[data-composer-item-id="capability_phone"]');
    await expect(browserOpt).toBeVisible();
    await expect(computerOpt).toBeVisible();
    await expect(phoneOpt).toBeVisible();
    await expect(browserOpt.locator('[data-surface-icon="browser"]')).toHaveCount(1);
    await expect(computerOpt.locator('[data-surface-icon="computer"]')).toHaveCount(1);
    await expect(phoneOpt.locator('[data-surface-icon="phone"]')).toHaveCount(1);

    await saveShot(page, `composer-at-picker-${scheme}`);

    // Pick @Phone and @Computer and confirm inline bespoke chips appear inside the editor.
    await phoneOpt.click();
    await page.keyboard.type("@computer");
    await expect(computerOpt).toBeVisible();
    await computerOpt.click();

    await expect(page.locator('[data-capability-id="capability_phone"]')).toBeVisible();
    await expect(page.locator('[data-capability-id="capability_computer-use"]')).toBeVisible();
    await saveShot(page, `composer-chips-${scheme}`);

    // 3. Settings nav renders bespoke Computer Use & Devices icons cleanly.
    await page.goto("/?fake=settings-general");
    await expect(page.locator('[data-surface-icon="computer"]').first()).toBeVisible();
    await expect(page.locator('[data-surface-icon="phone"]').first()).toBeVisible();
    await saveShot(page, `settings-nav-icons-${scheme}`);

    expect(consoleErrors).toEqual([]);
  });
}
