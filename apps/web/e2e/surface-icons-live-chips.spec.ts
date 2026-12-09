import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["dark", "light"] as const) {
  test(`bespoke surface icons, live 3-Use activity chips, and @phone/@computer picker (${scheme})`, async ({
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

    // 1. Expand the completed turn's work log to inspect the 3-Use Activity Chips inside goat_screen_run rows.
    const workGroupToggle = page
      .getByRole("button", { name: /updated environment preferences 3 times/i })
      .first();
    await expect(workGroupToggle).toBeVisible();
    await workGroupToggle.click();

    const browserChip = page.locator('[data-screen-target-kind="tab"]').first();
    const computerChip = page.locator('[data-screen-target-kind="app"]').first();
    const phoneChip = page.locator('[data-screen-target-kind="phone"]').first();

    await expect(browserChip).toBeVisible();
    await expect(computerChip).toBeVisible();
    await expect(phoneChip).toBeVisible();

    await expect(browserChip).toContainText("github.com");
    await expect(browserChip).toContainText("Navigated");
    await expect(browserChip.locator('[data-surface-icon="browser"]')).toHaveCount(1);

    await expect(computerChip).toContainText("Notes");
    await expect(computerChip).toContainText("Clicked");
    await expect(computerChip.locator('[data-surface-icon="computer"]')).toHaveCount(1);

    await expect(phoneChip).toContainText("GOAT Dev iPhone · Settings");
    await expect(phoneChip).toContainText("Tapping");
    await expect(phoneChip.locator('[data-surface-icon="phone"]')).toHaveCount(1);
    await expect(phoneChip.locator("[data-screen-activity-live-dot]")).toHaveCount(1);

    // Typography floor check (>= 12px on all 3 chips).
    for (const chip of [browserChip, computerChip, phoneChip]) {
      const fontSize = await chip.evaluate((el) => parseFloat(getComputedStyle(el).fontSize));
      expect(fontSize).toBeGreaterThanOrEqual(12);
    }

    await saveShot(page, `3use-live-chips-${scheme}`);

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
