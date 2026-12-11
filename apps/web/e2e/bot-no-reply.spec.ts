// Codex bots that end a turn with a placeholder ("NO_REPLY", "No response.") instead of an answer: the bot chat never
// shows the placeholder as the bot's reply, and the host's honest line for a run that wrote none is shown.
// UX_SHOT_DIR=<dir> keeps the Light/Dark screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

for (const theme of ["light", "dark"] as const) {
  test("a placeholder final message is no bot bubble (" + theme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=bot-no-reply");
    const answers = page.locator(ANSWER_ROW);
    await expect(answers.filter({ hasText: "The nightly deploy finished at 03:12" })).toBeVisible();
    await expect(answers.filter({ hasText: "I finished without writing a reply." })).toBeVisible();
    await expect(answers.filter({ hasText: /^\s*No response\.\s*$/ })).toHaveCount(0);
    await expect(answers.filter({ hasText: "NO_REPLY" })).toHaveCount(0);
    await answers.filter({ hasText: "I finished without writing a reply." }).scrollIntoViewIfNeeded();
    await shot(page, "bot-no-reply-" + theme);
  });
}

