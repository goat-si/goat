// A pinned sidebar thread drags out of the list like any other row (v1 Sidebar.tsx:1461-1492): over the open thread's
// composer it highlights the composer and drops a thread chip, at the stage's right edge it previews a split and drops
// into a second pane. GOAT2_PINNED_DRAG_SHOT_DIR=<dir> keeps the screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_PINNED_DRAG_SHOT_DIR;

async function shot(page: Page, name: string) {
  await page.screenshot({ path: SHOT_DIR ? SHOT_DIR + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

/** Pins a quiet demo thread (not running, not waiting on the person) through the fake host, as the host's card_changed
 * frame after a pin would, and returns its id. */
async function pinQuietDemoThread(page: Page): Promise<string> {
  return await page.evaluate(() => {
    const fake = (window as unknown as {
      __goat2Fake: {
        cardSubs: Set<string>;
        world: { threads: Record<string, { card: Record<string, unknown> }> };
        emit: (frame: unknown) => void;
      };
    }).__goat2Fake;
    const open = new URL(location.href).pathname;
    const [threadId, entry] = Object.entries(fake.world.threads).find(([id, { card }]) =>
      card.kind === "user" && card.parent == null && card.needsYou == null && card.status !== "running" && card.status !== "queued" && card.machine == null && !open.includes(id))!;
    entry.card = { ...entry.card, pinnedAt: "2026-12-11T00:00:00.000Z", pinOrderKey: "a0" };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card: entry.card });
    return threadId;
  });
}

async function pressRow(page: Page, rowKey: string) {
  const row = page.locator('[data-sidebar-row="' + rowKey + '"]').first();
  await expect(row).toBeVisible();
  // The list animates a newly pinned row into Pinned: press it once it holds still.
  let last = "";
  await expect.poll(async () => {
    const now = JSON.stringify(await row.boundingBox());
    const settled = now === last;
    last = now;
    return settled;
  }, { intervals: [100] }).toBe(true);
  const box = (await row.boundingBox())!;
  await page.mouse.move(box.x + 60, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 70, box.y + box.height / 2 + 8, { steps: 4 });
}

for (const scheme of ["light", "dark"] as const) test(scheme + ": a pinned thread drags out onto a composer and into a split pane", async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toBeVisible();
  const rowKey = "goat2-local:" + (await pinQuietDemoThread(page));
  await expect(page.locator('[data-testid="sidebar-pinned-header"]')).toBeVisible();
  await expect(page.locator('[data-sidebar-row="' + rowKey + '"]').first()).toBeVisible();

  // Over the middle of the chat: the preview covers the whole pane, and the messages and composer show through it.
  await pressRow(page, rowKey);
  const openBox = (await stage.boundingBox())!;
  await page.mouse.move(openBox.x + openBox.width / 2, openBox.y + openBox.height / 2, { steps: 12 });
  await expect.soft(stage).toHaveAttribute("data-pending-split", "single:center");
  await shot(page, "pinned-center-preview-" + scheme);

  // Over the open thread's composer: the composer is the target and the ghost follows the pointer.
  const composer = stage.locator("[data-chat-composer-drop-target]").first();
  const composerBox = (await composer.boundingBox())!;
  await page.mouse.move(composerBox.x + composerBox.width / 2, composerBox.y + composerBox.height / 2, { steps: 12 });
  await shot(page, "pinned-composer-hover-" + scheme);
  await expect.soft(page.locator('[data-thread-context-drag-ghost="true"]')).toBeVisible();
  await expect.soft(stage).toHaveAttribute("data-drag-over-composer", "single");
  await page.mouse.up();
  await expect.soft(composer.locator('[data-composer-chip="thread"]')).toHaveCount(1);
  await shot(page, "pinned-composer-dropped-" + scheme);

  // At the stage's right edge: a split preview, and the drop opens the pinned thread in a second pane.
  await pressRow(page, rowKey);
  const stageBox = (await stage.boundingBox())!;
  await page.mouse.move(stageBox.x + stageBox.width - 30, stageBox.y + stageBox.height * 0.3, { steps: 12 });
  await shot(page, "pinned-split-preview-" + scheme);
  await expect.soft(stage).toHaveAttribute("data-pending-split", "single:right");
  await expect.soft(page.locator("[data-mux-drop-preview]")).toBeVisible();
  await page.mouse.up();
  await expect.soft(page.locator("[data-mux-pane-id]")).toHaveCount(2);
  await page.waitForTimeout(700);
  await shot(page, "pinned-split-dropped-" + scheme);
  // The pin stayed where it was: a drop outside the list never reorders.
  await expect(page.locator('[data-testid="sidebar-pinned-header"]')).toBeVisible();
});

