import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

// P3-T panel move (PRD part3/sidebar.md P3-T done criterion 3, standalone S13): the header's terminal drawer toggle,
// and a drawer terminal moved to a right-panel tab and back keeps its session: no new terminal_open, the same host
// subscription (no resubscribe or reset), its earlier output, and only one place draws it.

interface TerminalTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received" | "send" | "terminals">;
  __terminalPaints?: string[];
}

type Owner = "drawer" | "right-panel";
const input = 'textarea[aria-label="Terminal input"]';
const inputsOf = (page: Page, owner: Owner) => page.locator(`[data-terminal-owner="${owner}"]:visible ${input}`);
const frames = (page: Page) => page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.received
  .map((frame) => ({ type: frame.type, terminalId: "terminalId" in frame ? frame.terminalId : undefined, subId: "subId" in frame ? frame.subId : undefined })));
const painted = (page: Page, owner: Owner, text: string) => page.evaluate(([who, value]) =>
  Boolean((window as TerminalTestWindow).__terminalPaints?.some((line) => line.startsWith(`${who}:`) && line.includes(value!))), [owner, text]);
const clearPaints = (page: Page) => page.evaluate(() => { (window as TerminalTestWindow).__terminalPaints!.length = 0; });
/** The label the drawer's terminal sidebar shows for its active terminal (v1 TerminalGroup row). */
const activeDrawerLabel = async (page: Page) =>
  (await page.locator('[data-terminal-owner="drawer"]:visible .group\\/tab.bg-accent button span.truncate').textContent())!;
const panelTab = (page: Page, name: string) => page.getByRole("tab", { name, exact: true });
// The tab's x is a mouse-only control beside the tab (aria-hidden; the keyboard closes a tab with Delete), so it is
// found by its label rather than by role.
const closePanelTab = (page: Page, name: string) =>
  page.locator("[data-right-panel-tabbar]").locator(`button[aria-label="Close ${name}"]`);
/** Answers the app's close question: v1 ConfirmDialogHost, mounted at the app root (it replaced window.confirm). */
async function answerClose(page: Page, title: string, answer: "Confirm" | "Cancel") {
  const dialog = page.getByRole("alertdialog", { name: title });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: answer, exact: true }).click();
  await expect(dialog).toHaveCount(0);
}

async function openThread(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    const paints: string[] = [];
    (window as TerminalTestWindow).__terminalPaints = paints;
    const fill = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
      const owner = this.canvas.closest<HTMLElement>("[data-terminal-owner]")?.dataset.terminalOwner;
      if (owner) {
        if (paints.length >= 2048) paints.shift();
        paints.push(`${owner}:${text}`);
      }
      if (maxWidth === undefined) fill.call(this, text, x, y);
      else fill.call(this, text, x, y, maxWidth);
    };
  });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
}

