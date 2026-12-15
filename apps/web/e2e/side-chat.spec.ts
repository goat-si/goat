// P3-T side chat tabs on the demo host (PRD part3/side-chat.md section 8, goat2-design 56928eb): side chats are tabs
// of P3-W's right panel named Side 1, Side 2, ...; mod+alt+S and "/side q" start a new one, mod+/ and "/side" go to the
// last one, closing a tab archives a conversation or deletes an empty tab, Send to main thread posts
// one "From side chat: ..." message, and nothing in a side tab mentions a fork. Side chats never appear as sidebar rows.
import { expect, selectors, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

interface SideChatTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received" | "send" | "world"> & { opts: { latency: number } };
}

/** The active side chat tab's content (only the active tab is mounted). */
const panel = "[data-side-chat-surface]";
// A side chat tab by its side chat's name ("Side N", the title the store's side-chat:<threadId> surface carries). The
// visible tab label is P3-W's (its verbatim RightPanelTabs still says "Side chat"), so the tab is found through its DOM
// id (v1 tabIdOf: "...-tab-side-chat:<threadId>") and the demo host's side chat card of that title.
const sideTabEngine = () => {
  const queryAll = (root: Element | Document, title: string): Element[] => {
    const threads = (window as unknown as { __goat2Fake?: { world: { threads: Record<string, { card: { id: string; title: string; sideChatOf?: string | null } }> } } })
      .__goat2Fake?.world.threads ?? {};
    const ids = Object.values(threads).filter((t) => t.card.sideChatOf && t.card.title === title).map((t) => t.card.id);
    return Array.from(root.querySelectorAll('[role="tab"]')).filter((el) => ids.some((id) => el.id.endsWith("-tab-side-chat:" + id)));
  };
  return { query: (root: Element | Document, title: string) => queryAll(root, title)[0] ?? null, queryAll };
};
test.beforeAll(async () => {
  try { await selectors.register("sidetab", sideTabEngine); } catch (error) {
    if (!String(error).includes("already registered")) throw error;
  }
});
const tab = (page: Page, name: string) => page.getByRole("tablist", { name: "Panel tabs" }).locator("sidetab=" + name);
/** The panel's tabs in order: a side chat tab by its side chat's name, any other tab by its label. */
const tabNames = (page: Page) => page.getByRole("tablist", { name: "Panel tabs" }).getByRole("tab").evaluateAll((tabs) => {
  const threads = (window as SideChatTestWindow).__goat2Fake?.world.threads ?? {};
  return tabs.map((t) => {
    const side = /-tab-side-chat:(.+)$/.exec(t.id);
    return side ? threads[side[1]!]?.card.title ?? null : t.getAttribute("aria-label");
  });
});
const closeTab = (page: Page, name: string) => tab(page, name).locator("..").locator('button[aria-label="Close ' + name + '"]');
const sendInputs = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .flatMap((frame) => (frame.type === "send_input" ? [{ threadId: frame.threadId, text: frame.text, mode: frame.mode }] : [])));
const sideChatStarts = (page: Page) => page.evaluate(() =>
  ((window as SideChatTestWindow).__goat2Fake?.received ?? [])
    .flatMap((frame) =>
      frame.type === "create_side_chat" || (frame.type === "start_thread" && frame.sideChatOf !== undefined)
        ? [{ title: frame.title ?? null }]
        : [],
    ));
/** The demo host's side chats of a main thread: id, title and whether archived. */
const sideChats = (page: Page, mainId: string) => page.evaluate((id) =>
  Object.values((window as SideChatTestWindow).__goat2Fake!.world.threads)
    .filter((t) => t.card.sideChatOf === id).map((t) => ({ id: t.card.id, title: t.card.title, archived: t.card.archivedAt !== null })), mainId);
/** A command straight to the demo host, as another client would send it (the demo host names a new thread t-<clientRequestId>). */
const hostCommand = (page: Page, body: Record<string, unknown>, clientRequestId = "e2e-" + Math.random().toString(36).slice(2)) =>
  page.evaluate(([frame, id]) => {
    (window as SideChatTestWindow).__goat2Fake!.send({ ...frame, reqId: id, clientRequestId: id } as never);
  }, [body, clientRequestId] as const);

