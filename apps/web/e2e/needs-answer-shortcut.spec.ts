import { expect, test } from "@playwright/test";

test("the shortcut focuses the visible question and a custom key opens Inbox", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("goat2:keybindings.v1", JSON.stringify([
    { command: "inbox.open", key: "mod+alt+i" },
  ])));
  await page.setViewportSize({ width: 1760, height: 960 });
  await page.goto("/?fake=2R-1");
  const question = page.locator("[data-chat-composer-top-drawer]").filter({
    has: page.getByRole("button", { name: "Dismiss question without answering", exact: true }),
  });
  await expect(question).toBeVisible();
  await page.getByRole("button", { name: "Split thread" }).click();
  const dialog = page.getByRole("dialog", { name: "Split thread" });
  await dialog.locator("button").filter({ hasNotText: "×" }).first().click();
  const split = page.locator("[data-split-thread-pane]");
  const draft = split.getByRole("textbox", { name: "Message" });
  await draft.fill("Keep this draft");
  await expect(question.locator(":focus")).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Shift+u");
  await expect(question.locator(":focus")).toHaveCount(1);
  await expect(split).toBeVisible();
  await expect(draft).toHaveText("Keep this draft");
  await page.keyboard.press("ControlOrMeta+Alt+i");
  await expect(page.getByRole("heading", { name: "Inbox", exact: true }).first()).toBeVisible();
});

test("cycles between a bot question and a split thread approval without answering either", async ({ page }) => {
  await page.setViewportSize({ width: 1760, height: 960 });
  await page.goto("/?fake=2R-1");
  const main = page.locator("[data-split-main] [data-chat-composer-top-drawer]");
  await expect(main).toBeVisible();
  await page.getByRole("button", { name: "Split thread" }).click();
  await page.getByRole("dialog", { name: "Split thread" })
    .getByRole("button", { name: "Fix flaky auth redirect test", exact: true }).click();
  const split = page.locator("[data-split-thread-pane] [data-chat-composer-top-drawer]");
  await expect(split).toBeVisible();
  await main.getByRole("button", { name: "Dismiss question without answering", exact: true }).focus();
  await page.keyboard.press("ControlOrMeta+Shift+u");
  await expect(split.locator(":focus")).toHaveCount(1);
  await page.keyboard.press("ControlOrMeta+Shift+u");
  await expect(main.locator(":focus")).toHaveCount(1);
  await expect(split).toBeVisible();
});