test("header toggle opens the drawer; a split pane moves to a right-panel tab and back on the same session", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);

  // 1. The header's terminal button is v1's "Toggle terminal drawer" with v1's shortcut label.
  const toggle = page.locator("[data-terminal-drawer-toggle]");
  await expect(toggle).toHaveAccessibleName("Toggle terminal drawer");
  await expect(toggle).toHaveAttribute("title", /^Toggle terminal drawer \(.+\)$/);
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect.poll(() => painted(page, "drawer", "GOAT demo terminal")).toBe(true);

  // 2. Split to two and type into the new pane.
  const drawer = page.locator('[data-terminal-owner="drawer"]:visible');
  await drawer.getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(inputsOf(page, "drawer")).toHaveCount(2);
  const moved = await page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.terminals.list("t-copy")[1]!.terminalId);
  await inputsOf(page, "drawer").nth(1).focus();
  await page.keyboard.type("before-move-echo");
  await page.keyboard.press("Enter");
  await expect.poll(() => painted(page, "drawer", "before-move-echo")).toBe(true);
  const subscription = (await frames(page)).filter((frame) => frame.type === "subscribe_terminal" && frame.terminalId === moved);
  expect(subscription).toHaveLength(1);
  const label = await activeDrawerLabel(page);
  expect(label).toBe("Demo Terminal");

  // 3. Move the pane to a right-panel tab. Output the host writes in the same task as the click is not lost.
  await clearPaints(page);
  await page.evaluate((terminalId) => {
    (window as TerminalTestWindow).__goat2Fake!.send({ type: "terminal_input", terminalId, data: "during-move-output\r" });
    document.querySelector<HTMLButtonElement>('button[aria-label="Move terminal to right panel"]')!.click();
  }, moved);
  await expect(inputsOf(page, "right-panel")).toHaveCount(1);
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect(page.locator("[data-right-panel-tabbar]")).toBeVisible();
  // The tab is named as the drawer named the same session (v1 ChatView.tsx:902-910), never by its host address.
  await expect(panelTab(page, label)).toBeVisible();
  await expect(panelTab(page, moved)).toHaveCount(0);
  await expect.poll(() => painted(page, "right-panel", "before-move-echo")).toBe(true);
  await expect.poll(() => painted(page, "right-panel", "during-move-output")).toBe(true);

  // Keep typing into the same session from the tab; only the tab draws it.
  await inputsOf(page, "right-panel").focus();
  await page.keyboard.type("after-move-typed");
  await page.keyboard.press("Enter");
  await expect.poll(() => painted(page, "right-panel", "after-move-typed")).toBe(true);
  expect(await painted(page, "drawer", "after-move-typed")).toBe(false);
  const typed = (await frames(page)).filter((frame) => frame.type === "terminal_input");
  expect(typed.at(-1)?.terminalId).toBe(moved);

  // 4. Move it back: the tab closes with its last terminal; the drawer takes it back into the split it came from (S13
  // follow-up 4: not a group of its own), lists both terminals in its sidebar and draws the moved one again from its buffer.
  await clearPaints(page);
  await page.getByRole("button", { name: "Move terminal to drawer" }).click();
  await expect(inputsOf(page, "right-panel")).toHaveCount(0);
  await expect(inputsOf(page, "drawer")).toHaveCount(2);
  await expect(drawer.getByRole("button", { name: /^Close Demo Terminal/ })).toHaveCount(2);
  await expect.poll(() => painted(page, "drawer", "after-move-typed")).toBe(true);
  // (The tab may repaint once as it loses focus to the click, before it unmounts; output after the move is drawn once.)
  await clearPaints(page);
  await page.evaluate((terminalId) => {
    (window as TerminalTestWindow).__goat2Fake!.send({ type: "terminal_input", terminalId, data: "after-return-output\r" });
  }, moved);
  await expect.poll(() => painted(page, "drawer", "after-return-output")).toBe(true);
  expect(await painted(page, "right-panel", "after-return-output")).toBe(false);

  // One session throughout: two terminal_open in all, one subscription for the moved terminal, never unsubscribed.
  const all = await frames(page);
  expect(all.filter((frame) => frame.type === "terminal_open")).toHaveLength(2);
  expect(all.filter((frame) => frame.type === "subscribe_terminal" && frame.terminalId === moved)).toHaveLength(1);
  expect(all.some((frame) => frame.type === "unsubscribe" && frame.subId === subscription[0]!.subId)).toBe(false);
  expect(all.filter((frame) => frame.type === "terminal_close")).toHaveLength(0);

  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await expect(inputsOf(page, "drawer")).toHaveCount(0);
  expect(errors).toEqual([]);
});

/** The host's running terminals for the thread (one that ended on its own stays listed as not live, as in the real
 * host's core; one a person closed is removed). */
const listed = (page: Page) => page.evaluate(() =>
  (window as TerminalTestWindow).__goat2Fake!.terminals.list("t-copy").filter(({ live }) => live).map(({ terminalId }) => terminalId));

/** Opens the drawer, splits it to two terminals and moves the second one to a right-panel tab; returns its id and the
 * label the drawer showed for it, which its tab carries. */
async function moveSecondTerminalToPanel(page: Page): Promise<{ moved: string; label: string }> {
  await openThread(page);
  await page.locator("[data-terminal-drawer-toggle]").click();
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await page.locator('[data-terminal-owner="drawer"]:visible').getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(inputsOf(page, "drawer")).toHaveCount(2);
  const moved = (await listed(page))[1]!;
  const label = await activeDrawerLabel(page);
  await page.getByRole("button", { name: "Move terminal to right panel" }).click();
  await expect(inputsOf(page, "right-panel")).toHaveCount(1);
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect(panelTab(page, label)).toBeVisible();
  await expect(panelTab(page, moved)).toHaveCount(0);
  return { moved, label };
}

