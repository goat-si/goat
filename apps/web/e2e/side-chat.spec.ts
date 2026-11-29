// P3-T wp5b: the side chat tab on the demo host (v1 SideChatSurface): open it from a thread, ask, see the reply, send to
// the main thread, and `/side` from the main composer. Side chats never appear as sidebar rows.
import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

interface SideChatTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received" | "send" | "world"> & { opts: { latency: number } };
}

const panel = '[data-right-panel="side-chat"]';
const sendInputs = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .flatMap((frame) => (frame.type === "send_input" ? [{ threadId: frame.threadId, text: frame.text, mode: frame.mode }] : [])));
const sideChatStarts = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .filter((frame) => frame.type === "start_thread" && frame.sideChatOf !== undefined).length);
/** The demo host's live (unarchived) side chats of a main thread. */
const liveSideChats = (page: Page, mainId: string) => page.evaluate((id) =>
  Object.values((window as SideChatTestWindow).__goat2Fake!.world.threads)
    .filter((t) => t.card.sideChatOf === id && t.card.archivedAt === null).map((t) => t.card.id), mainId);
/** A command straight to the demo host, as another client (or the sidebar) would send it. */
const hostCommand = (page: Page, body: Record<string, unknown>) => page.evaluate((frame) => {
  const n = Math.random().toString(36).slice(2);
  (window as SideChatTestWindow).__goat2Fake!.send({ ...frame, reqId: `e2e-${n}`, clientRequestId: `e2e-${n}` } as never);
}, body);

async function openThread(page: Page, threadId = "t-copy", settled = true) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  if (settled) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  await expect(page.locator(`[data-timeline="${threadId}"]`)).toBeVisible();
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
  await expect(side.getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Idle");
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

test("a quick close and reopen while the side chat is starting reuses that start (one start_thread, one side chat)", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  await page.evaluate(() => { (window as SideChatTestWindow).__goat2Fake!.opts.latency = 800; });
  const toggle = page.getByRole("button", { name: "Toggle side chat" });
  const side = page.locator(panel);
  await toggle.click();
  await expect(side.getByText("Starting side chat…")).toBeVisible();
  await toggle.click();
  await expect(side).toHaveCount(0);
  await toggle.click();
  await expect(side.locator('textarea[aria-label="Message"]')).toBeVisible();
  expect(await sideChatStarts(page)).toBe(1);
  expect(await liveSideChats(page, "t-copy")).toHaveLength(1);
  expect(errors).toEqual([]);
});

test("archiving the main thread while its side chat is open shows the host's refusal; unarchiving brings the side chat back", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const side = page.locator(panel);
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.locator('textarea[aria-label="Message"]')).toBeVisible();
  const [first] = await liveSideChats(page, "t-copy");

  await hostCommand(page, { type: "archive_thread", threadId: "t-copy", archived: true });
  await expect(side.getByRole("alert")).toHaveText("Unarchive the main thread before opening a new side chat.");
  await expect(side.getByText("Starting side chat…")).toHaveCount(0);

  await hostCommand(page, { type: "archive_thread", threadId: "t-copy", archived: false });
  await expect(side.locator('textarea[aria-label="Message"]')).toBeVisible();
  await expect(side.getByRole("alert")).toHaveCount(0);
  expect(await liveSideChats(page, "t-copy")).toEqual([first]);
  // One start that made the side chat, one the host refused under the archived main thread; none after unarchiving.
  const starts = await page.evaluate(() => (window as SideChatTestWindow).__goat2Fake!.received
    .filter((frame) => frame.type === "start_thread" && frame.sideChatOf === "t-copy").length);
  expect(starts).toBe(2);
  expect(errors).toEqual([]);
});

test("/side asks under the side thread's follow-up rule: a collect side chat gets a follow-up, as its composer sends", async ({ page }) => {
  await openThread(page);
  const side = page.locator(panel);
  const mainInput = page.locator('[data-chat-column] textarea[aria-label="Message"]');
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.locator('textarea[aria-label="Message"]')).toBeVisible();
  const [sideId] = await liveSideChats(page, "t-copy");
  await hostCommand(page, { type: "change_thread", threadId: sideId, followUpMode: "collect" });
  await expect.poll(() => page.evaluate((id) => (window as SideChatTestWindow).__goat2Fake!.world.threads[id]!.card.followUpMode, sideId)).toBe("collect");
  // The client notifies its views on the next animation frame (host/client.ts): let the changed card reach the tab first.
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await mainInput.fill("/side collected question?");
  await mainInput.press("Enter");
  await expect(side.locator("[data-timeline]")).toContainText("collected question?");
  expect((await sendInputs(page)).filter((input) => input.text === "collected question?"))
    .toEqual([{ threadId: sideId, text: "collected question?", mode: "followup" }]);
});

test("Send to main thread follows the main composer: disabled with its reason over an open question, declines an open approval first", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  // A main thread asking a question: its composer's Send answers the question, so Send to main thread is disabled.
  await openThread(page, "t-csv", false);
  const side = page.locator(panel);
  const sideInput = side.locator('textarea[aria-label="Message"]');
  const toMain = side.getByRole("button", { name: "Send to main thread" });
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Needs input");
  await sideInput.fill("ship all columns");
  await expect(toMain).toHaveAttribute("aria-disabled", "true");
  await expect(toMain).toHaveAttribute("title", "Answer the main thread's question first.");
  await toMain.click({ force: true });
  await expect(sideInput).toHaveValue("ship all columns");
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-csv")).toEqual([]);

  // A main thread waiting on an approval: as its own composer, the approval is declined, then the text goes out.
  await page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-auth"]')).toBeVisible();
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Needs approval");
  await sideInput.fill("skip the e2e run");
  await expect(toMain).toHaveAttribute("aria-disabled", "false");
  await toMain.click();
  await expect(sideInput).toHaveValue("");
  const frames = await page.evaluate(() => (window as SideChatTestWindow).__goat2Fake!.received
    .filter((f) => (f.type === "resolve_request" || f.type === "send_input") && "threadId" in f && f.threadId === "t-auth")
    .map((f) => (f.type === "send_input" ? { type: f.type, text: f.text, mode: f.mode } : { type: f.type, requestId: (f as { requestId: string }).requestId, outcome: (f as { outcome?: string }).outcome })));
  expect(frames).toEqual([
    { type: "resolve_request", requestId: "req-e2e", outcome: "decline" },
    { type: "send_input", text: "From side chat: skip the e2e run", mode: "steer" },
  ]);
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
  await expect(page.locator(panel).getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Working");
  await expect(stop).toBeVisible();
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-billing")).toEqual([]);
  expect(errors).toEqual([]);
});
