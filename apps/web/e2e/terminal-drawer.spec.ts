import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

interface TerminalTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received" | "send" | "terminals" | "setEngineRef" | "world">;
  __terminalPaints?: string[];
}

const input = 'textarea[aria-label="Terminal input"]';
const drawer = '[data-thread-terminal-drawer]:visible';
const countFrames = (page: Page, type: string) => page.evaluate((frameType) =>
  (window as TerminalTestWindow).__goat2Fake?.received.filter((frame) => frame.type === frameType).length, type);
const painted = (page: Page, text: string) => page.evaluate((value) =>
  Boolean((window as TerminalTestWindow).__terminalPaints?.some((line) => line.includes(value))), text);

async function openThreadPage(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    const paints: string[] = [];
    (window as TerminalTestWindow).__terminalPaints = paints;
    const fill = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
      if (this.canvas.closest("[data-thread-terminal-drawer]")) {
        if (paints.length >= 1024) paints.shift();
        paints.push(text);
      }
      if (maxWidth === undefined) fill.call(this, text, x, y);
      else fill.call(this, text, x, y, maxWidth);
    };
  });
  await page.goto("/?fake=1NEM-1");
  // The thread sidebar (lane F, docs/structure/72): finished threads sit in the Threads fold, collapsed by default.
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
}
// A thread's row in the v1 thread sidebar.
const threadRow = (page: Page, threadId: string) =>
  page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`);
/** Answers the app's close question: v1 ConfirmDialogHost, mounted at the app root (it replaced window.confirm). */
async function answerClose(page: Page, title: string | RegExp, answer: "Confirm" | "Cancel") {
  const dialog = page.getByRole("alertdialog", { name: title });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: answer, exact: true }).click();
  await expect(dialog).toHaveCount(0);
}

test("thread shortcut opens Ghostty, echoes input, caps splits and drag, and closes the shell", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  const terminal = page.locator(drawer);
  await expect(terminal).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+j");
  await expect(terminal.locator(input)).toHaveCount(1);
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);
  await terminal.locator(input).focus();
  await page.keyboard.type("goat-wp3-echo");
  await page.keyboard.press("Enter");
  await expect.poll(() => painted(page, "goat-wp3-echo")).toBe(true);

  const split = terminal.getByRole("button", { name: /^Split Terminal Horizontally/ });
  for (const count of [2, 3, 4]) {
    await split.click();
    await expect(terminal.locator(input)).toHaveCount(count);
  }
  await expect(split).toHaveAccessibleName(/max 4 per group/);
  await split.click();
  await expect(terminal.locator(input)).toHaveCount(4);
  expect(await countFrames(page, "terminal_open")).toBe(4);

  const height = () => terminal.evaluate((el) => el.getBoundingClientRect().height);
  const drag = async (y: number) => {
    const box = await terminal.boundingBox();
    expect(box).not.toBeNull();
    await page.mouse.move(box!.x + 20, box!.y + 2);
    await page.mouse.down();
    await page.mouse.move(box!.x + 20, y, { steps: 16 });
    await page.mouse.up();
  };
  await drag(899);
  await expect.poll(height).toBe(180);
  await drag(0);
  await expect.poll(height).toBe(675);

  await terminal.getByRole("button", { name: /^Close Demo Terminal/ }).first().click();
  await answerClose(page, 'Close terminal "Demo Terminal"?', "Confirm");
  await expect(terminal.locator(input)).toHaveCount(3);
  expect(await countFrames(page, "terminal_close")).toBe(1);
  await page.keyboard.press("ControlOrMeta+j");
  await expect(terminal).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("switching threads retains three drawers and replays the evicted shell on return", async ({ page }) => {
  await openThreadPage(page);
  const terminal = page.locator(drawer);
  for (const threadId of ["t-copy", "t-cron"]) {
    await threadRow(page, threadId).click();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(terminal.locator(input)).toHaveCount(1);
  }
  await page.evaluate(async () => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const firstTerminalId = fake.received.find((frame) => frame.type === "subscribe_terminal")!.terminalId!;
    fake.send({ type: "terminal_input", terminalId: firstTerminalId, data: "hidden-replay" });
    await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  });
  expect(await painted(page, "hidden-replay")).toBe(false);
  await threadRow(page, "t-copy").click();
  await expect.poll(() => painted(page, "hidden-replay")).toBe(true);
  // Revisiting t-copy made t-cron the least recently used drawer.
  const evicted = await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const terminalId = fake.terminals.list("t-cron")[0]!.terminalId;
    const subscription = fake.received.find((frame) => frame.type === "subscribe_terminal" && frame.terminalId === terminalId)!;
    return { terminalId, subId: subscription.subId };
  });
  for (const threadId of ["t-billing", "t-csv"]) {
    await threadRow(page, threadId).click();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(terminal.locator(input)).toHaveCount(1);
  }
  await expect(page.locator("[data-thread-terminal-drawer]")).toHaveCount(3);
  await expect.poll(() => page.evaluate((subId) =>
    (window as TerminalTestWindow).__goat2Fake!.received.some((frame) => frame.type === "unsubscribe" && frame.subId === subId),
  evicted.subId)).toBe(true);
  expect(await countFrames(page, "terminal_open")).toBe(4);
  // Output generated while the drawer has no subscription exists only in the host's history.
  await page.evaluate((terminalId) => {
    (window as TerminalTestWindow).__goat2Fake!.send({ type: "terminal_input", terminalId, data: "evicted-replay\r" });
  }, evicted.terminalId);
  expect(await painted(page, "evicted-replay")).toBe(false);
  await threadRow(page, "t-cron").click();
  await expect(terminal.locator(input)).toHaveCount(1);
  await expect.poll(() => painted(page, "evicted-replay")).toBe(true);
  const resubscriptions = await page.evaluate((terminalId) =>
    (window as TerminalTestWindow).__goat2Fake!.received.filter((frame) => frame.type === "subscribe_terminal" && frame.terminalId === terminalId),
  evicted.terminalId);
  expect(resubscriptions).toHaveLength(2);
  expect(resubscriptions[1]!.subId).not.toBe(evicted.subId);
  expect(resubscriptions[1]).not.toHaveProperty("after");
  await expect(page.locator("[data-thread-terminal-drawer]")).toHaveCount(3);
  expect(await countFrames(page, "terminal_open")).toBe(4);
});

test("the drawer follows a replacement shell on its existing subscription until a final exit", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);

  await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const id = fake.received.find((frame) => frame.type === "subscribe_terminal")!.terminalId!;
    fake.terminals.end(id, "signaled");
    fake.terminals.recover(id, { type: "restart", data: "replacement shell" });
  });
  await expect.poll(() => painted(page, "replacement shell")).toBe(true);
  await expect(terminal.locator(input)).toHaveCount(1);
  expect(await countFrames(page, "subscribe_terminal")).toBe(1);
  expect(await countFrames(page, "terminal_close")).toBe(0);

  await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const id = fake.received.find((frame) => frame.type === "subscribe_terminal")!.terminalId!;
    fake.terminals.end(id, "signaled");
    fake.terminals.recover(id, { type: "final", reason: "stopped_by_restart" });
  });
  await expect(terminal.locator(input)).toHaveCount(0);
  expect(await countFrames(page, "subscribe_terminal")).toBe(1);
  expect(await countFrames(page, "terminal_close")).toBe(1);
});

// S13 follow-up 2: text typed right after clicking (or keyboard-focusing) the other split pane reaches that pane whole,
// before its Enter, whether it comes as key presses or as committed text.
test("typing into the other split pane right after focusing it sends the text and then Enter to that pane", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await terminal.getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(terminal.locator(input)).toHaveCount(2);
  const [first, second] = await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const window_ = window as TerminalTestWindow & { __typed?: string[][] };
    window_.__typed = [];
    const handleInput = fake.terminals.input;
    fake.terminals.input = function (message) {
      if (message.type === "terminal_input") window_.__typed!.push([message.terminalId, message.data]);
      return handleInput.call(this, message);
    };
    return fake.terminals.list("t-copy").map(({ terminalId }) => terminalId);
  });
  // Read without draining: a poll that sees only part of the keys (a loaded machine) must not drop them from the next
  // read. The exact sequence is still required; the buffer is cleared once it matched.
  const typed = () => page.evaluate(() => [...(window as TerminalTestWindow & { __typed?: string[][] }).__typed!]);
  const clearTyped = () => page.evaluate(() => { (window as TerminalTestWindow & { __typed?: string[][] }).__typed!.length = 0; });

  await terminal.locator(input).first().focus();
  const box = (await terminal.locator("canvas").nth(1).boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.type("abc");
  await page.keyboard.press("Enter");
  await expect.poll(typed).toEqual([[second, "a"], [second, "b"], [second, "c"], [second, "\r"]]);
  await clearTyped();

  await terminal.locator(input).first().focus();
  await page.keyboard.insertText("xyz");
  await page.keyboard.press("Enter");
  await expect.poll(typed).toEqual([[first, "xyz"], [first, "\r"]]);
});

// P3-T TUI hand-off (seam goat2/terminal/tuiHandoff.tsx): the drawer's "Open session in terminal UI" button.
const HELD = "This session is open in the terminal. Close it or send from there.";
const handoffButton = (page: Page) => page.locator(drawer).locator("[data-tui-handoff]");
// The TUI terminal's tab: hc reports no title until the CLI sets one, so the drawer names it by its id (v1 label
// fallback; the demo host's ids are t<n>), unlike the shell's "Demo Terminal".
const closeTui = /^Close t\d+$/;
// The TUI's terminal_open_tui grid, and the terminal_resize grids the drawer sent for the TUI terminal.
const tuiOpenGrid = (page: Page) => page.evaluate(() => {
  const frame = (window as TerminalTestWindow).__goat2Fake!.received.find((entry) => entry.type === "terminal_open_tui")!;
  return frame.type === "terminal_open_tui" ? { cols: frame.cols, rows: frame.rows } : null;
});
const tuiResizes = (page: Page) => page.evaluate(() => {
  const fake = (window as TerminalTestWindow).__goat2Fake!;
  const tui = fake.terminals.list("t-copy").find((summary) => summary.argv.some((arg) => arg.includes("codex")));
  return fake.received.flatMap((frame) => frame.type === "terminal_resize" && frame.terminalId === tui?.terminalId
    ? [{ cols: frame.cols, rows: frame.rows }] : []);
});
const setEngineRef = (page: Page, threadId: string, engineRef: { driver: string; id: string }) => page.evaluate(
  ([threadId, engineRef]) => (window as TerminalTestWindow).__goat2Fake!.setEngineRef(threadId, engineRef as never),
  [threadId, engineRef] as const);

test("the TUI hand-off is disabled with the host's reason without a session, for other engines and for a running thread", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  const handoff = handoffButton(page);
  await expect(handoff).toHaveCount(1);
  await expect(handoff).toHaveAttribute("aria-disabled", "true");
  await expect(handoff).toHaveAccessibleName("Open session in terminal UI");
  await expect(handoff).toHaveAccessibleDescription("Send a message in this thread to create an engine session first.");
  await setEngineRef(page, "t-copy", { driver: "grok", id: "g-copy" });
  await expect(handoff).toHaveAccessibleDescription("This engine has no terminal UI to resume");
  await handoff.click({ force: true });

  await setEngineRef(page, "t-mem", { driver: "codex", id: "019d-mem" });
  await threadRow(page, "t-mem").click();
  await page.keyboard.press("ControlOrMeta+j");
  await expect(handoff).toHaveCount(1);
  await expect(handoff).toHaveAttribute("aria-disabled", "true");
  await expect(handoff).toHaveAccessibleDescription(
    "Wait for the current run and queued or background work to finish before opening the session in the terminal.");
  await handoff.click({ force: true });
  expect(await countFrames(page, "terminal_open_tui")).toBe(0);
});

test("an idle Codex thread opens its session as a drawer terminal; sends are refused while it runs and go through once it is closed", async ({ page }) => {
  await openThreadPage(page);
  await setEngineRef(page, "t-copy", { driver: "codex", id: "019d-copy" });
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);
  const handoff = handoffButton(page);
  await expect(handoff).not.toHaveAttribute("aria-disabled", "true");
  await handoff.click();
  // A new drawer tab, active (the drawer draws the active tab's panes): the TUI's screen, and the shell's tab beside it.
  await expect.poll(() => painted(page, "GOAT demo terminal UI: /opt/homebrew/bin/codex resume 019d-copy")).toBe(true);
  await expect(terminal.getByRole("button", { name: closeTui })).toHaveCount(1);
  await expect(terminal.getByRole("button", { name: /^Close Demo Terminal/ })).toHaveCount(1);
  expect(await page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.received
    .filter((frame) => frame.type === "terminal_open_tui"))).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  expect(await countFrames(page, "terminal_open")).toBe(1);
  // The TUI starts with the grid of a new drawer tab (Dev check: it got 25 columns): the one its surface then fits.
  const opened = await tuiOpenGrid(page);
  expect(opened).not.toEqual({ cols: 120, rows: 30 });
  await expect.poll(() => tuiResizes(page)).toContainEqual(opened);
  expect((await tuiResizes(page)).every((grid) => grid.cols === opened.cols && grid.rows === opened.rows)).toBe(true);

  // The session's TUI is open: a second hand-off is the host's refusal in the drawer, a send is refused with its message.
  await handoff.click();
  await expect(page.getByRole("alert").filter({ hasText: HELD })).toHaveCount(1);
  const message = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await message.fill("while the TUI runs");
  await message.press("Enter");
  await expect(page.locator('[data-outbox="failed"]')).toContainText("Not sent · " + HELD);
  const accepted = (text: string) => page.evaluate((text) => (window as TerminalTestWindow).__goat2Fake!.world.threads["t-copy"]!.lines
    .some((line) => line.type === "input.accepted" && line.text === text), text);
  expect(await accepted("while the TUI runs")).toBe(false);

  await terminal.getByRole("button", { name: closeTui }).click();
  await answerClose(page, /^Close terminal "t\d+"\?$/, "Confirm");
  await expect(terminal.getByRole("button", { name: closeTui })).toHaveCount(0);
  expect(await countFrames(page, "terminal_close")).toBe(1);
  await message.fill("after the TUI");
  await message.press("Enter");
  await expect.poll(() => accepted("after the TUI")).toBe(true);
});

test("a TUI that starts with a stale grid is resized to the drawer's grid once its surface mounts", async ({ page }) => {
  await openThreadPage(page);
  await setEngineRef(page, "t-copy", { driver: "codex", id: "019d-copy" });
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);
  // Another client's size (the Dev check's 25 columns) reaches the host instead of the drawer's.
  await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const send = fake.send;
    fake.send = function (frame) {
      send.call(this, frame.type === "terminal_open_tui" ? { ...frame, cols: 25, rows: 10 } : frame);
    };
  });
  await handoffButton(page).click();
  await expect.poll(() => painted(page, "GOAT demo terminal UI: /opt/homebrew/bin/codex resume 019d-copy")).toBe(true);
  expect(await tuiOpenGrid(page)).toEqual({ cols: 25, rows: 10 });
  const tuiGrid = () => page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const tui = fake.terminals.list("t-copy").find((summary) => summary.argv.some((arg) => arg.includes("codex")))!;
    return { cols: tui.cols, rows: tui.rows };
  });
  await expect.poll(() => tuiResizes(page)).not.toEqual([]);
  const measured = (await tuiResizes(page)).at(-1)!;
  expect(measured.cols).toBeGreaterThan(25);
  await expect.poll(tuiGrid).toEqual(measured);
});

test("a drawer shortcut pressed during a large paste reaches the shell after the paste", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);
  const terminalInput = page.locator(drawer).locator(input);
  await terminalInput.focus();
  const size = 1024 * 1024;
  const data = await terminalInput.evaluate((element, size) => new Promise<string>((resolve, reject) => {
    const terminals = (window as TerminalTestWindow).__goat2Fake!.terminals;
    const handleInput = terminals.input;
    let data = "";
    const deadline = setTimeout(() => reject(new Error(`no key after ${data.length} units`)), 15_000);
    terminals.input = function (message) {
      handleInput.call(this, message);
      if (message.type !== "terminal_input") return;
      data += message.data;
      if (message.data === "z") {
        clearTimeout(deadline);
        terminals.input = handleInput;
        resolve(data);
      }
    };
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "x".repeat(size));
    element.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
    // The clear shortcut (Ctrl+L) is written by the drawer, outside the surface's own input path.
    setTimeout(() => {
      element.dispatchEvent(new KeyboardEvent("keydown", { key: "l", code: "KeyL", ctrlKey: true, bubbles: true, cancelable: true }));
      element.dispatchEvent(new KeyboardEvent("keydown", { key: "z", code: "KeyZ", bubbles: true, cancelable: true }));
    }, 5);
  }), size);
  expect(data.split("x").length - 1).toBe(size);
  expect(data.lastIndexOf("x")).toBeLessThan(data.indexOf("\f"));
  expect(data.indexOf("\f")).toBeLessThan(data.indexOf("z"));
});

// G34: closing the drawer returns focus to the TipTap composer through its handle, as v1 reruns
// useFocusComposerOnThreadOpen when terminalOpen flips (useFocusComposerOnThreadOpen.ts:18-37), so typing lands there.
test("closing the drawer with the header button or the shortcut puts focus back in the composer", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  const terminal = page.locator(drawer);
  const message = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  const toggle = page.locator("[data-terminal-drawer-toggle]");
  await toggle.click();
  await expect(terminal.locator(input)).toHaveCount(1);
  await terminal.locator(input).focus();
  await toggle.click();
  await expect(terminal).toHaveCount(0);
  await expect(message).toBeFocused();
  await page.keyboard.type("after the button");
  await expect(message).toHaveText("after the button");

  await page.keyboard.press("ControlOrMeta+j");
  await expect(terminal.locator(input)).toBeFocused();
  await page.keyboard.press("ControlOrMeta+j");
  await expect(terminal).toHaveCount(0);
  await expect(message).toBeFocused();
  await page.keyboard.type(" and the shortcut");
  await expect(message).toHaveText("after the button and the shortcut");
});

// G34 review (P3): a drawer that closes by itself, its last terminal ending, leaves focus where the person is typing.
test("a drawer that closes when its last terminal ends leaves focus in another field the person is typing in", async ({ page }) => {
  await openThreadPage(page);
  await threadRow(page, "t-copy").click();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await expect.poll(() => painted(page, "GOAT demo terminal")).toBe(true);
  await page.evaluate(() => {
    const field = document.createElement("input");
    field.setAttribute("data-e2e-elsewhere", "");
    document.body.append(field);
    field.focus();
  });
  await page.evaluate(() => {
    const fake = (window as TerminalTestWindow).__goat2Fake!;
    const id = fake.received.find((frame) => frame.type === "subscribe_terminal")!.terminalId!;
    fake.terminals.end(id, "signaled");
    fake.terminals.recover(id, { type: "final", reason: "stopped_by_restart" });
  });
  await expect(terminal.locator(input)).toHaveCount(0);
  // Two frames for the refocus to have run.
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await expect(page.locator("[data-e2e-elsewhere]")).toBeFocused();
  await expect(page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]')).not.toBeFocused();
});

// G34: the drawer's tallest height is the chat column minus its header and the composer (v1 terminalDrawerLayout.ts:13-25
// with ChatView's composerReservedHeight), capped at 75% of the window: dragged all the way up, it stops at the window cap or
// right under the composer, never over it, also when the composer grows under the open drawer. The header the drawer
// measures is the thread's top bar (data-chat-header inside data-chat-column, v1 ChatView.tsx:3361-3371).
for (const size of [{ width: 760, height: 560 }, { width: 1440, height: 900 }]) {
  test(`the tallest drawer leaves the header and the composer in view at ${size.width}x${size.height}`, async ({ page }) => {
    await openThreadPage(page);
    await threadRow(page, "t-copy").click();
    await page.setViewportSize(size);
    const terminal = page.locator(drawer);
    await page.keyboard.press("ControlOrMeta+j");
    await expect(terminal.locator(input)).toHaveCount(1);
    const layout = () => terminal.evaluate((el) => {
      const header = el.closest("[data-chat-column]")?.querySelector("[data-chat-header]") ?? null;
      const topbar = document.querySelector("[data-thread-frame] [data-topbar]")!.getBoundingClientRect();
      const composer = document.querySelector("[data-chat-column] [data-goat2-composer]")!.getBoundingClientRect();
      const box = el.getBoundingClientRect();
      return {
        headerIsTopbar: header !== null && header.matches("[data-topbar]"),
        topbarBottom: topbar.bottom, windowCap: Math.floor(window.innerHeight * 0.75),
        height: box.height, top: box.top, composerTop: composer.top, composerBottom: composer.bottom,
      };
    });
    type Layout = Awaited<ReturnType<typeof layout>>;
    const tallest = (at: Layout) => at.height === at.windowCap || Math.abs(at.top - at.composerBottom) <= 1;
    const composerShown = (at: Layout) => at.composerTop >= at.topbarBottom && at.composerBottom <= at.top + 0.5;
    const box = await terminal.boundingBox();
    await page.mouse.move(box!.x + 20, box!.y + 2);
    await page.mouse.down();
    await page.mouse.move(box!.x + 20, 0, { steps: 16 });
    await page.mouse.up();
    await expect.poll(async () => tallest(await layout())).toBe(true);
    const before = await layout();
    expect(before.headerIsTopbar).toBe(true);
    expect(composerShown(before)).toBe(true);
    // The composer grows under the open drawer (five more lines): the drawer gives way.
    await page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]').click();
    for (let line = 0; line < 5; line++) await page.keyboard.press("Shift+Enter");
    await expect.poll(async () => { const at = await layout(); return at.composerBottom - at.composerTop; })
      .toBeGreaterThan(before.composerBottom - before.composerTop + 50);
    await expect.poll(async () => { const at = await layout(); return tallest(at) && composerShown(at); }).toBe(true);
    expect((await layout()).height).toBeLessThan(before.height);
  });
}
