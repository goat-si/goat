import { expect, test } from "@playwright/test";

const changes = (page: import("@playwright/test").Page) => page.evaluate(() =>
  (window as unknown as { __goat2Fake: { received: Array<{ type: string; modelSelection?: { options?: Array<{ id: string; value: string }> } }> } }).__goat2Fake.received.filter((x) => x.type === "change_thread"));

test("keyboard opens effort and makes consecutive changes without losing focus", async ({ page }) => {
  await page.goto("/?fake=1NEM-1&latency=500");
  const trigger = page.getByRole("button", { name: /reasoning effort/ });
  await trigger.focus();
  await page.keyboard.press("Enter");
  const slider = page.locator("[data-effort-layer]").getByRole("slider");
  await expect(slider).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => (await changes(page)).length).toBe(1);
  await expect(trigger).toBeEnabled();
  await expect(slider).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => (await changes(page)).length).toBe(2);
  const sent = await changes(page);
  expect(sent.map((frame) => frame.modelSelection?.options?.find((option) => option.id === "reasoningEffort")?.value)).toEqual(["medium", "low"]);
  await expect(trigger).toBeEnabled();
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
});

test("composer slider commits a key and a drag once, and stays within the viewport", async ({ page }) => {
  await page.setViewportSize({ width: 700, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const trigger = page.getByRole("button", { name: /reasoning effort/ });
  await expect(trigger).toBeVisible();
  const composer = page.locator('[data-chat-composer-form="true"]').first();
  const before = await composer.boundingBox();
  await trigger.click();
  const dialog = page.locator("[data-effort-layer]");
  const slider = dialog.getByRole("slider");
  await expect(slider).toBeVisible();
  await expect(dialog.getByRole("group", { name: "Service Tier" })).toBeVisible();
  const popup = await dialog.boundingBox();
  expect(popup!.x).toBeGreaterThanOrEqual(0);
  expect(popup!.x + popup!.width).toBeLessThanOrEqual(700);
  expect(await composer.boundingBox()).toEqual(before);
  await page.screenshot({ path: "/home/lidgeai/.cache/goat2/scratch/df1/effort-after.png" });
  await slider.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => (await changes(page)).length).toBe(1);
  await expect(trigger).toBeEnabled();
  const box = await slider.boundingBox();
  await page.mouse.move(box!.x + box!.width / 2, box!.y + box!.height / 2);
  await page.mouse.down();
  await page.mouse.move(popup!.x + popup!.width - 25, box!.y + box!.height / 2, { steps: 10 });
  expect(await changes(page)).toHaveLength(1);
  await page.mouse.up();
  await expect.poll(async () => (await changes(page)).length).toBe(2);
  await expect(trigger).toBeEnabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
  expect(await composer.boundingBox()).toEqual(before);
});

test("refused effort change restores its label and displays the reason", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.evaluate(() => {
    const state = window as unknown as { __releaseEffortRefusal?: () => void; __goat2Fake: { command: (f: { type: string; reqId: string }) => unknown; emit: (f: unknown) => void } };
    const fake = state.__goat2Fake;
    const original = fake.command.bind(fake);
    fake.command = (f) => f.type === "change_thread" ? (state.__releaseEffortRefusal = () => fake.emit({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "failed_precondition", reason: "model_unavailable", message: "Effort refused", retryable: false } })) : original(f);
  });
  const trigger = page.getByRole("button", { name: /reasoning effort/ });
  const previous = await trigger.textContent();
  await trigger.click();
  await page.locator("[data-effort-layer]").getByRole("slider").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(trigger).toHaveText("Medium");
  await page.evaluate(() => (window as unknown as { __releaseEffortRefusal: () => void }).__releaseEffortRefusal());
  await expect(page.getByRole("alert").filter({ hasText: "Effort refused" })).toBeVisible();
  await expect(trigger).toHaveText(previous!);
});

test("draft effort changes locally without host commands", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread" }).first().click();
  const trigger = page.getByRole("button", { name: "New thread reasoning effort" });
  await trigger.click();
  await page.locator("[data-effort-layer]").getByRole("slider").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(trigger).toHaveText("Medium");
  expect(await changes(page)).toHaveLength(0);
});

test("effort cannot queue while a model change is pending", async ({ page }) => {
  await page.goto("/?fake=1NEM-1&latency=1000");
  const model = page.getByRole("button", { name: /model: gpt-6\.1-sol$/ });
  await model.click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  const effort = page.getByRole("button", { name: /reasoning effort/ });
  await expect(effort).toBeDisabled();
  await expect(effort).toHaveAttribute("aria-description", "Applying model change…");
  await expect(effort).toBeEnabled({ timeout: 10000 });
  expect(await changes(page)).toHaveLength(1);
});

test("Home and End select endpoints and service tier uses the reported options", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  const trigger = page.getByRole("button", { name: /reasoning effort/ });
  await trigger.click();
  const layer = page.locator("[data-effort-layer]");
  const slider = layer.getByRole("slider");
  await slider.focus();
  await page.keyboard.press("Home");
  await expect(trigger).toHaveText("Low");
  await expect(trigger).toBeEnabled();
  await slider.focus();
  await page.keyboard.press("End");
  await expect(trigger).toHaveText("High");
  await expect(trigger).toBeEnabled();
  await layer.getByRole("group", { name: "Service Tier" }).getByRole("button", { name: "Fast", exact: true }).click();
  await expect.poll(async () => (await changes(page)).length).toBe(3);
  await expect(layer.getByRole("button", { name: "Fast", exact: true })).toHaveAttribute("aria-pressed", "true");
});

test("effort and service tier labels follow Korean locale", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.evaluate(() => { document.documentElement.lang = "ko"; });
  const trigger = page.locator("button[data-model-effort]");
  await expect(trigger).toHaveText("높음");
  await trigger.click();
  const layer = page.locator("[data-effort-layer]");
  await expect(layer.getByRole("group", { name: "서비스 등급" })).toBeVisible();
  await expect(layer.getByRole("button", { name: "표준" })).toBeVisible();
  await expect(layer.getByRole("button", { name: "빠름" })).toBeVisible();
});
