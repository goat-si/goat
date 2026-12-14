// Owner report 2026-12-12 (GOAT Bot on the web): the bot's right panel could not be resized once a document was open in
// it, and the artifacts a bot made never showed in its chat. The panel's left edge now resizes it (drag, keyboard,
// double-click reset, width kept per device); a document link opens the document; an artifact chip opens the artifact.
import { expect, test, type Locator, type Page } from "@playwright/test";

const FOLDER = "/Users/jun/Documents/GEHI084";
const WIDTH_KEY = "goat:preview-panel-width";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.mouse.move(700, 120);
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

const widthOf = async (locator: Locator) => Math.round((await locator.boundingBox())!.width);

async function drag(page: Page, handle: Locator, dx: number) {
  const box = (await handle.boundingBox())!;
  const y = box.y + box.height / 2;
  await page.mouse.move(box.x + box.width / 2, y);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + dx, y, { steps: 12 });
  await page.mouse.up();
}

for (const scheme of ["light", "dark"] as const) {
  test("the bot's document panel resizes by its left edge and keeps the width (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=bot-file-links");

    // The overview (inspector) dock already resizes; a document opened from the chat takes its place.
    await expect(page.locator("[data-bot-panel-dock]")).toBeVisible();
    await page.locator('[data-bot-chat-column] [data-markdown-file-link="' + FOLDER + '/INDEX.md"]').first().click();
    const files = page.locator("[data-files-surface]");
    await expect(files.getByRole("heading", { name: "GEHI084 강의 노트" })).toBeVisible();
    const panel = page.locator('[data-glass-layer]').filter({ has: files });
    const handle = panel.getByRole("separator", { name: "Resize panel" });
    await expect(handle).toBeVisible();
    const start = await widthOf(panel);
    await shot(page, "bot-panel-document-" + scheme);

    // Dragging the left edge left widens it; the bot chat keeps its 480 px (UX audit R13), so a huge drag stops there.
    await drag(page, handle, -100);
    await expect.poll(() => widthOf(panel)).toBe(start + 100);
    await drag(page, handle, -2000);
    const widest = await widthOf(panel);
    expect(widest).toBeGreaterThan(start + 100);
    const chat = await widthOf(page.locator("[data-bot-chat-column]"));
    expect(chat).toBeGreaterThanOrEqual(480);
    expect(chat).toBeLessThanOrEqual(482);
    await expect(handle).toHaveAttribute("aria-valuenow", String(widest));
    await shot(page, "bot-panel-document-wide-" + scheme);

    // Dragging right stops at the 320 px minimum.
    await drag(page, handle, 2000);
    await expect.poll(() => widthOf(panel)).toBe(320);

    // The keyboard moves it in 16 px steps, and the width outlives a reload.
    await handle.focus();
    await page.keyboard.press("ArrowLeft");
    await page.keyboard.press("ArrowLeft");
    await expect.poll(() => widthOf(panel)).toBe(352);
    expect(await page.evaluate((key) => localStorage.getItem(key), WIDTH_KEY)).toBe("352");
    await page.reload();
    await page.locator('[data-bot-chat-column] [data-markdown-file-link="' + FOLDER + '/INDEX.md"]').first().click();
    await expect(files.getByRole("heading", { name: "GEHI084 강의 노트" })).toBeVisible();
    await expect.poll(() => widthOf(panel)).toBe(352);

    // Double-click returns to the default width.
    await handle.dblclick();
    await expect.poll(() => widthOf(panel)).toBe(540);
  });

  test("a bot's file:// line link opens the document and its artifact chip opens the artifact (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=bot-file-links");

    const lineLink = page.locator('[data-bot-chat-column] [data-markdown-file-link="' + FOLDER + '/notes/week01.md"]').first();
    await expect(lineLink).toContainText("L1");
    await lineLink.click();
    // A line link opens the file at its lines (the source view).
    const files = page.locator("[data-files-surface]");
    await expect(files.locator("[data-current-file-crumb=true]")).toHaveAttribute("data-file-path", FOLDER + "/notes/week01.md");
    await expect(files).toContainText("1주차");
    await page.getByRole("button", { name: "Back to Overview" }).click();

    // The artifact the bot saved this turn shows as a chip in the chat.
    const chip = page.locator("[data-bot-chat-column] button[data-artifact-chip]").filter({ hasText: "GEHI084 study guide" });
    await expect(chip).toBeVisible();
    await shot(page, "bot-chat-artifact-chip-" + scheme);
    await chip.click();
    const viewer = page.locator('[data-right-panel="artifact"] [data-artifact-viewer]');
    await expect(viewer).toBeVisible();
    await expect(viewer).toContainText("GEHI084 study guide");
    await expect(page.getByRole("button", { name: "Back to Overview" })).toBeVisible();
    await shot(page, "bot-chat-artifact-open-" + scheme);
  });
}

test("a bot on another machine opens its document and artifact links in its panel", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=bot-file-links-remote");
  await page.locator('[data-bot-chat-column] [data-markdown-file-link="' + FOLDER + '/INDEX.md"]').first().click();
  await expect(page.locator("[data-files-surface]")).toBeVisible();
  await expect(page.locator('[data-glass-layer]').getByRole("separator", { name: "Resize panel" })).toBeVisible();
  await page.getByRole("button", { name: "Back to Overview" }).click();
  const chip = page.locator("[data-bot-chat-column] button[data-artifact-chip]").filter({ hasText: "GEHI084 study guide" });
  await expect(chip).toBeVisible();
  await chip.click();
  await expect(page.locator('[data-right-panel="artifact"] [data-artifact-viewer]')).toContainText("GEHI084 study guide");
});
