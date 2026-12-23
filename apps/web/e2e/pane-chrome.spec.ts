// Pane chrome shared by the bot home's split, the thread multiplexer and the Terminals workspace: the bars line up, the
// divider previews a drag and takes it back on Escape, and the keyboard follows a pane that is focused or swapped by chord.
import { expect, test, type Locator, type Page } from "@playwright/test";

const height = async (locator: Locator) => (await locator.boundingBox())!.height;
const bottom = async (locator: Locator) => { const box = (await locator.boundingBox())!; return box.y + box.height; };
const middle = async (locator: Locator) => { const box = (await locator.boundingBox())!; return { x: box.x + box.width / 2, y: box.y + box.height / 2 }; };

/** Drags the divider by dx and leaves the button down. */
async function dragBy(page: Page, divider: Locator, dx: number) {
  const from = await middle(divider);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x + dx, from.y, { steps: 6 });
}

test("the bot home's split has one 36px header, flush with the tab bar, and a divider Escape takes back", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  const opener = page.getByRole("button", { name: "Split thread" });
  await opener.waitFor();
  await page.keyboard.press("ControlOrMeta+Alt+Backslash");
  const dialog = page.getByRole("dialog", { name: "Split thread" });
  await expect(dialog.getByRole("combobox")).toBeFocused();
  await expect(dialog.getByRole("option").nth(1)).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  const pane = page.locator("[data-split-thread-pane]");
  const header = pane.locator("[data-split-header]");
  await expect(header).toHaveCount(1);
  expect(await height(header)).toBe(36);
  expect(Math.abs((await bottom(header)) - (await bottom(page.locator(".bct-bar"))))).toBeLessThanOrEqual(0.5);
  for (const button of await header.locator(".goat2-pane-btn").all()) expect(await height(button)).toBe(24);

  const divider = page.getByRole("separator", { name: "Resize thread pane" });
  const start = await divider.getAttribute("aria-valuenow");
  await dragBy(page, divider, -80);
  await expect(divider).not.toHaveAttribute("aria-valuenow", start!);
  await page.keyboard.press("Escape");
  await expect(divider).toHaveAttribute("aria-valuenow", start!);
  await page.mouse.up();
  await expect(divider).toHaveAttribute("aria-valuenow", start!);
  await expect(pane).toBeVisible();

  await divider.dblclick();
  const main = (await page.locator("[data-split-main]").boundingBox())!.width;
  const side = (await page.locator("[data-split-panel]").boundingBox())!.width;
  expect(Math.abs(main - side)).toBeLessThanOrEqual(2);

  const reply = pane.getByRole("textbox", { name: "Message" });
  await reply.click();
  // The bot's own composer waits for a decision and takes no focus, so the keyboard lands on another control of its side.
  await page.keyboard.press("ControlOrMeta+Alt+ArrowLeft");
  await expect(page.locator("[data-split-main]:focus-within")).toHaveAttribute("data-pane-focused", "true");
  await page.keyboard.press("ControlOrMeta+Alt+ArrowRight");
  await expect(reply).toBeFocused();
});

test("thread panes: typing follows a pane focused or swapped by chord, twice in a row", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  await row.waitFor();
  const from = await middle(row);
  const box = (await stage.boundingBox())!;
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x + 30, from.y + 12, { steps: 4 });
  await page.mouse.move(box.x + box.width - 30, box.y + box.height * 0.3, { steps: 12 });
  await page.mouse.up();
  const panes = page.locator("[data-mux-pane-id]");
  await expect(panes).toHaveCount(2);
  expect(await height(panes.first().locator(".goat-mux-pane-header"))).toBe(28);
  const [left, right] = [await panes.nth(0).getAttribute("data-mux-pane-id"), await panes.nth(1).getAttribute("data-mux-pane-id")];
  const focused = page.locator("[data-mux-pane-id]:focus-within");

  await panes.nth(0).getByRole("textbox", { name: "Message" }).click();
  await page.keyboard.press("ControlOrMeta+Alt+ArrowRight");
  await expect(focused).toHaveAttribute("data-mux-pane-id", right!);
  for (const [key, order] of [["ArrowLeft", [right, left]], ["ArrowRight", [left, right]]] as const) {
    await page.keyboard.press("ControlOrMeta+Alt+Shift+" + key);
    await expect.poll(() => panes.evaluateAll((all) => all.map((pane) => pane.getAttribute("data-mux-pane-id")))).toEqual(order);
    await expect(focused).toHaveAttribute("data-mux-pane-id", right!);
    await expect(focused).toHaveAttribute("data-focused", "true");
  }
  await page.keyboard.type("still here");
  await expect(panes.nth(1).getByRole("textbox", { name: "Message" })).toContainText("still here");

  // The same from the pane menu, and Rename leaves the field open for typing.
  await panes.nth(1).locator("[data-mux-pane-action=more]").click();
  await page.locator("[data-mux-pane-swap=left]").click();
  await expect(panes.nth(0)).toHaveAttribute("data-mux-pane-id", right!);
  await expect(focused).toHaveAttribute("data-mux-pane-id", right!);
  await panes.nth(0).locator("[data-mux-pane-action=more]").click();
  await page.locator("[data-mux-pane-rename]").click();
  await expect(panes.nth(0).locator(".goat-mux-pane-header input")).toBeFocused();
});