async function openThread(page: Page, threadId = "t-copy", settled = true) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  if (settled) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:' + threadId + '"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="' + threadId + '"]')).toBeVisible();
}

async function newSideChat(page: Page, name: string) {
  await page.keyboard.press("ControlOrMeta+Alt+KeyS");
  await expect(tab(page, name)).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(panel + ' [role="textbox"][aria-label="Message"]')).toBeFocused();
}

async function ask(page: Page, text: string) {
  const input = page.locator(panel + ' [role="textbox"][aria-label="Message"]');
  await input.fill(text);
  await input.press("Enter");
  await expect(page.locator(panel + " [data-timeline]")).toContainText(text);
}

/** Done criteria 3: no fork, inherited or "Side chat of" text anywhere in the side chat's tab or its content. */
async function expectNoForkText(page: Page) {
  const column = page.locator("[data-right-panel-column]");
  await expect(column).not.toContainText(/fork|inherited|side chat of/i);
}

test("mod+alt+S twice makes Side 1 and Side 2 tabs with their own conversations; no fork text; shift+Esc goes back", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const mainInput = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await mainInput.focus();

  await newSideChat(page, "Side 1");
  // No header row: one empty line and the main thread's status until the first message.
  await expect(page.locator(panel)).toContainText("Ask on the side. The main thread keeps going.");
  await expect(page.locator(panel).getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Idle");
  await expect(page.locator(panel).getByRole("button", { name: "Start a new side chat" })).toHaveCount(0);
  await ask(page, "first side question");
  await expect(page.locator(panel)).not.toContainText("Ask on the side.");

  await newSideChat(page, "Side 2");
  await expect(page.locator(panel)).toContainText("Ask on the side. The main thread keeps going.");
  await ask(page, "second side question");
  expect(await tabNames(page)).toEqual(["Side 1", "Side 2"]);

  await tab(page, "Side 1").click();
  await expect(page.locator(panel + " [data-timeline]")).toContainText("first side question");
  await expect(page.locator(panel + " [data-timeline]")).not.toContainText("second side question");
  await expectNoForkText(page);

  const chats = await sideChats(page, "t-copy");
  expect(chats.map((c) => c.title)).toEqual(["Side 1", "Side 2"]);
  expect(await sideChatStarts(page)).toEqual([{ title: "Side 1" }, { title: "Side 2" }]);
  const asked = (await sendInputs(page)).filter((input) => input.text.includes("side question"));
  expect(asked.map((input) => [input.text, chats.find((c) => c.id === input.threadId)?.title])).toEqual([
    ["first side question", "Side 1"], ["second side question", "Side 2"],
  ]);
  // Side chats are not thread rows.
  await expect(page.locator("[data-testid=sidebar-row-card]", { hasText: /^Side \d/ })).toHaveCount(0);

  // shift+Esc: from the side chat's composer back to the main composer.
  await page.locator(panel + ' [role="textbox"][aria-label="Message"]').focus();
  await page.keyboard.press("Shift+Escape");
  await expect(mainInput).toBeFocused();
  expect(errors).toEqual([]);
});

