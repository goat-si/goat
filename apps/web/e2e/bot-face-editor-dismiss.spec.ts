// Owner report 2026-12-26: the bot inspector's face editor stayed open until its own button was pressed again. Real
// presses, since the editor pushes the panel below it down and a press there must still reach what the person aimed at.
import { expect, test, type Page } from "@playwright/test";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (dir) await page.screenshot({ path: `${dir}/${name}.png`, animations: "disabled" });
}

// The inspector is a lazy chunk, which a cold dev server compiles on the first visit.
const COLD = { timeout: 45_000 };

const parts = (page: Page) => ({
  button: page.locator("[data-inspector-face-btn]"),
  editor: page.locator("[data-inspector-face-editor]"),
});

test("a press outside closes the face editor and still does its own action", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.locator('[data-bot-row="standup"], [data-tile="standup"]').first().click();
  await expect(page.locator('[data-bot-inspector="standup"]')).toBeVisible(COLD);
  const { button, editor } = parts(page);
  const open = async () => {
    await button.click();
    await expect(editor).toBeVisible();
  };

  await open();
  await editor.locator('[data-shape="cat"]').click();
  await expect(editor.locator('[data-shape="cat"]')).toHaveAttribute("aria-pressed", "true");
  await shot(page, "wide-1-open");
  const composer = page.locator('[data-bot-chat-column] [contenteditable="true"]');
  await composer.click();
  await expect(editor).toBeHidden();
  await expect(composer).toBeFocused();
  await shot(page, "wide-2-after-composer-click");

  // The Library tab sits below the editor and moves up when it closes.
  await open();
  await page.locator('[data-inspector-tab="library"]').click();
  await expect(editor).toBeHidden();
  await expect(page.locator('[data-inspector-tab="library"]')).toHaveAttribute("aria-selected", "true");

  await open();
  await button.click();
  await expect(editor).toBeHidden();

  // The shape is disabled while it saves, which can drop focus to the body: Escape still answers.
  await open();
  await editor.locator('[data-shape="star"]').click();
  await page.keyboard.press("Escape");
  await expect(editor).toBeHidden();
  await expect(button).toBeFocused();

  // The file chooser belongs to the editor.
  await open();
  await editor.locator('[data-face-tab="upload"]').click();
  const chooser = page.waitForEvent("filechooser");
  await editor.locator("[data-face-upload-drop]").click();
  await chooser;
  await expect(editor).toBeVisible();

  // A frame keeps its own pointer events, as an HTML card in the chat does.
  await page.evaluate(() => {
    const frame = document.createElement("iframe");
    frame.srcdoc = "<button>inside</button>";
    frame.dataset.testFrame = "";
    frame.style.cssText = "position:fixed;left:500px;top:200px;width:200px;height:100px;z-index:9999";
    document.body.append(frame);
  });
  await page.frameLocator("[data-test-frame]").getByRole("button").click();
  await expect(editor).toBeHidden();
  await page.locator("[data-test-frame]").evaluate((el) => el.remove());

  await open();
  await page.locator('[data-bot-row="scout"], [data-tile="scout"]').first().click();
  await expect(page.locator('[data-bot-inspector="scout"]')).toBeVisible();
  await expect(editor).toBeHidden();
});

test("in the narrow sheet, a press or Escape closes the face editor and leaves the sheet open", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Toggle right panel" }).click();
  const sheet = page.getByRole("dialog", { name: "Reviewer", exact: true });
  await expect(sheet).toBeVisible();
  const { button, editor } = parts(page);
  await expect(button).toBeVisible(COLD);
  await button.click();
  await expect(editor).toBeVisible();
  await shot(page, "narrow-1-open");
  await sheet.locator('[data-inspector-tab="library"]').click();
  await expect(editor).toBeHidden();
  await expect(sheet).toBeVisible();
  await expect(sheet.locator('[data-inspector-tab="library"]')).toHaveAttribute("aria-selected", "true");
  await shot(page, "narrow-2-after-outside-click");
  await button.click();
  await page.keyboard.press("Escape");
  await expect(editor).toBeHidden();
  await expect(sheet).toBeVisible();
  await expect(button).toBeFocused();
});
