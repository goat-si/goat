// Thread board (Cycle 06) on the fake host's fixture board (apps/web/src/host/fake-host/boards.ts, owner t-copy):
// the populated overview in Light and Dark, a #seq preview, Quick steer, the frozen "new" divider, Escape order, and the
// thread's composer draft kept across opening and closing the board, with no console or page errors.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_BOARD_SHOTS_DIR;
const DRAFT = "Draft typed before opening the board";

async function openFixtureThread(page: Page) {
  await page.goto("/?fake=1NEM-1");
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid="sidebar-row-card"]');
  if (!(await row.isVisible())) await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await row.click();
  await expect(page.locator("[data-chat-column]").first()).toBeVisible();
}

for (const theme of ["light", "dark"] as const) {
  test("thread board overview in " + theme, async ({ page }, info) => {
    const errors: string[] = [];
    page.on("console", (message) => { if (message.type() === "error") errors.push("console: " + message.text()); });
    page.on("pageerror", (error) => errors.push("page: " + error.message));
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await openFixtureThread(page);

    const editor = page.locator('[data-chat-column] [data-goat2-composer-editor="true"]').first();
    await editor.click();
    await page.keyboard.type(DRAFT);
    await expect(editor).toContainText(DRAFT);

    const entry = page.locator("[data-header-actions] [data-board-entry]");
    await expect(entry).toBeVisible();
    await expect(entry.locator("[data-board-entry-count]")).toHaveText(/\d+/);
    await entry.click();

    const board = page.locator("[data-board-overview]");
    await expect(board).toHaveAttribute("data-board-status", "ready");
    await expect(board.locator("[data-board-goal]")).toContainText("Ship the board view");
    await expect(board.locator("[data-board-outcome]")).toHaveCount(4);
    await expect(board.locator("[data-board-attention-item]").first()).toBeVisible();
    await expect(board.locator("[data-board-new-divider]")).toHaveCount(1);
    await expect(board.locator('[data-board-external]').first()).toBeVisible();
    // External text is shown as text: no element was made from it.
    await expect(board.locator("[data-board-timeline] img")).toHaveCount(0);

    // Top of the board: goal, what needs the person (with a #seq preview), outcomes and members.
    const attentionLink = board.locator("[data-board-attention] [data-board-seq-link]").first();
    const attentionSeq = await attentionLink.getAttribute("data-board-seq-link");
    await attentionLink.hover();
    await expect(board.locator('[data-board-attention] [data-board-seq-preview="' + attentionSeq + '"]')).toBeVisible();
    if (SHOTS) await page.screenshot({ path: SHOTS + "/board-overview-" + theme + ".png", animations: "disabled" });

    // Activity: the frozen "new" divider and a #seq reference inside an event, previewed as plain text.
    await board.locator("[data-board-new-divider]").scrollIntoViewIfNeeded();
    const link = board.locator('[data-board-timeline] [data-board-seq-link="3"]').first();
    await link.hover();
    await expect(board.locator('[data-board-timeline] [data-board-seq-preview="3"]')).toContainText("Which empty state");
    if (SHOTS) await page.screenshot({ path: SHOTS + "/board-activity-" + theme + ".png", animations: "disabled" });
    await link.click();
    await expect(board.locator('[data-board-seq="3"]')).toHaveAttribute("data-highlighted", "true");
    await page.mouse.move(700, 120);

    const steer = board.locator("[data-board-members] [data-board-steer-open]").first();
    await steer.click();
    const popover = board.locator("[data-board-steer]");
    await expect(popover).toBeVisible();
    await popover.locator("textarea").fill("Please keep the receipts in order.");
    if (SHOTS) await page.screenshot({ path: SHOTS + "/board-steer-" + theme + ".png", animations: "disabled" });

    // Escape closes the popover first, then the board; focus returns to the entry.
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);
    await expect(board).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(board).toHaveCount(0);
    await expect(entry).toBeFocused();

    // The thread column stayed mounted under the board: the composer still holds the draft.
    await expect(editor).toContainText(DRAFT);
    expect(errors, "console and page errors").toEqual([]);
    info.annotations.push({ type: "theme", description: theme });
  });
}

