import { expect, test } from "@playwright/test";
import type { ClientFrame } from "../src/host/wire.ts";

test("Workspace edits the selected Hub bot's chats on its machine", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await page.goto("/?fake=bot-file-links-remote");
  await page.waitForFunction(() => "__goat2Fake" in window);
  await page.evaluate(() => {
    const w = window as unknown as { __goat2Fake: { send(frame: ClientFrame): void }; edits: ClientFrame[] };
    w.edits = [];
    const send = w.__goat2Fake.send.bind(w.__goat2Fake);
    w.__goat2Fake.send = (frame) => {
      if (frame.type === "bot_chat_tab" || frame.type === "rename_thread") w.edits.push(frame);
      send(frame);
    };
  });
  await page.locator('[data-tile="main"]').click();
  const bar = page.locator("[data-bot-chat-tabs]");
  // One chat: the top bar names it, so no tab is drawn.
  await expect(bar).toHaveAttribute("data-solo", "");
  const tabs = bar.locator("[data-bot-chat-tab]");
  await expect(tabs).toHaveCount(0);
  const add = bar.locator("[data-bot-chat-new]");
  await expect(add).toBeVisible();
  await add.click();
  await expect(tabs).toHaveCount(2);
  await expect(tabs.first()).toHaveAttribute("data-bot-chat-tab", "t-main");
  const chat = tabs.nth(1);
  await expect(chat).toHaveAttribute("aria-selected", "true");
  await tabs.first().click();
  await expect(tabs.first()).toHaveAttribute("aria-selected", "true");
  await chat.dblclick();
  await chat.locator("input").fill("Release review");
  await chat.locator("input").press("Enter");
  await expect(chat).toContainText("Release review");
  await chat.locator("button").click();
  await expect(tabs).toHaveCount(0);
  await bar.locator("[data-bot-chat-reopen]").click();
  await expect(chat).toHaveAttribute("aria-selected", "true");
  await expect(chat).toContainText("Release review");
  const edits = await page.evaluate(() => (window as unknown as { edits: ClientFrame[] }).edits);
  expect(edits.map((f) => f.type === "bot_chat_tab" ? f.action.op : f.type)).toEqual(["open", "rename_thread", "close", "reopen"]);
  for (const edit of edits) {
    expect(edit).toMatchObject({ machine: { nodeId: "peer-studio" } });
    if (edit.type === "bot_chat_tab") expect(edit).toMatchObject({
      botId: "main",
      expectedPoolOwner: { nodeId: "peer-studio", clusterId: "demo", generation: "1", rosterRevision: "1" },
    });
  }
  await page.mouse.move(1, 1);
  await page.screenshot({ path: test.info().outputPath("hub-chats.png") });
});
