import { expect, test, type Page } from "@playwright/test";

// The model and effort of a cloud start, from the composer's own model control, with a real pointer.
interface Named { readonly id: string; readonly label?: string; readonly efforts: string[] }
const patch = (page: Page, change: { named?: Record<string, Named[]>; hold?: string | null; files?: [] }) =>
  page.evaluate((next) => { Object.assign((window as unknown as { __goat2FakeHost: { cloudAgents: object } }).__goat2FakeHost.cloudAgents, next); }, change);

async function draft(page: Page) {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/?fake=machine-picker&demo=cloud");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await patch(page, { files: [] });
}
async function pick(page: Page, account: string) {
  await page.locator("[data-cloud-control]").click();
  await page.locator('[data-cloud-account="' + account + '"]').click();
}
/** Presses where the control is, whatever lies on top of it, as a hand does. */
async function press(page: Page, selector: string) {
  const box = await page.locator(selector).boundingBox();
  if (!box) throw new Error("not on screen: " + selector);
  await page.mouse.move(900, 60, { steps: 4 });
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 8 });
  await page.mouse.down();
  await page.waitForTimeout(60);
  await page.mouse.up();
}
const TRIGGER = "[data-cloud-model] [data-model-chip-trigger]";
const picker = (page: Page) => page.locator("[data-model-chip-popup]");
const row = (page: Page, name: string) => picker(page).locator("button[data-model-row]").filter({ hasText: new RegExp("^" + name.replace(/[.*+?^$()|[\]\\]/g, "\$&")) });

for (const leave of ["Escape", "a press outside", "its own button", "nothing"] as const) {
  test("the model control opens its own picker at the first press after the account panel was closed by " + leave, async ({ page }) => {
    await draft(page);
    await pick(page, "devin-work");
    if (leave === "Escape") await page.keyboard.press("Escape");
    if (leave === "a press outside") await page.mouse.click(900, 60);
    if (leave === "its own button") await page.locator("[data-cloud-control]").click();
    await page.waitForTimeout(400);
    await press(page, TRIGGER);
    await expect(picker(page)).toBeVisible();
    await expect(page.locator("[data-cloud-panel]")).toHaveCount(0);
    // It stays: nothing closes what the same press opened.
    await page.waitForTimeout(400);
    await expect(picker(page)).toBeVisible();
    await press(page, TRIGGER);
    await expect(picker(page)).toHaveCount(0);
  });
}

test("picks a model and an effort while the provider's default is active, and goes back to the default", async ({ page }) => {
  await draft(page);
  await patch(page, { named: { "devin-work": [{ id: "swe-3", label: "SWE-3", efforts: ["Low", "High", "Max"] }, { id: "swe-4", label: "SWE-4", efforts: ["High"] }, { id: "auto", label: "Fusion", efforts: [] }] } });
  await pick(page, "devin-work");
  await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
  await page.keyboard.press("Escape");
  const phrase = page.locator("[data-cloud-model]");
  await expect(phrase).toHaveText("Devin's default model");
  await page.locator(TRIGGER).click();
  await expect(picker(page).locator("button[data-model-row]")).toHaveCount(4);
  await expect(picker(page).locator("button[data-model-row]").first()).toContainText("Devin's default model");
  const silhouette = await picker(page).boundingBox();
  await row(page, "SWE-3").click();
  // A default is silent: the effort shows once a person chose one.
  await expect(phrase).toHaveText("SWE-3");
  const slider = picker(page).getByRole("slider");
  await expect(picker(page).locator("[data-model-fader]").or(picker(page))).toContainText("Auto");
  await slider.focus();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(phrase).toHaveText("SWE-3High");
  // The app's own effort control, beside the model.
  await page.keyboard.press("Escape");
  await page.locator("[data-cloud-model] [data-model-effort]").click();
  await expect(page.locator("[data-effort-popup]").getByRole("slider")).toBeVisible();
  await page.keyboard.press("Escape");
  // Another model keeps an effort it has, and drops one it does not have.
  await page.locator(TRIGGER).click();
  await row(page, "SWE-4").click();
  await expect(phrase).toHaveText("SWE-4High");
  await row(page, "Fusion").click();
  await expect(phrase).toHaveText("Fusion");
  expect(await picker(page).boundingBox()).toMatchObject({ width: silhouette!.width, height: silhouette!.height });
  await row(page, "Devin's default model").click();
  await expect(phrase).toHaveText("Devin's default model");
});

test("a provider that names no models still opens, and another account is one press away", async ({ page }) => {
  await draft(page);
  await pick(page, "antigravity");
  await page.keyboard.press("Escape");
  await press(page, TRIGGER);
  await expect(picker(page).locator("button[data-model-row]")).toHaveCount(1);
  await expect(row(page, "Antigravity's default model")).toBeEnabled();
  await picker(page).getByRole("button", { name: /^Devin/ }).click();
  await row(page, "SWE-2").first().click();
  await expect(page.locator("[data-cloud-model]")).toContainText("SWE-2");
  await expect(page.locator("[data-cloud-control]")).toContainText("Devin · Work");
});

test("the keyboard picks a model, and the /model command opens the same picker", async ({ page }) => {
  await draft(page);
  await pick(page, "devin-work");
  await page.keyboard.press("Escape");
  await page.locator(TRIGGER).focus();
  await page.keyboard.press("Enter");
  await expect(picker(page)).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-cloud-model]")).toContainText("SWE-2");
  await page.keyboard.press("Escape");
  await expect(picker(page)).toHaveCount(0);
  await page.getByLabel("Message", { exact: true }).click();
  // No file or skill of this machine is offered, because none can go along.
  await page.keyboard.type("@");
  await page.waitForTimeout(300);
  await expect(page.locator("[data-composer-trigger-menu]")).toHaveCount(0);
  await page.keyboard.press("Backspace");
  await page.keyboard.type("/model");
  await page.keyboard.press("Enter");
  await expect(picker(page)).toBeVisible();
});

test("the local model picker still opens", async ({ page }) => {
  await draft(page);
  await page.locator("[data-composer-model-phrase] [data-model-chip] button, [data-composer-model-phrase] button").first().click();
  await expect(page.locator("[data-model-chip-popup]")).toBeVisible();
});
