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