// v1 useRightPanelSurfaceClose: closing a terminal tab asks, then closes the tab's host terminals.
// S13 follow-up 3: the tab's action row (the lifted drawer's floating group) does not cover the first output line.
test("a terminal tab draws its output below its action row", async ({ page }) => {
  await openThread(page);
  await page.locator("[data-terminal-drawer-toggle]").click();
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await page.getByRole("button", { name: "Move terminal to right panel" }).click();
  await expect(inputsOf(page, "right-panel")).toHaveCount(1);
  await expect.poll(() => painted(page, "right-panel", "GOAT demo terminal")).toBe(true);
  const panel = page.locator('[data-terminal-owner="right-panel"]:visible');
  const actions = await panel.getByRole("button", { name: /^Split Terminal Horizontally/ }).locator("..").boundingBox();
  const canvas = await panel.locator("canvas").first().boundingBox();
  expect(actions).not.toBeNull();
  expect(canvas).not.toBeNull();
  expect(canvas!.y).toBeGreaterThanOrEqual(actions!.y + actions!.height);
  // The drawer keeps v1's floating group over its viewport.
  await panel.getByRole("button", { name: "Move terminal to drawer" }).click();
  const drawer = page.locator('[data-terminal-owner="drawer"]:visible');
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  const drawerCanvas = await drawer.locator("canvas").first().boundingBox();
  const drawerBox = await drawer.boundingBox();
  expect(drawerCanvas!.y).toBeLessThan(drawerBox!.y + 8);
});

