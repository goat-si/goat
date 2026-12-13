import { expect, test } from "@playwright/test";

test("bot chat @ mention lists active peer bots and inserts an inline thread-tag chip in the current chat", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");

  const goatRow = page.getByRole("button", { name: /^GOAT\b/ }).first();
  await expect(goatRow).toBeVisible();
  await goatRow.click();

  const composer = page.locator('[data-goat2-composer][data-composer-variant="bot"]');
  const textbox = composer.getByRole("textbox", { name: "Message GOAT" });
  await expect(textbox).toBeVisible();

  await textbox.click();
  await page.keyboard.type("@Rev");

  const menu = page.locator('[data-composer-trigger-menu="true"]');
  await expect(menu).toBeVisible();
  const reviewerOption = menu.locator('[role="option"][data-composer-item-id="bot:reviewer"]');
  await expect(reviewerOption).toBeVisible();
  if (process.env.UX_SHOT_DIR) {
    await page.screenshot({ path: `${process.env.UX_SHOT_DIR}/web-bot-mention-menu.png` });
  }

  await reviewerOption.click();
  const chip = composer.locator('[data-composer-thread-chip="true"]');
  await expect(chip).toBeVisible();
  await expect(chip).toContainText("Reviewer");
  await page.keyboard.type("please cross-check the latest changes");

  if (process.env.UX_SHOT_DIR) {
    await page.screenshot({ path: `${process.env.UX_SHOT_DIR}/web-bot-mention-chip.png` });
  }
});
