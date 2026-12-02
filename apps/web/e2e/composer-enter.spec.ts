import { expect, test } from "@playwright/test";

test("Enter sends the latest query when the suggestion menu has not rerendered", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  const timeline = page.locator('[data-timeline="t-copy"]');
  await expect(timeline).toBeVisible();
  await input.fill("/model");
  await expect(page.locator('[data-composer-trigger-menu="true"] [role="option"]').first()).toBeVisible();

  // The document update and keydown run before React commits the new query's menu.
  await input.evaluate((element) => {
    const editor = (element as HTMLElement & { editor: { commands: { insertContent: (text: string) => void } } }).editor;
    editor.commands.insertContent("-unmatched-query");
    element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
  });
  await expect(timeline).toContainText("/model-unmatched-query");
});