test("closing a terminal tab asks first; cancel keeps it, confirm closes its host terminal", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const { moved, label } = await moveSecondTerminalToPanel(page);
  const [kept] = await listed(page);

  await closePanelTab(page, label).click();
  await answerClose(page, 'Close terminal "Demo Terminal"?', "Cancel");
  await expect(inputsOf(page, "right-panel")).toHaveCount(1);
  expect(await listed(page)).toEqual([kept, moved]);
  expect((await frames(page)).filter((frame) => frame.type === "terminal_close")).toHaveLength(0);

  await closePanelTab(page, label).click();
  await answerClose(page, 'Close terminal "Demo Terminal"?', "Confirm");
  await expect.poll(() => listed(page)).toEqual([kept]);
  expect((await frames(page)).filter((frame) => frame.type === "terminal_close").map((frame) => frame.terminalId)).toEqual([moved]);
  // Drawn nowhere: the tab (its last one) is gone with the panel, and the drawer still shows only the terminal it kept.
  await expect(page.locator("[data-right-panel-tabbar]")).toHaveCount(0);
  await expect(inputsOf(page, "right-panel")).toHaveCount(0);
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect(page.locator('[data-terminal-owner="drawer"]:visible').getByRole("button", { name: /^Close Demo Terminal/ })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("close all closes the terminal tabs' host terminals without the single-tab question (v1)", async ({ page }) => {
  const dialogs: string[] = [];
  page.on("dialog", (dialog) => { dialogs.push(dialog.message()); void dialog.dismiss(); });
  const { moved, label } = await moveSecondTerminalToPanel(page);
  const [kept] = await listed(page);
  await panelTab(page, label).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Close all" }).click();
  await expect.poll(() => listed(page)).toEqual([kept]);
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  expect((await frames(page)).filter((frame) => frame.type === "terminal_close").map((frame) => frame.terminalId)).toEqual([moved]);
  await expect(page.locator("[data-right-panel-tabbar]")).toHaveCount(0);
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  expect(dialogs).toEqual([]);
});

test("a terminal tab whose terminal the host no longer lists closes", async ({ page }) => {
  const { moved, label } = await moveSecondTerminalToPanel(page);
  await expect(panelTab(page, label)).toBeVisible();
  // Close the drawer so the fresh fake host after the reload gets no terminal of its own, then load the page again with
  // a new fake host (the address bar no longer carries ?fake=): the tab is still stored on this device, the host lists
  // no terminal.
  await page.locator("[data-terminal-drawer-toggle]").click();
  await page.goto("/?fake=1NEM-1");
  const fresh = page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]');
  if (!(await fresh.isVisible())) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await fresh.click();
  await expect.poll(() => frames(page).then((all) => all.some((frame) => frame.type === "terminal_list"))).toBe(true);
  await expect(panelTab(page, label)).toHaveCount(0);
  await expect(panelTab(page, moved)).toHaveCount(0);
  await expect(page.locator("[data-right-panel-tabbar]")).toHaveCount(0);
  expect(await listed(page)).toEqual([]);
});


// Review r2 finding 1: the host lists every terminal of the thread that ended on its own too (live: false); one a person
// closed is removed (S13 follow-up 1). A relist must not bring back a terminal the person closed, adopt one finished
// elsewhere, or keep a watch on a finished one no place draws; a finished one still in the saved layout stays in it and
// its pane draws it, as in v1 (whose exit rule then closes it).
test("a closed terminal does not come back on a relist; a shell that ended while away is drawn from the layout", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openThread(page);
  const toggle = page.locator("[data-terminal-drawer-toggle]");
  await toggle.click();
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect.poll(() => painted(page, "drawer", "GOAT demo terminal")).toBe(true);

  // Three panes: the first stays live, the second will end while this client is away, the person closes the third.
  const drawer = page.locator('[data-terminal-owner="drawer"]:visible');
  await drawer.getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(inputsOf(page, "drawer")).toHaveCount(2);
  await drawer.getByRole("button", { name: /^Split Terminal Horizontally/ }).click();
  await expect(inputsOf(page, "drawer")).toHaveCount(3);
  const [live, ended, closed] = await listed(page);
  await inputsOf(page, "drawer").nth(1).focus();
  await page.keyboard.type("before-it-ended");
  await page.keyboard.press("Enter");
  await expect.poll(() => painted(page, "drawer", "before-it-ended")).toBe(true);
  // The host removes the closed terminal's record.
  await drawer.getByRole("button", { name: /^Close Demo Terminal/ }).nth(2).click();
  await answerClose(page, 'Close terminal "Demo Terminal"?', "Confirm");
  await expect.poll(() => listed(page)).toEqual([live, ended]);
  await expect(inputsOf(page, "drawer")).toHaveCount(2);

  // While this client is away: another device opens and closes a terminal of the thread, and the drawer's shell ends.
  const elsewhere = await page.evaluate((thread) => {
    const fake = (window as TerminalTestWindow).__goat2Fake! as unknown as FakeHost;
    fake.drop();
    const { terminalId } = fake.terminals.open({ type: "terminal_open", threadId: thread, cols: 80, rows: 24 } as never, "/repo");
    fake.terminals.close(terminalId);
    return terminalId;
  }, "t-copy");
  await page.evaluate((terminalId) => {
    const fake = (window as TerminalTestWindow).__goat2Fake! as unknown as FakeHost;
    fake.terminals.end(terminalId, "exited");
  }, ended!);
  // The client tells its listeners once per animation frame: let the registry see the drop before the reconnect.
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const before = (await frames(page)).length;
  await page.evaluate(() => ((window as TerminalTestWindow).__goat2Fake! as unknown as FakeHost).reconnect());

  // The relist. The layout's finished shell is not dropped: its pane draws it again and v1's exit rule closes it
  // (ThreadTerminalDrawer "Process exited", then onSessionExited).
  await expect.poll(() => frames(page).then((all) => all.slice(before).some((frame) => frame.type === "terminal_list"))).toBe(true);
  await expect.poll(() => frames(page).then((all) => all.slice(before)
    .some((frame) => frame.type === "terminal_close" && frame.terminalId === ended))).toBe(true);
  expect((await frames(page)).slice(before).some((frame) => frame.type === "subscribe_terminal" && frame.terminalId === ended)).toBe(true);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  // The closed terminal and the one closed elsewhere are not adopted and get no host watch.
  const after = (await frames(page)).slice(before);
  expect(after.filter((frame) => frame.type === "subscribe_terminal" && (frame.terminalId === closed || frame.terminalId === elsewhere)))
    .toEqual([]);
  expect(after.filter((frame) => frame.type === "terminal_close" && (frame.terminalId === closed || frame.terminalId === elsewhere)))
    .toEqual([]);
  await expect(drawer.getByRole("button", { name: /^Close Demo Terminal/ })).toHaveCount(0);
  expect(errors).toEqual([]);
});