test("/side q asks in a new tab (Side 3) and nothing reaches the main timeline; /side and mod+/ go to the last viewed tab", async ({ page }) => {
  await openThread(page);
  const mainInput = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await newSideChat(page, "Side 1");
  await newSideChat(page, "Side 2");

  await mainInput.fill("/side why does this fail?");
  await mainInput.press("Enter");
  await expect(mainInput).toHaveText("");
  await expect(tab(page, "Side 3")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(panel + " [data-timeline]")).toContainText("why does this fail?");
  await expect(page.locator('[data-timeline="t-copy"]')).not.toContainText("why does this fail?");
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-copy")).toEqual([]);
  const side3 = (await sideChats(page, "t-copy")).find((c) => c.title === "Side 3")!;
  expect((await sendInputs(page)).filter((input) => input.text === "why does this fail?"))
    .toEqual([{ threadId: side3.id, text: "why does this fail?", mode: "steer" }]);

  // The last viewed tab is where mod+/ and plain /side come back to.
  await tab(page, "Side 1").click();
  await mainInput.focus();
  await page.keyboard.press("ControlOrMeta+Slash");
  await expect(page.locator(panel)).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Slash");
  await expect(tab(page, "Side 1")).toHaveAttribute("aria-selected", "true");
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(page.locator(panel)).toHaveCount(0);
  await mainInput.fill("/side");
  const menu = page.locator('[data-composer-trigger-menu="true"]');
  await expect(menu.getByRole("option").first()).toBeVisible();
  await mainInput.press("Enter");
  // The composer's slash menu is open on "/side": Enter picks it and leaves "/side " for a question to follow, as v1
  // does (ChatComposer.tsx:1894-1900 @916b5ccc1b2); the next Enter runs plain /side.
  // Whitespace-normalized text alone also matches before the menu accepts the pick.
  await expect(menu).toHaveCount(0);
  await expect(mainInput).toHaveText(/^\/side $/);
  // ComposerPromptEditor suppresses a second Enter within 16 ms of the pick.
  const picked = await page.evaluate(() => performance.now());
  await page.waitForFunction((start) => performance.now() - start >= 16, picked);
  await expect(page.locator(panel)).toHaveCount(0);
  await mainInput.press("Enter");
  await expect(mainInput).toHaveText("");
  await expect(tab(page, "Side 1")).toHaveAttribute("aria-selected", "true");
  expect((await sideChatStarts(page)).map((s) => s.title)).toEqual(["Side 1", "Side 2", "Side 3"]);
  await expectNoForkText(page);
});

test("/side q is asked once even when another thread is shown before its side chat arrives", async ({ page }) => {
  await openThread(page);
  await page.evaluate(() => { (window as SideChatTestWindow).__goat2Fake!.opts.latency = 800; });
  const mainInput = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await mainInput.fill("/side asked while away");
  await mainInput.press("Enter");
  await expect(mainInput).toHaveText("");
  // Leave before the host answers: the new Side 1 tab opens on t-copy's panel, which is not on screen.
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').click();
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  expect(await sendInputs(page)).toEqual([]);
  await expect.poll(async () => (await sideChats(page, "t-copy")).length).toBe(1);
  const side1 = (await sideChats(page, "t-copy"))[0]!;
  const asked = async () => (await sendInputs(page)).filter((input) => input.text === "asked while away");
  await expect.poll(asked, { timeout: 5_000 }).toEqual([{ threadId: side1.id, text: "asked while away", mode: "steer" }]);
  expect(await page.locator(panel).count()).toBe(0);

  // Coming back shows the question in Side 1 and does not ask it again.
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(tab(page, "Side 1")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(panel + " [data-timeline]")).toContainText("asked while away");
  expect(await asked()).toHaveLength(1);
});

