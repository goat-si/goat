import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';
const BUBBLE = ':scope > :not([data-bot-slot]) > [data-thread-find-text]';

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["dark", "light"] as const) {
  test(`bot chat right-side hover actions & redesigned activity drawer (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=2R-1");
    await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(
      scheme === "dark",
    );

    // 1. Bot bubble hover actions attach cleanly to the right side with zero bottom meta bloat.
    const answer = page.locator(ANSWER_ROW).first();
    await expect(answer).toBeVisible();
    const actions = answer.locator('[data-bot-slot="actions"]');
    await expect(actions).toHaveCount(1);

    // Move pointer away first so we assert rest state (opacity 0).
    await page.mouse.move(10, 10);
    await expect.poll(() => actions.evaluate((el) => Number(getComputedStyle(el).opacity))).toBe(0);

    // Hover the bot message row -> right-side actions reveal beside the bubble.
    await answer.hover();
    await expect.poll(() => actions.evaluate((el) => Number(getComputedStyle(el).opacity))).toBe(1);

    const geometry = await answer.evaluate((row, bubbleSel) => {
      const bubble = row.querySelector<HTMLElement>(bubbleSel)!.getBoundingClientRect();
      const slot = row.querySelector<HTMLElement>('[data-bot-slot="actions"]')!.getBoundingClientRect();
      const v1Meta = row.querySelector<HTMLElement>("[data-bot-v1-meta]");
      const v1MetaHidden = !v1Meta || getComputedStyle(v1Meta).display === "none";
      const titles = [...row.querySelectorAll('[data-bot-slot="actions"] [title]')].length;
      return { bubble, slot, v1MetaHidden, titles };
    }, BUBBLE);

    expect(geometry.slot.left).toBeGreaterThanOrEqual(geometry.bubble.right - 1);
    expect(geometry.slot.top).toBeGreaterThanOrEqual(geometry.bubble.top - 2);
    expect(geometry.slot.bottom).toBeLessThanOrEqual(geometry.bubble.bottom + 2);
    expect(geometry.v1MetaHidden).toBe(true);
    expect(geometry.titles).toBe(0);
    await expect(actions.locator("button[data-bot-copy]")).toBeVisible();
    await expect(actions.locator("button[data-bot-reply]")).toBeVisible();
    await expect(actions.locator("[data-bot-time]")).toBeVisible();

    // Verify compact 2-line task rows in the Activity panel.
    const sublineHeights = await page.locator("[data-task-subline]").evaluateAll((els) =>
      els.map((el) => el.getBoundingClientRect().height),
    );
    expect(sublineHeights.length).toBeGreaterThan(0);
    for (const h of sublineHeights) {
      expect(h).toBeLessThanOrEqual(24);
    }

    await saveShot(page, `chat-hover-${scheme}`);

    // 2. Bot Activity Drawer (WorkerPanel): tool batches default-collapsed, humanized on expand.
    const taskBtn = page.getByRole("button", { name: /Review #7712/i }).first();
    await expect(taskBtn).toBeVisible();
    await taskBtn.click();

    const workerPanel = page.locator("[data-worker-panel]");
    await expect(workerPanel).toBeVisible();
    const foldBtn = workerPanel.locator('button[data-worker-fold="closed"]').first();
    await expect(foldBtn).toBeVisible();
    await expect(foldBtn).toHaveAttribute("aria-expanded", "false");
    await expect(workerPanel.locator("[data-worker-step-row]")).toHaveCount(0);

    await saveShot(page, `worker-activity-collapsed-${scheme}`);

    // Expand tool batch -> clean humanized steps appear without raw wire IDs or shell wrappers.
    await foldBtn.click();
    await expect(workerPanel.locator('button[data-worker-fold="open"]').first()).toHaveAttribute("aria-expanded", "true");
    const steps = await workerPanel.locator("[data-worker-step-row]").allTextContents();
    expect(steps.length).toBeGreaterThanOrEqual(4);
    for (const step of steps) {
      expect(step).not.toContain("goat-direct");
      expect(step).not.toContain("/bin/zsh");
    }

    await saveShot(page, `worker-activity-expanded-${scheme}`);
  });
}