test("terminal panes: the shell under the chord gets the keys, and Escape ends a divider drag", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-mux-stage]").waitFor();
  await page.locator("[data-rail-terminals]").click();
  await page.locator("[data-terminals-empty] [data-launcher-location]").first().click();
  const panes = page.locator("[data-terminals-pane-kind=terminal]");
  await panes.first().locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+d");
  await expect(panes).toHaveCount(2);
  expect(await height(page.locator(".goat-terminals-tabbar"))).toBe(36);
  expect(await height(panes.first().locator(".goat-terminals-pane-header"))).toBe(28);
  await panes.nth(1).locator("canvas").click();
  const ids = () => panes.evaluateAll((all) => all.map((pane) => pane.getAttribute("data-terminals-pane")));
  const [left, right] = await ids();
  const focused = page.locator("[data-terminals-pane]:focus-within");
  await page.keyboard.press("ControlOrMeta+Alt+ArrowLeft");
  await expect(focused).toHaveAttribute("data-terminals-pane", left!);
  for (const [key, order] of [["ArrowRight", [right, left]], ["ArrowLeft", [left, right]]] as const) {
    await page.keyboard.press("ControlOrMeta+Alt+Shift+" + key);
    await expect.poll(ids).toEqual(order);
    await expect(focused).toHaveAttribute("data-terminals-pane", left!);
  }

  const divider = page.locator("[data-terminals-divider]");
  const width = async () => Math.round((await panes.first().boundingBox())!.width);
  const start = await width();
  await dragBy(page, divider, 120);
  await expect.poll(width).toBeGreaterThan(start + 100);
  await page.keyboard.press("Escape");
  await expect.poll(width).toBe(start);
  await page.mouse.up();
  await dragBy(page, divider, 120);
  await page.mouse.up();
  await expect.poll(width).toBeGreaterThan(start + 100);
  await expect(focused).toHaveAttribute("data-terminals-pane", left!);
  await page.keyboard.press("ControlOrMeta+Shift+Equal");
  await expect.poll(width).toBe(start);
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 1440, height: 900 } });

  /** Every point across a button's own box, and just beyond it, belongs to that button. */
  const stolen = (buttons: Locator) => buttons.evaluateAll((all) => all.flatMap((button) => {
    const box = button.getBoundingClientRect();
    return [0.1, 0.3, 0.5, 0.7, 0.9].filter((at) => !button.contains(document.elementFromPoint(box.left + box.width * at, box.top + box.height / 2))).map((at) => button.getAttribute("aria-label") + " at " + at);
  }));

  test("a tap reaches the button under the finger and never its neighbour", async ({ page }) => {
    await page.goto("/?fake=2R-1");
    expect(await page.evaluate(() => matchMedia("(pointer: coarse)").matches)).toBe(true);
    await page.locator("[data-split-opener]").tap();
    await page.getByRole("dialog", { name: "Split thread" }).getByRole("option").first().tap();
    const actions = page.locator("[data-split-header] .goat2-pane-btn");
    await expect(actions).toHaveCount(4);
    expect(await stolen(actions)).toEqual([]);
    expect(await stolen(page.locator("[data-topbar] .goat2-chrome-btn"))).toEqual([]);

    // The Close of a chat tab that is not active is not drawn, so a tap there opens the tab.
    await page.locator("[data-bot-chat-new]").tap();
    const tabs = page.locator("[data-bot-chat-tab]");
    await expect(tabs).toHaveCount(2);
    await tabs.first().tap();
    const second = tabs.nth(1);
    const box = (await second.boundingBox())!;
    await second.tap({ position: { x: box.width - 12, y: box.height / 2 } });
    await expect(tabs).toHaveCount(2);
    await expect(second).toHaveAttribute("aria-selected", "true");
  });

  test("a tap anywhere on an inactive terminal tab opens it", async ({ page }) => {
    await page.goto("/?fake=1NEM-1");
    await page.locator("[data-mux-stage]").waitFor();
    await page.locator("[data-rail-terminals]").tap();
    await page.locator("[data-terminals-empty] [data-launcher-location]").first().tap();
    await expect(page.locator("[data-terminals-pane-kind=terminal]")).toHaveCount(1);
    await page.locator("[data-terminals-new-tab]").tap();
    const tabs = page.locator("[data-terminals-tab]");
    await expect(tabs).toHaveCount(2);
    const first = tabs.first();
    await expect(first).toHaveAttribute("data-terminals-active", "false");
    const box = (await first.boundingBox())!;
    await first.tap({ position: { x: box.width - 12, y: box.height / 2 } });
    await expect(first).toHaveAttribute("data-terminals-active", "true");
    await expect(tabs).toHaveCount(2);
  });
});