test("closing Side 1 archives it immediately with a 5s Undo toast, Side 2 keeps its name and the next one is Side 3", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  await newSideChat(page, "Side 1");
  await ask(page, "something to keep");
  await newSideChat(page, "Side 2");
  const confirm = page.getByRole("dialog", { name: "Close side chat?" });

  // Side 1 has a conversation: its x archives immediately with no confirmation modal and shows a 5s Undo toast.
  await tab(page, "Side 1").hover();
  await closeTab(page, "Side 1").click();
  await expect(confirm).toHaveCount(0);
  await expect(tab(page, "Side 1")).toHaveCount(0);
  await expect(page.getByText("Side 1 archived")).toBeVisible();
  // Clicking Undo restores Side 1 cleanly with its permanent number.
  await page.getByRole("button", { name: "Undo", exact: true }).click();
  await expect(tab(page, "Side 1")).toBeVisible();
  expect((await sideChats(page, "t-copy")).every((c) => !c.archived)).toBe(true);

  // Close Side 1 again and leave it archived; Side 2 keeps its name and the next one is Side 3.
  await tab(page, "Side 1").hover();
  await closeTab(page, "Side 1").click();
  await expect(confirm).toHaveCount(0);
  await expect(tab(page, "Side 1")).toHaveCount(0);
  expect(await tabNames(page)).toEqual(["Side 2"]);
  expect((await sideChats(page, "t-copy")).map((c) => [c.title, c.archived])).toEqual([["Side 1", true], ["Side 2", false]]);

  await newSideChat(page, "Side 3");
  expect(await tabNames(page)).toEqual(["Side 2", "Side 3"]);

  // Only a conversation is archived. Empty tabs are deleted (sideChatPort.ts).
  await ask(page, "keep this third conversation");
  // mod+W closes the viewed side tab immediately with no confirmation dialog.
  await page.keyboard.press("ControlOrMeta+KeyW");
  await expect(tab(page, "Side 3")).toHaveCount(0);
  // Side 2 now has a conversation, and mod+W archives it immediately too.
  await tab(page, "Side 2").click();
  await ask(page, "and this one");
  await page.keyboard.press("ControlOrMeta+KeyW");
  await expect(page.locator(panel)).toHaveCount(0);
  await expect(confirm).toHaveCount(0);
  expect((await sideChats(page, "t-copy")).map((c) => [c.title, c.archived])).toEqual([["Side 1", true], ["Side 2", true], ["Side 3", true]]);
  // Four archive frames (Side 1 closed, restored via Undo, closed again, plus Side 3 and Side 2) and one restore frame,
  // and no start beyond the three asked for.
  const archiveOps = await page.evaluate(() => (window as SideChatTestWindow).__goat2Fake!.received
    .filter((frame) => frame.type === "archive_thread")
    .map((frame) => (frame as { archived?: boolean }).archived));
  expect(archiveOps.filter((archived) => archived === true)).toHaveLength(4);
  expect(archiveOps.filter((archived) => archived === false)).toHaveLength(1);
  expect(await sideChatStarts(page)).toHaveLength(3);
  expect(errors).toEqual([]);
});

test("an unsent side chat draft stays with its tab while other tabs are shown, and goes when sent", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const sideInput = page.locator(panel + ' [role="textbox"][aria-label="Message"]');
  await newSideChat(page, "Side 1");
  await sideInput.fill("half a thought for side 1");
  await newSideChat(page, "Side 2");
  await expect(sideInput).toHaveText("");
  await sideInput.fill("side 2 draft");

  await tab(page, "Side 1").click();
  await expect(sideInput).toHaveText("half a thought for side 1");
  await tab(page, "Side 2").click();
  await expect(sideInput).toHaveText("side 2 draft");
  // Hiding the panel and showing it again keeps it too.
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(page.locator(panel)).toHaveCount(0);
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(sideInput).toHaveText("side 2 draft");

  // Sent: the draft goes, and the other tab keeps its own.
  await sideInput.press("Enter");
  await expect(page.locator(panel + " [data-timeline]")).toContainText("side 2 draft");
  await expect(sideInput).toHaveText("");
  await tab(page, "Side 1").click();
  await expect(sideInput).toHaveText("half a thought for side 1");
  await tab(page, "Side 2").click();
  await expect(sideInput).toHaveText("");
  // The main composer's text is its own.
  await expect(page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]')).toHaveText("");
  expect(errors).toEqual([]);
});

test("reload brings back the live Side tabs with the same numbers; an archived one stays closed", async ({ page }) => {
  await openThread(page);
  await newSideChat(page, "Side 1");
  await newSideChat(page, "Side 2");
  await newSideChat(page, "Side 3");
  await ask(page, "restore this archive on reload");
  await page.keyboard.press("ControlOrMeta+KeyW");
  await expect(tab(page, "Side 3")).toHaveCount(0);
  await expect.poll(async () => (await sideChats(page, "t-copy")).find((chat) => chat.title === "Side 3")?.archived).toBe(true);
  const before = await sideChats(page, "t-copy");
  expect(await tabNames(page)).toEqual(["Side 1", "Side 2"]);

  // The demo host's world starts over on reload; it gets the same side chats back (ids from their client request ids),
  // as a real host would still have them, Side 3 archived.
  await page.reload();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  for (const chat of before) {
    await hostCommand(page, { type: "start_thread", kind: "user", title: chat.title, sideChatOf: "t-copy" }, chat.id.slice("t-".length));
  }
  const restored = await sideChats(page, "t-copy");
  expect(restored.map((c) => c.id).sort()).toEqual(before.map((c) => c.id).sort());
  const side3 = restored.find((c) => c.title === "Side 3")!;
  await hostCommand(page, { type: "archive_thread", threadId: side3.id, archived: true });
  await expect(tab(page, "Side 1")).toBeVisible();
  // The archive reaches the tabs with its card_changed: wait for it (Side 1 is already visible before), same exact list.
  await expect.poll(() => tabNames(page)).toEqual(["Side 1", "Side 2"]);
  // A conversation keeps its number while archived, including after a reload.
  await newSideChat(page, "Side 4");
  expect(await tabNames(page)).toEqual(["Side 1", "Side 2", "Side 4"]);
  expect(await sideChats(page, "t-copy")).toContainEqual({ id: side3.id, title: "Side 3", archived: true });
});

