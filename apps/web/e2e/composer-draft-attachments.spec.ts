// goat-si/goat#4259: a pasted image stays in the composer draft after the person visits another screen and comes back,
// like the text beside it, and it still goes out with the message. GOAT 1 kept draft images in its draft store per thread
// (apps/web/src/composerDraftStore.ts images/persistedAttachments @ 916b5ccc1b2), not in the composer component.
import { expect, test, type Page } from "@playwright/test";

const composer = '[data-chat-column] [role="textbox"][aria-label="Message"]';

async function openThread(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=composer-attachments");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  const shelf = page.getByTestId("sidebar-settled-shelf-toggle");
  if (await shelf.isVisible()) await shelf.click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
}

async function pasteImage(page: Page, selector = composer) {
  await page.evaluate(async (selector) => {
    const canvas = new OffscreenCanvas(320, 200);
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#3b82f6";
    context.fillRect(0, 0, 320, 200);
    context.fillStyle = "#f59e0b";
    context.fillRect(40, 40, 120, 120);
    const file = new File([await canvas.convertToBlob({ type: "image/png" })], "pasted.png", { type: "image/png" });
    const clipboardData = { files: [file], items: [{ kind: "file", type: "image/png", getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory: false }) }], getData: () => "", types: ["Files"] };
    const target = document.querySelector(selector);
    if (!target) throw new Error("Composer missing");
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: clipboardData });
    target.dispatchEvent(event);
  }, selector);
}

const imageChip = (page: Page) => page.locator('[data-chat-column] [data-attachment-type="image"]');

async function previewLoads(page: Page) {
  return imageChip(page).locator("img").evaluate(async (img: HTMLImageElement) => {
    try { return (await fetch(img.src)).ok; } catch { return false; }
  });
}

test("a pasted image stays in the draft after visiting Settings and still sends (#4259)", async ({ page }, testInfo) => {
  await openThread(page);
  await page.locator(composer).click();
  await page.keyboard.type("Look at this");
  await pasteImage(page);
  await expect(imageChip(page)).toHaveCount(1);
  await expect(imageChip(page).locator("img")).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("1-pasted.png") });

  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await expect(page.locator("[data-settings-nav]")).toBeVisible();
  await expect(page.locator("[data-chat-column]")).toHaveCount(0);

  await page.getByRole("button", { name: "Go back", exact: true }).click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await expect(page.locator(composer)).toContainText("Look at this");
  await page.screenshot({ path: testInfo.outputPath("2-after-settings.png") });
  await expect(imageChip(page)).toHaveCount(1);
  await expect(imageChip(page).locator("img")).toBeVisible();
  expect(await previewLoads(page)).toBe(true);

  await page.locator(composer).press("Enter");
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as Window & { __goat2Fake: { world: { threads: Record<string, { lines: Array<{ type: string; text?: string; attachments?: Array<{ type: string; name: string }> }> }> } } }).__goat2Fake;
    return fake.world.threads["t-copy"]!.lines.some((line) => line.type === "input.accepted" && line.text?.includes("Look at this") && line.attachments?.some((a) => a.type === "image" && a.name === "pasted.png"));
  })).toBe(true);
  await expect(imageChip(page)).toHaveCount(0);
});

test("the bot chat keeps a pasted image in its draft after visiting Settings and still sends it (#4259)", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=composer-attachments");
  await page.getByRole("button", { name: "Scout", exact: true }).click();
  const botComposer = '[role="textbox"][aria-label="Message Scout"]';
  const chip = page.locator('[data-attachment-type="image"]');
  await page.locator(botComposer).click();
  await page.keyboard.type("For the bot");
  await pasteImage(page, botComposer);
  await expect(chip).toHaveCount(1);

  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await expect(page.locator("[data-settings-nav]")).toBeVisible();
  await expect(page.locator(botComposer)).toHaveCount(0);

  await page.getByRole("button", { name: "Go back", exact: true }).click();
  await expect(page.locator(botComposer)).toContainText("For the bot");
  await expect(chip).toHaveCount(1);
  await expect(chip.locator("img")).toBeVisible();

  await page.locator(botComposer).press("Enter");
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as Window & { __goat2Fake: { world: { threads: Record<string, { lines: Array<{ type: string; text?: string; attachments?: Array<{ type: string; name: string }> }> }> } } }).__goat2Fake;
    return Object.values(fake.world.threads).some((thread) => thread.lines.some((line) => line.type === "input.accepted" && line.text?.includes("For the bot") && line.attachments?.some((a) => a.type === "image" && a.name === "pasted.png")));
  })).toBe(true);
  await expect(chip).toHaveCount(0);
});

test("an unsent image or unfinished composition defers an update restart", async ({ page }) => {
  await openThread(page);
  const canRestart = () => page.evaluate(() => {
    const detail = { ready: false };
    const event = new CustomEvent("goat2:before-update-restart", { cancelable: true, detail });
    return window.dispatchEvent(event) && detail.ready;
  });
  expect(await canRestart()).toBe(true);
  await page.locator(composer).dispatchEvent("compositionstart");
  expect(await canRestart()).toBe(false);
  await page.locator(composer).dispatchEvent("compositionend");
  expect(await canRestart()).toBe(true);
  await pasteImage(page);
  await expect(imageChip(page)).toHaveCount(1);
  expect(await canRestart()).toBe(false);
});
