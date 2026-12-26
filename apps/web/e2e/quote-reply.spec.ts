// Quoted replies in a bot chat and a thread: the quote sits above the composer and the sent message in plain words, a click
// goes to the original, and a message saved with > text looks the same. UX_SHOT_DIR=<dir> keeps the PR's screenshots.
import { expect, test, type Page } from "@playwright/test";

test.use({ locale: "ko-KR" });

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

const RAW_MARKS = /\*\*|\||\]\(|^>/m;

for (const scene of ["quote-reply", "quote-reply-thread"] as const) {
  for (const theme of ["light", "dark"] as const) {
    test(scene + " (" + theme + ")", async ({ page }) => {
      await page.emulateMedia({ colorScheme: theme });
      await page.setViewportSize({ width: 1200, height: 860 });
      await page.goto("/?fake=" + scene);
      const answer = page.locator('[data-message-id="m-q1"]');
      await expect(answer).toBeVisible({ timeout: 30_000 });

      const legacy = page.locator("[data-sent-quote]");
      await expect(legacy).toHaveCount(1);
      await expect(legacy).toContainText("네, 두 공연 모두 같은 원작에서 출발해.");

      await answer.hover();
      await answer.getByRole("button", { name: /답장/ }).first().click();
      const quote = page.locator("[data-composer-quote]");
      await expect(quote).toContainText("찾았어. 시민회관 공연은");
      expect(await quote.innerText()).not.toMatch(RAW_MARKS);
      // The quote is quieter than the person's text, and starts where it starts.
      const editor = page.locator('[data-goat2-composer] [role="textbox"]');
      const color = (el: Element) => getComputedStyle(el).color;
      expect(await quote.locator("[data-quote-block]").evaluate(color)).not.toBe(await editor.evaluate(color));
      expect(Math.abs((await quote.locator("svg").first().boundingBox())!.x - (await editor.boundingBox())!.x)).toBeLessThanOrEqual(3);
      await page.keyboard.type("곡은 같은데 왜 달라져?");
      await page.mouse.move(5, 5);
      await shot(page, scene + "-composer-" + theme);

      await page.keyboard.press("Enter");
      await expect(quote).toHaveCount(0);
      const sent = page.locator("[data-user-message-bubble]").last();
      await expect(sent).toContainText("곡은 같은데 왜 달라져?");
      await expect(sent.locator("[data-sent-quote]")).toContainText("찾았어. 시민회관 공연은");
      expect(await sent.innerText()).not.toMatch(RAW_MARKS);
      await page.waitForTimeout(600);
      await shot(page, scene + "-sent-" + theme);

      // The old message names no original, so its stored words open.
      await legacy.first().getByRole("button").click();
      const stored = page.locator("[data-quote-stored]");
      await expect(stored).toContainText("안무와 결말이 달라.");
      await expect(stored).toBeInViewport({ ratio: 1 });
      await expect(stored).toHaveCSS("opacity", "1");
      await shot(page, scene + "-stored-" + theme);
      await page.keyboard.press("Escape");
      await expect(page.locator("[data-quote-stored]")).toHaveCount(0);

      await sent.locator("[data-sent-quote] button").first().click();
      await expect(page.locator("[data-quote-stored]")).toHaveCount(0);
      await expect(answer).toBeInViewport();
      await expect.poll(() => answer.evaluate((row) => row.getAnimations().length)).toBeGreaterThan(0);
    });
  }
}