test("side chats made by another client get tabs in number order", async ({ page }) => {
  await openThread(page);
  await hostCommand(page, { type: "start_thread", kind: "user", title: "Side 3", sideChatOf: "t-copy" });
  // Side 3's card reaches this client in an earlier update than Side 1's, so its tab is made first.
  await expect.poll(async () => (await sideChats(page, "t-copy")).length).toBe(1);
  await page.waitForTimeout(300);
  await hostCommand(page, { type: "start_thread", kind: "user", title: "Side 1", sideChatOf: "t-copy" });
  await expect.poll(async () => (await sideChats(page, "t-copy")).length).toBe(2);
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(page.locator(panel)).toBeVisible();
  // The second side chat's tab can land a render after the panel shows.
  await expect.poll(() => tabNames(page)).toEqual(["Side 1", "Side 3"]);
  await newSideChat(page, "Side 4");
});

test("a burst of mod+alt+S and toggles while a side chat starts sends one start_thread", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  await page.evaluate(() => { (window as SideChatTestWindow).__goat2Fake!.opts.latency = 800; });
  const toggle = page.getByRole("button", { name: "Toggle side chat" });
  await page.keyboard.press("ControlOrMeta+Alt+KeyS");
  await page.keyboard.press("ControlOrMeta+Alt+KeyS");
  await toggle.click();
  await toggle.click();
  await expect(tab(page, "Side 1")).toBeVisible();
  await expect(page.locator(panel + ' [role="textbox"][aria-label="Message"]')).toBeVisible();
  expect(await sideChatStarts(page)).toEqual([{ title: "Side 1" }]);
  expect((await sideChats(page, "t-copy")).map((c) => c.title)).toEqual(["Side 1"]);
  expect(await tabNames(page)).toEqual(["Side 1"]);
  expect(errors).toEqual([]);
});

test("archiving the main thread closes its side tabs; a new one is refused with the host's reason; unarchiving brings them back", async ({ page }) => {
  await openThread(page);
  await newSideChat(page, "Side 1");
  await newSideChat(page, "Side 2");
  await hostCommand(page, { type: "archive_thread", threadId: "t-copy", archived: true });
  await expect(page.getByRole("tablist", { name: "Panel tabs" })).toHaveCount(0);

  await page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]').focus();
  await page.keyboard.press("ControlOrMeta+Alt+KeyS");
  await expect(page.locator("[data-side-chat-notice]")).toContainText("Unarchive the main thread before opening a new side chat.");
  await page.locator("[data-side-chat-notice]").getByRole("button", { name: "Dismiss" }).click();
  await expect(page.locator("[data-side-chat-notice]")).toHaveCount(0);

  await hostCommand(page, { type: "archive_thread", threadId: "t-copy", archived: false });
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(page.locator(panel)).toBeVisible();
  expect(await tabNames(page)).toEqual(["Side 1", "Side 2"]);
  expect((await sideChats(page, "t-copy")).map((c) => [c.title, c.archived])).toEqual([["Side 1", false], ["Side 2", false]]);
});

test("/side asks under the side thread's follow-up rule: a collect side chat collects", async ({ page }) => {
  await openThread(page);
  const mainInput = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await newSideChat(page, "Side 1");
  const [side] = await sideChats(page, "t-copy");
  await hostCommand(page, { type: "change_thread", threadId: side!.id, followUpMode: "collect" });
  await expect.poll(() => page.evaluate((id) => (window as SideChatTestWindow).__goat2Fake!.world.threads[id]!.card.followUpMode, side!.id)).toBe("collect");
  // The client notifies its views on the next animation frame (host/client.ts): let the changed card reach the tab first.
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await ask(page, "collected here");
  expect((await sendInputs(page)).filter((input) => input.text === "collected here"))
    .toEqual([{ threadId: side!.id, text: "collected here", mode: "collect" }]);
  await mainInput.focus();
});

