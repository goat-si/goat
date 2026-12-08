// UX audit R5 (docs/design/devlog/2026-12-07-ux-bug-audit.md): sidebar rows cut their titles to a few characters
// ("Revie…", "Fix flaky auth r…") beside status chips. Coordinator decision 2026-12-07: the title wins; in a narrow row the
// chip collapses to its dot or icon, keeping its name for screen readers and a tooltip. GOAT 1 always shows the word.
import { expect, test } from "@playwright/test";

for (const scheme of ["light", "dark"] as const) for (const width of [1440, 768]) {
  test(`${scheme} at ${width} px: bot rows show the whole name, Needs you collapses to its dot`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?fake=2R-1");
    const row = page.locator('[data-bot-row="reviewer"]');
    await expect(row).toBeVisible();
    const name = row.locator(".bh-row-name");
    await expect(name).toHaveText("Reviewer");
    expect(await name.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    const chip = row.locator('[data-chrome-chip="bot-needs-you"]');
    await expect(chip).toBeVisible();
    expect((await chip.boundingBox())!.width).toBeLessThanOrEqual(26);
    await expect(row).toHaveAccessibleName(/Needs you/);
    await page.screenshot({ path: test.info().outputPath(`bot-rows-${width}-${scheme}.png`), clip: { x: 0, y: 0, width: 300, height: 460 } });
    // The collapsed chip names its state with the app tooltip on hover.
    await chip.hover();
    await expect(page.locator('[data-slot="tooltip-popup"]')).toHaveText("Needs you");
  });
}

for (const scheme of ["light", "dark"] as const) test(`${scheme}: a thread row waiting on approval keeps its title; the word becomes its icon`, async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  const status = row.locator('[data-sidebar-row-status="approval"]');
  await expect(status).toBeVisible();
  expect((await status.boundingBox())!.width).toBeLessThanOrEqual(24);
  // The word stays for screen readers.
  await expect(status).toContainText("Approval");
  expect((await row.getByText("Fix flaky auth redirect test").boundingBox())!.width).toBeGreaterThanOrEqual(150);
  await page.screenshot({ path: test.info().outputPath(`thread-rows-1440-${scheme}.png`), clip: { x: 0, y: 0, width: 300, height: 460 } });
});
