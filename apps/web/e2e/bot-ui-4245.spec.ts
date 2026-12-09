// #4245 (owner report, Korean UI): bot answers folded behind "Show more", bot bubbles that stay narrow whatever the
// reading width, a bot right panel that cannot be resized, and the bottom of Settings > Bots (the delete confirmation)
// cut at the window's edge with Korean words broken mid-word. Each test reads what a person sees on screen.
import { expect, test, type Locator, type Page } from "@playwright/test";

const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';
const BUBBLE = ':scope > :not([data-bot-slot]) > [data-thread-find-text]';

function answerRow(page: Page, text: string): Locator {
  return page.locator(ANSWER_ROW).filter({ hasText: text });
}

async function bubbleWidth(row: Locator): Promise<number> {
  return row.evaluate((el, sel) => el.querySelector<HTMLElement>(sel)!.getBoundingClientRect().width, BUBBLE);
}

async function chooseKorean(page: Page) {
  await page.goto("/?fake=settings-general");
  await page.locator('[data-settings-page="general"] #language').getByRole("combobox").click();
  await page.getByRole("option", { name: "한국어", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
}

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

test("a long bot answer folds behind Show more by default; Settings > Appearance can show it in full", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=bot-long-answer");
  const row = answerRow(page, "Here is the comparison");
  await expect(row).toBeVisible();
  await expect(row.locator('[data-bot-folded="true"]')).toHaveCount(1);
  await expect(row.locator("button[data-bot-fold-toggle]")).toHaveText(/Show more/);
  await row.scrollIntoViewIfNeeded();
  await shot(page, "bot-fold-default-on");

  await page.goto("/?fake=settings-appearance");
  const fold = page.getByRole("switch", { name: "Fold long bot answers" });
  await expect(fold).toBeChecked();
  await fold.click();
  await expect(fold).not.toBeChecked();
  await page.goto("/?fake=bot-long-answer");
  const whole = answerRow(page, "Here is the comparison");
  await expect(whole.locator('[data-bot-folded="true"]')).toHaveCount(0);
  await expect(whole.locator("button[data-bot-fold-toggle]")).toHaveCount(0);
  await expect(whole.getByText("I can open the follow-up PR whenever you are ready.")).toBeVisible();
  await whole.scrollIntoViewIfNeeded();
  await shot(page, "bot-fold-off");
});

test("bot bubbles follow the reading width, and an answer with a table or code takes the chat's width", async ({ page }) => {
  await page.setViewportSize({ width: 1700, height: 900 });
  await page.goto("/?fake=bot-long-answer");
  const table = answerRow(page, "Here is the comparison");
  const short = answerRow(page, "Finished reviewing opencodex #7712");
  await expect(table).toBeVisible();
  const lane = await table.evaluate((el) => el.getBoundingClientRect().width);
  // Comfortable: a table answer is no longer squeezed into the 38rem (608 px) text bubble.
  expect(await bubbleWidth(table)).toBeGreaterThan(Math.min(lane - 8, 700));

  await page.goto("/?fake=settings-appearance");
  await page.getByRole("combobox", { name: "Reading width" }).click();
  await page.getByRole("option", { name: "Wide", exact: true }).click();
  await page.goto("/?fake=bot-long-answer");
  await expect(short).toBeVisible();
  // Wide: a long text answer grows past the comfortable bubble cap (38rem = 608 px).
  expect(await bubbleWidth(short)).toBeGreaterThan(700);
});

test("the bot's right panel resizes by dragging or with the keyboard, and keeps its width", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/?fake=2R-1");
  const panel = page.locator("[data-bot-panel-dock]");
  const handle = panel.getByRole("separator", { name: "Resize bot panel" });
  await expect(handle).toBeVisible();
  const before = (await panel.boundingBox())!;
  expect(Math.round(before.width)).toBe(320);
  const grip = (await handle.boundingBox())!;
  await page.mouse.move(grip.x + grip.width / 2, grip.y + 200);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2 - 120, grip.y + 200, { steps: 6 });
  await page.mouse.up();
  await expect.poll(async () => Math.round((await panel.boundingBox())!.width)).toBe(440);
  await handle.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => Math.round((await panel.boundingBox())!.width)).toBe(456);
  await page.reload();
  await expect.poll(async () => Math.round((await page.locator("[data-bot-panel-dock]").boundingBox())!.width)).toBe(456);
});

test("Settings > Bots in Korean: the delete confirmation keeps room under it and keeps Korean words whole", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto("/?fake=settings-bot-member");
  const card = page.locator('[data-bot-card="lifecycle"]');
  await card.getByRole("button", { name: "영구 삭제" }).click();
  const gap = await card.evaluate((el) => {
    let scroller = el.parentElement;
    while (scroller && !(scroller.scrollHeight > scroller.clientHeight + 2 && getComputedStyle(scroller).overflowY === "auto")) scroller = scroller.parentElement;
    scroller!.scrollTop = scroller!.scrollHeight;
    return scroller!.getBoundingClientRect().bottom - el.getBoundingClientRect().bottom;
  });
  // The page's own 48 px of bottom padding stays under the last card.
  expect(gap).toBeGreaterThanOrEqual(40);
  const memory = page.locator('[data-settings-page="bots-channels"]').getByText("공유 메모리(USER.md", { exact: false });
  await expect(memory).toHaveCSS("word-break", "keep-all");
  await expect(card.getByText("확인하려면", { exact: false })).toHaveCSS("word-break", "keep-all");
});

for (const theme of ["light", "dark"] as const) {
  test("screenshots (" + theme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await chooseKorean(page);
    await page.goto("/?fake=bot-long-answer");
    await expect(answerRow(page, "Here is the comparison")).toBeVisible();
    // The code block paints once its highlighter has loaded.
    await expect(answerRow(page, "Here is the comparison").locator("pre").getByText("loadModelLists", { exact: false })).toBeVisible();
    await answerRow(page, "Here is the comparison").scrollIntoViewIfNeeded();
    await shot(page, "4245-bot-" + theme);
    await page.goto("/?fake=settings-bot-member");
    const card = page.locator('[data-bot-card="lifecycle"]');
    await card.getByRole("button", { name: "영구 삭제" }).click();
    await card.evaluate((el) => {
      let scroller = el.parentElement;
      while (scroller && !(scroller.scrollHeight > scroller.clientHeight + 2 && getComputedStyle(scroller).overflowY === "auto")) scroller = scroller.parentElement;
      scroller!.scrollTop = scroller!.scrollHeight;
    });
    await shot(page, "4245-delete-" + theme);
  });
}