test("Send to main thread posts exactly one 'From side chat: ...' through the main composer path", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  await newSideChat(page, "Side 1");
  const sideInput = page.locator(panel + ' [role="textbox"][aria-label="Message"]');
  await sideInput.fill("use the smaller fix");
  await page.locator(panel).getByRole("button", { name: "Send to main thread" }).click();
  await expect(sideInput).toHaveText("");
  await expect(page.locator('[data-timeline="t-copy"]')).toContainText("From side chat: use the smaller fix");
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-copy"))
    .toEqual([{ threadId: "t-copy", text: "From side chat: use the smaller fix", mode: "steer" }]);
  await expect(page.locator('[data-timeline="t-copy"]').getByText("From side chat: use the smaller fix")).toHaveCount(1);
  expect(errors).toEqual([]);
});

test("Send to main thread follows the main composer: disabled with its reason over an open question, declines an open approval first", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page, "t-csv", false);
  const side = page.locator(panel);
  const sideInput = side.locator('[role="textbox"][aria-label="Message"]');
  const toMain = side.getByRole("button", { name: "Send to main thread" });
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Needs input");
  await sideInput.fill("ship all columns");
  await expect(toMain).toHaveAttribute("aria-disabled", "true");
  await expect(toMain).toHaveAccessibleName("Send to main thread (Answer the main thread's question first.)");
  await toMain.click({ force: true });
  await expect(sideInput).toHaveText("ship all columns");
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-csv")).toEqual([]);

  await page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-auth"]')).toBeVisible();
  await page.getByRole("button", { name: "Toggle side chat" }).click();
  await expect(side.getByRole("status", { name: /^Main thread: / })).toHaveAccessibleName("Main thread: Needs approval");
  await sideInput.fill("skip the e2e run");
  await expect(toMain).toHaveAttribute("aria-disabled", "false");
  await toMain.click();
  await expect(sideInput).toHaveText("");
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
  const mainInput = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  const stop = page.locator("[data-chat-column]").getByLabel("Stop");
  const send = page.locator("[data-chat-column] [data-send]");
  await expect(stop).toBeVisible();

  // The primary action occupies one slot. A sendable draft steers, clearing it restores Stop.
  await mainInput.fill("steer this in");
  await expect(send).toHaveAccessibleName("Send (steers the running turn)");
  await expect(stop).toHaveCount(0);
  await mainInput.fill("");
  await expect(stop).toBeVisible();

  await mainInput.fill("/side what is billing waiting on?");
  await expect(send).toHaveAccessibleName("Send");
  await expect(stop).toHaveCount(0);
  await send.click();
  await expect(mainInput).toHaveText("");
  await expect(tab(page, "Side 1")).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(panel + " [data-timeline]")).toContainText("what is billing waiting on?");
  await expect(stop).toBeVisible();
  expect((await sendInputs(page)).filter((input) => input.threadId === "t-billing")).toEqual([]);
  expect(errors).toEqual([]);
});

test("the panel width set by dragging its edge holds after visiting another thread", async ({ page }) => {
  await openThread(page);
  await newSideChat(page, "Side 1");
  const column = page.locator("[data-right-panel-column]");
  const before = (await column.boundingBox())!.width;
  const edge = (await page.getByRole("separator").first().boundingBox())!;
  await page.mouse.move(edge.x + edge.width / 2, edge.y + edge.height / 2);
  await page.mouse.down();
  await page.mouse.move(edge.x - 120, edge.y + edge.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await column.boundingBox())!.width)).toBeGreaterThan(Math.round(before) + 60);
  const dragged = Math.round((await column.boundingBox())!.width);

  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').click();
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(tab(page, "Side 1")).toBeVisible();
  await expect.poll(async () => Math.round((await column.boundingBox())!.width)).toBe(dragged);
});
