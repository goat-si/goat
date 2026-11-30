import { expect, test } from "@playwright/test";

test("finds and navigates matches from shortcut and thread menu", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press(process.platform === "darwin" ? "Meta+f" : "Control+f");
  const input = page.getByRole("searchbox", { name: "Find in thread" });
  await expect(input).toBeFocused();
  await input.fill("sidebar");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await expect.poll(() => page.evaluate(() => CSS.highlights.get("goat-thread-find-active")?.size ?? 0)).toBe(1);
  await page.getByRole("button", { name: "Next match" }).click();
  await expect(page.locator("[data-thread-find-bar]")).toContainText("2/2");
  await page.getByRole("button", { name: "Previous match" }).click();
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await page.keyboard.press("Escape");
  await expect(input).toHaveCount(0);
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Find in thread" }).click();
  await expect(input).toBeFocused();
  await input.fill("sidebar");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await page.screenshot({ path: "e2e/out/find-bar.png", animations: "disabled" });
});


test("the menu opens find on another thread", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Find in thread" }).click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await expect(page.getByRole("searchbox", { name: "Find in thread" })).toBeFocused();
});

test("starts at the first match at or after the viewport", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 500 });
  await page.goto("/?fake=v1-minimap");
  const timeline = page.locator('[data-timeline="t-billing"]');
  const middle = timeline.locator('[data-timeline-row-kind="message"]').filter({ hasText: "Also check the thread list on narrow windows." });
  await expect(middle).toBeVisible();
  await middle.scrollIntoViewIfNeeded();
  await page.keyboard.press(process.platform === "darwin" ? "Meta+f" : "Control+f");
  await page.getByRole("searchbox", { name: "Find in thread" }).fill("keyed");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("2/3");
});
