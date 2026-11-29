// P3-T wp5b: the side chat tab on the demo host (v1 SideChatSurface): open it from a thread, ask, see the reply, send to
// the main thread, and `/side` from the main composer. Side chats never appear as sidebar rows.
import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

interface SideChatTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received">;
}

const panel = '[data-right-panel="side-chat"]';
const sendInputs = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .flatMap((frame) => (frame.type === "send_input" ? [{ threadId: frame.threadId, text: frame.text, mode: frame.mode }] : [])));
const sideChatStarts = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .filter((frame) => frame.type === "start_thread" && frame.sideChatOf !== undefined).length);

async function openThread(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
}

test("side chat: open from a thread, ask, send to the main thread, /side, never a sidebar row", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const side = page.locator(panel);
  const mainInput = page.locator('[data-chat-column] textarea[aria-label="Message"]');
  const sideInput = side.locator('textarea[aria-label="Message"]');
  await expect(side).toHaveCount(0);

  // The header toggle opens the side chat tab, which starts one side chat beside the main thread.
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side).toBeVisible();
  await expect(side.getByText("Side chat of")).toBeVisible();
  await expect(side.getByRole("status", { name: /^Main thread: / })).toBeVisible();
  await expect(sideInput).toBeVisible();
  expect(await sideChatStarts(page)).toBe(1);

  // Asking in the side chat goes to the side thread, unchanged, and its reply shows in the tab.
  await sideInput.fill("what does this test cover?");
  await sideInput.press("Enter");
  await expect(side.locator("[data-timeline]")).toContainText("what does this test cover?");
  await expect(side.locator("[data-timeline]")).toContainText("Demo host: no engine is connected here");
  const asked = (await sendInputs(page)).filter((input) => input.text === "what does this test cover?");
  expect(asked).toHaveLength(1);
  expect(asked[0]!.threadId).not.toBe("t-copy");

  // The side chat is not a thread row.
  await expect(page.locator("[data-testid=sidebar-row-card]", { hasText: "Side chat:" })).toHaveCount(0);

  // Send to main thread: the typed text goes to the main thread, prefixed, under its follow-up rule (steer).
  await sideInput.fill("use the smaller fix");
  await side.getByRole("button", { name: "Send to main thread" }).click();
  await expect(sideInput).toHaveValue("");
  await expect(page.locator('[data-timeline="t-copy"]')).toContainText("From side chat: use the smaller fix");
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-copy"))
    .toEqual([{ threadId: "t-copy", text: "From side chat: use the smaller fix", mode: "steer" }]);

  // The toggle closes the tab; `/side <question>` in the main composer reopens it and asks there, not in the main thread.
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side).toHaveCount(0);
  await mainInput.fill("/side and the second question?");
  await mainInput.press("Enter");
  await expect(mainInput).toHaveValue("");
  await expect(side).toBeVisible();
  await expect(side.locator("[data-timeline]")).toContainText("and the second question?");
  const inputs = await sendInputs(page);
  expect(inputs.filter((input) => input.text.includes("second question"))).toEqual([
    { threadId: asked[0]!.threadId, text: "and the second question?", mode: "steer" },
  ]);
  // Same side chat as before: reopening never starts another.
  expect(await sideChatStarts(page)).toBe(1);
  // v1's sideChat.toggle binding (mod+/) closes and reopens the tab from the composer.
  await mainInput.focus();
  await page.keyboard.press("ControlOrMeta+Slash");
  await expect(side).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Slash");
  await expect(side).toBeVisible();
  expect(errors).toEqual([]);
});

test("/side while the main thread runs keeps the plain Send instead of Stop (v1 composerSideChatIsLocal)", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').click();
  const mainInput = page.locator('[data-chat-column] textarea[aria-label="Message"]');
  const stop = page.locator("[data-chat-column]").getByLabel("Stop");
  const send = page.locator("[data-chat-column] [data-send]");
  await expect(stop).toBeVisible();

  // An ordinary draft queues behind the running turn: Stop stays beside its send button.
  await mainInput.fill("queue this later");
  await expect(send).toHaveAccessibleName("Send (queues behind the running turn)");
  await expect(stop).toBeVisible();

  // A /side draft is a local command: v1 shows the plain Send, without Stop.
  await mainInput.fill("/side what is billing waiting on?");
  await expect(send).toHaveAccessibleName("Send");
  await expect(stop).toHaveCount(0);
  await send.click();
  await expect(mainInput).toHaveValue("");
  await expect(page.locator(panel)).toBeVisible();
  await expect(stop).toBeVisible();
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-billing")).toEqual([]);
  expect(errors).toEqual([]);
});
