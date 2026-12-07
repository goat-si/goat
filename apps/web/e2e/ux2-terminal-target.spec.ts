import { expect, test } from "@playwright/test";

test("terminal row close target is at least 24px and closes its terminal", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await page.keyboard.press("ControlOrMeta+j");
  const drawer = page.locator('[data-thread-terminal-drawer]:visible');
  await drawer.getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(drawer.locator('textarea[aria-label="Terminal input"]')).toHaveCount(2);
  const close = drawer.getByRole("button", { name: /^Close Demo Terminal/ }).first();
  const box = await close.boundingBox();
  expect(box!.width).toBeGreaterThanOrEqual(24);
  expect(box!.height).toBeGreaterThanOrEqual(24);
  await close.click();
  await page.getByRole("alertdialog", { name: 'Close terminal "Demo Terminal"?' }).getByRole("button", { name: "Confirm", exact: true }).click();
  await expect(drawer.locator('textarea[aria-label="Terminal input"]')).toHaveCount(1);
});
