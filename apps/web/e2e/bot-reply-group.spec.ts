// Owner report 2026-12-26: consecutive bot replies stand together on a wide window, a narrow one and a touch screen, and a finger
// reaches the actions of every reply (src/bot-home/BotReplyGroup.browser.test.tsx measures more kinds of content).
import { expect, test, type Page } from "@playwright/test";

const ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';

async function openGroup(page: Page) {
  await page.goto("/?fake=bot-reply-group");
  await expect(page.locator(ROW).filter({ hasText: "Nothing else needs you." }).locator("button[data-bot-copy]")).toBeVisible();
}

/** The gap under each reply that has another of its group below it, for the rows the list has drawn. */
const gaps = (page: Page) => page.locator(ROW).evaluateAll((rows) => {
  const drawn = rows.map((row) => ({ group: (row as HTMLElement).dataset.botGroup, box: row.querySelector("[data-thread-find-text]")!.getBoundingClientRect() }))
    .sort((a, b) => a.box.top - b.box.top);
  return drawn.flatMap(({ group, box }, i) => (group === "first" || group === "middle") && drawn[i + 1] ? [Math.round(drawn[i + 1]!.box.top - box.bottom)] : []);
});

for (const [width, height] of [[1440, 1000], [420, 1000]] as const) {
  test("replies of a group stand 6px apart at " + width + "px", async ({ page }) => {
    await page.setViewportSize({ width, height });
    await openGroup(page);
    await expect.poll(async () => { const all = await gaps(page); return all.length >= 2 && all.every((gap) => gap === 6); }).toBe(true);
  });
}

test.describe("touch", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 420, height: 1000 } });
  test("a tap opens the actions of an earlier reply, which stay beside it", async ({ page }) => {
    await openGroup(page);
    const row = page.locator(ROW).filter({ hasText: "every health check passes" });
    const button = row.locator("button[data-bot-message-menu]");
    await expect(button).toBeVisible();
    expect(await row.locator('[data-bot-slot="actions"]').evaluate((el) => getComputedStyle(el).opacity)).toBe("1");
    expect((await gaps(page)).every((gap) => gap === 6)).toBe(true);
    await button.tap();
    const menu = page.locator("[data-bot-message-menu-popup]");
    await expect(menu.locator("[data-bot-time]")).toBeVisible();
    await menu.locator("[data-bot-reply]").tap();
    await expect(page.locator("[data-composer-quote]")).toContainText("every health check passes");
  });
});
