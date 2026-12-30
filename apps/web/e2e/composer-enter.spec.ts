import { expect, test } from "@playwright/test";
import { received } from "./testing/boards.ts";

test("Enter cannot pick a stale file search result during debounce", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("@file:main");
  const option = page.locator('[data-composer-trigger-menu="true"] [role="option"]').filter({ hasText: "main.tsx" });
  await expect(option).toBeVisible();
  await option.hover();
  await input.evaluate((element) => {
    const editor = (element as HTMLElement & { editor: { commands: { insertContent: (text: string) => void } } }).editor;
    editor.commands.insertContent(".");
    element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
  });
  await expect(input).toContainText("@file:main.");
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toHaveCount(0);
  // Also press Enter after React commits "@file:main." while the 80ms file-search debounce is still pending.
  await input.evaluate(async (element) => {
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    const fake = (window as unknown as { __goat2Fake: { received: Array<{ type: string; input?: { query?: string } }> } }).__goat2Fake;
    if (!fake.received.some((frame) => frame.type === "workspace_search_entries" && frame.input?.query === "main.")) {
      element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
    }
  });
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { received: Array<{ type: string; input?: { query?: string } }> } }).__goat2Fake;
    return fake.received.some((frame) => frame.type === "workspace_search_entries" && frame.input?.query === "main.");
  })).toBe(true);
  await expect(option).toBeVisible();
  await option.hover();
  await input.press("Enter");
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toContainText("main.tsx");
});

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

test("Enter right after picking a suggestion with Enter sends the message", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  const timeline = page.locator('[data-timeline="t-copy"]');
  await expect(timeline).toBeVisible();
  await input.click();
  await input.pressSequentially("check $goat-do");
  await expect(page.locator('[data-composer-trigger-menu="true"] [role="option"]').first()).toBeVisible();
  // Pick with Enter, then a second Enter 100 ms later sends (GOAT 1 sends; a 500 ms guard swallowed it).
  await input.press("Enter");
  await expect(page.locator('[data-composer-trigger-menu="true"]')).toHaveCount(0);
  await page.waitForTimeout(100);
  await input.press("Enter");
  await expect.poll(() => received(page, "send_input")).toMatchObject([
    { threadId: "t-copy", text: "check $goat-docs" },
  ]);
  await expect(input).toHaveText("");
});
