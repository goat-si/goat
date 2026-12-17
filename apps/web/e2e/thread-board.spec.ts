// Thread board (Cycle 06) as the right panel's Board tab, on the fake host's fixture board (apps/web/src/host/fake-host/
// boards.ts, owner t-copy): no Board button in the thread header; the needs-you count on the panel toggle; the Board tab
// opened from the panel launcher and from /board; the populated board docked beside the chat in Light and Dark, with a
// #seq preview, Quick steer, the frozen "new" divider and Escape closing only the popover; the thread's composer draft
// kept and editable while the board shows; the sheet below 980px; no console or page errors.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_BOARD_SHOTS_DIR;
const DRAFT = "Draft typed before opening the board";

function trackErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (message) => { if (message.type() === "error") errors.push("console: " + message.text()); });
  page.on("pageerror", (error) => errors.push("page: " + error.message));
  return errors;
}

async function openFixtureThread(page: Page) {
  await page.goto("/?fake=1NEM-1");
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid="sidebar-row-card"]');
  if (!(await row.isVisible())) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await row.click();
  await expect(page.locator("[data-chat-column]").first()).toBeVisible();
}

const composer = (page: Page) => page.locator('[data-chat-column] [data-goat2-composer-editor="true"]').first();

for (const theme of ["light", "dark"] as const) {
  test("thread board in the right panel in " + theme, async ({ page }, info) => {
    const errors = trackErrors(page);
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await openFixtureThread(page);

    const editor = composer(page);
    await editor.click();
    await page.keyboard.type(DRAFT);
    await expect(editor).toContainText(DRAFT);

    // The header holds no Board button; the closed panel's toggle carries what needs the person.
    await expect(page.locator("[data-board-entry]")).toHaveCount(0);
    const toggle = page.locator("[data-right-panel-toggle]").first();
    const toggleCount = toggle.locator('[data-board-count-placement="toggle"]');
    await expect(toggleCount).toHaveAttribute("data-board-count", /^[1-9]\d*$/);
    await expect(toggle).toHaveAttribute("aria-describedby", "board-panel-toggle-count");

    // Open the panel and choose Board in its launcher, beside Files and Browser.
    await toggle.click();
    await expect(page.getByRole("button", { name: /^Files F$/ })).toBeVisible();
    await page.getByRole("button", { name: /^Board O$/ }).click();
    const tab = page.getByRole("tab", { name: "Board" });
    await expect(tab).toHaveAttribute("aria-selected", "true");
    const tabCount = page.locator('[data-right-panel-tab] [data-board-count-placement="tab"]');
    await expect(tabCount).toHaveAttribute("data-board-count", /^[1-9]\d*$/);
    await expect(tab).toHaveAttribute("aria-describedby", (await tabCount.getAttribute("id"))!);

    const board = page.locator('[data-right-panel="board"] [data-board-overview]');
    await expect(board).toHaveAttribute("data-board-status", "ready");
    await expect(board.locator("[data-board-goal]")).toContainText("Ship the board view");
    await expect(board.locator("[data-board-outcome]")).toHaveCount(4);
    await expect(board.locator("[data-board-attention-item]").first()).toBeVisible();
    await expect(board.locator("[data-board-new-divider]")).toHaveCount(1);
    await expect(board.locator("[data-board-external]").first()).toBeVisible();
    // External text is shown as text: no element was made from it.
    await expect(board.locator("[data-board-timeline] img")).toHaveCount(0);

    // Docked: the chat column stays visible and live beside the board, nothing covers or disables it.
    const chat = page.locator("[data-chat-column]").first();
    await expect(chat).toBeVisible();
    const chatBox = (await chat.boundingBox())!;
    const boardBox = (await board.boundingBox())!;
    expect(boardBox.x).toBeGreaterThanOrEqual(chatBox.x + chatBox.width - 1);
    expect(boardBox.width).toBeGreaterThanOrEqual(320);
    expect(await chat.evaluate((element) => element.closest("[inert]") === null)).toBe(true);
    // No sideways overflow at panel width.
    expect(await board.locator(".board-overview__body").evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
    await expect(editor).toContainText(DRAFT);

    // Top of the board: goal, what needs the person (with a #seq preview), outcomes and members.
    const attentionLink = board.locator("[data-board-attention] [data-board-seq-link]").first();
    const attentionSeq = await attentionLink.getAttribute("data-board-seq-link");
    await attentionLink.hover();
    await expect(board.locator('[data-board-attention] [data-board-seq-preview="' + attentionSeq + '"]')).toBeVisible();
    if (SHOTS) await page.screenshot({ path: SHOTS + "/board-panel-" + theme + ".png", animations: "disabled" });

    // Activity: the frozen "new" divider and a #seq reference inside an event, previewed as plain text.
    await board.locator("[data-board-new-divider]").scrollIntoViewIfNeeded();
    const link = board.locator('[data-board-timeline] [data-board-seq-link="3"]').first();
    await link.hover();
    await expect(board.locator('[data-board-timeline] [data-board-seq-preview="3"]')).toContainText("Which empty state");
    await link.click();
    await expect(board.locator('[data-board-seq="3"]')).toHaveAttribute("data-highlighted", "true");
    await page.mouse.move(400, 120);

    const steer = board.locator("[data-board-members] [data-board-steer-open]").first();
    await steer.click();
    const popover = board.locator("[data-board-steer]");
    await expect(popover).toBeVisible();
    await popover.locator("textarea").fill("Please keep the receipts in order.");
    if (SHOTS) await page.screenshot({ path: SHOTS + "/board-panel-steer-" + theme + ".png", animations: "disabled" });

    // Escape closes the popover and leaves the docked board in place.
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(board).toBeVisible();

    // The composer kept its draft and still takes typing while the board shows.
    await editor.click();
    await page.keyboard.press("End");
    await page.keyboard.type(" and more");
    await expect(editor).toContainText(DRAFT + " and more");
    await expect(board).toBeVisible();

    // Closing the Board tab leaves the draft as it was.
    await tab.hover();
    await page.locator('[data-right-panel-tab] button[aria-label="Close Board"]').click();
    await expect(board).toHaveCount(0);
    await expect(editor).toContainText(DRAFT + " and more");

    // /board opens the Board tab again; a second /board closes the panel.
    await editor.click();
    await page.keyboard.press("ControlOrMeta+A");
    await page.keyboard.press("Backspace");
    await page.keyboard.type("/board");
    await expect(page.locator('[data-composer-item-id="slash:board"]')).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(tab).toHaveAttribute("aria-selected", "true");
    await expect(board).toHaveAttribute("data-board-status", "ready");
    await expect(editor).not.toContainText("/board");
    await page.keyboard.type("/board");
    await page.keyboard.press("Enter");
    await expect(board).toHaveCount(0);
    await expect(toggle).toBeVisible();

    expect(errors, "console and page errors").toEqual([]);
    info.annotations.push({ type: "theme", description: theme });
  });
}

test("thread board in the right panel sheet below 980px keeps the draft", async ({ page }) => {
  const errors = trackErrors(page);
  await page.setViewportSize({ width: 900, height: 800 });
  await openFixtureThread(page);
  const editor = composer(page);
  await editor.click();
  await page.keyboard.type(DRAFT);
  await page.locator("[data-right-panel-toggle]").first().click();
  await page.getByRole("button", { name: /^Board O$/ }).click();
  const board = page.locator('[data-right-panel="board"] [data-board-overview]');
  await expect(board).toHaveAttribute("data-board-status", "ready");
  await expect(board.locator("[data-board-goal]")).toContainText("Ship the board view");
  if (SHOTS) await page.screenshot({ path: SHOTS + "/board-panel-sheet.png", animations: "disabled" });
  await page.locator("[data-right-panel-toggle]").first().click({ force: true }).catch(() => undefined);
  await page.keyboard.press("Escape");
  await expect(editor).toContainText(DRAFT);
  expect(errors, "console and page errors").toEqual([]);
});

test("opens Studio Mac’s populated board from /board and follows a member on that machine", async ({ page }) => {
  const errors = trackErrors(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=remote-project-scripts");
  await expect(page.getByRole("heading", { name: "Update onboarding copy" })).toBeVisible();
  await expect(page.locator('[data-board-count-placement="toggle"]')).toBeVisible();
  await composer(page).click();
  await page.keyboard.type("/board");
  await page.locator('[data-composer-item-id="slash:board"]').click();
  const board = page.locator('[data-board-overview="brd_t-copy"]');
  await expect(board).toHaveAttribute("data-board-status", "ready");
  await expect(board.locator("[data-board-goal]")).toContainText("Ship the board view");
  await expect(board.locator("[data-board-members]")).toContainText("Review #7712");
  if (SHOTS) await page.screenshot({ path: SHOTS + "/board-panel-remote.png", animations: "disabled" });
  await board.getByRole("button", { name: "Manage live work: Review #7712" }).click();
  await board.getByRole("menuitem", { name: "Open thread" }).click();
  await expect(page.getByRole("heading", { name: "Review #7712" })).toBeVisible();
  expect(errors).toEqual([]);
});
