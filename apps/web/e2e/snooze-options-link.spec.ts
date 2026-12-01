// The custom snooze dialog's "Edit snooze options" opens General settings at its snooze section, as v1's router
// scrolls a navigation's hash target into view (P5-U fix forward after Neon's snooze presets wiring 9e11500b1cf).
import { expect, test } from "@playwright/test";

test("Edit snooze options opens General settings scrolled to the snooze options", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date("2026-11-28T15:41:00+09:00"));
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await page.getByRole("menuitem", { name: "Custom…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Edit snooze options" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const section = page.locator("#snooze-options");
  await expect(section).toBeInViewport({ ratio: 0.5 });
});


test("an added snooze option is saved on the host and the row menu offers it", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date("2026-11-28T15:41:00+09:00"));
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"]').first();
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await expect(page.getByRole("menuitem", { name: /30 minutes/ })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Custom…" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Edit snooze options" }).click();
  // v1's next candidate after the five defaults is "In 30 minutes" (SnoozePresetsSettings.tsx:67-82).
  await page.locator("#snooze-options").getByRole("button", { name: "Add option" }).click();
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { received: Array<{ type: string; snoozePresets?: unknown[] }> } }).__goat2Fake;
    return fake.received.filter((f) => f.type === "update_settings" && f.snoozePresets !== undefined).map((f) => f.snoozePresets!.length);
  })).toEqual([6]);
  await page.goBack();
  if (!(await row.isVisible())) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await expect(page.getByRole("menuitem", { name: /30 minutes/ })).toHaveCount(1);
});

