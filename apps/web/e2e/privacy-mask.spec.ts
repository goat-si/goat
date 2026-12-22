// The screen-share privacy mask in the real workspace: nothing in the rail while it is off, an indicator that opens its
// Settings row while it is on, and the switch and the command palette both change it.
import { expect, test } from "@playwright/test";

test("the rail shows the privacy mask only while it is on, and the indicator opens its Settings row", async ({ page }) => {
  await page.goto("/?fake=1");
  const footer = page.locator("[data-rail-footer]");
  const indicator = footer.locator("[data-privacy-mask-indicator]");
  const row = page.locator("#screen-sharing #privacy-mask");
  await expect(footer.getByRole("button", { name: "Account and settings" })).toBeVisible();
  await expect(indicator).toHaveCount(0);

  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("privacy mask");
  await page.getByText("Toggle privacy mask").click();
  await expect(indicator).toBeVisible();

  await indicator.click();
  await expect(row).toBeInViewport();
  await expect(row.getByRole("switch")).toBeChecked();

  // The same link works again after scrolling away, and from another tab of the same page.
  await page.locator("#confirmations").scrollIntoViewIfNeeded();
  await expect(row).not.toBeInViewport();
  await indicator.click();
  await expect(row).toBeInViewport();
  await page.getByRole("tab", { name: "Notifications" }).or(page.getByRole("button", { name: "Notifications", exact: true })).first().click();
  await expect(row).toHaveCount(0);
  await indicator.click();
  await expect(row).toBeInViewport();

  await row.getByRole("switch").click();
  await expect(row.getByRole("switch")).not.toBeChecked();
  await expect(indicator).toHaveCount(0);
});
