import { expect, test } from "@playwright/test";

test("the design examples use equal shell controls and a stationary navigation group", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/design-system/");
  const preview = page.frameLocator("iframe");
  const row = preview.locator("[data-thread-titlebar]");
  const toggle = row.locator("[data-sidebar=trigger]");
  const history = row.locator("[data-topbar-history] button");
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  const positions = () => row.locator("button").evaluateAll(buttons => buttons.map(button => button.getBoundingClientRect().x));
  const open = await positions();
  expect(open).toEqual([open[0], open[0]! + 32, open[0]! + 64]);
  await toggle.focus();
  await toggle.press("Space");
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  expect(await positions()).toEqual(open);

  for (const scene of ["FF-1", "1N65-1"]) {
    await page.locator(`nav a[href$="${scene}"]`).click();
    await expect(preview.locator(scene === "FF-1" ? "[data-shared-topbar]" : "[data-thread-frame]")).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-pressed", scene === "FF-1" ? "false" : "true");
    const actions = preview.locator(scene === "FF-1" ? '[data-bot-titlebar-actions] [role="button"]:visible' : "[data-window-controls] :is(button,[role=button]):visible");
    expect(await actions.count()).toBeGreaterThan(0);
    for (const button of [toggle, history.first(), history.last(), row.locator("[data-goat-brand]"), preview.locator("[data-rail-threads]"), ...await actions.all(), ...await preview.locator("[data-rail-footer] button:visible").all()]) {
      await expect(button).toHaveCSS("width", "28px");
      await expect(button).toHaveCSS("height", "28px");
      await expect(button.locator("svg").first()).toHaveCSS("width", "16px");
    }
  }

  await page.setViewportSize({ width: 690, height: 700 });
  await expect(history.first()).toBeVisible();
  await expect(history.last()).toHaveCSS("width", "28px");
  const compact = await positions();
  expect(compact).toEqual([compact[0], compact[0]! + 32, compact[0]! + 64]);
});

for (const width of [236, 168]) {
  test(`Settings and Threads keep their sidebar controls aligned at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.addInitScript(w => localStorage.setItem("chat_thread_sidebar_width", String(w)), width);
    await page.goto("/?fake=1N65-1");
    const search = page.locator(".shell-sidebar-search");
    const action = page.locator(".shell-sidebar-action");
    const measure = async () => {
      const field = (await search.boundingBox())!;
      const button = (await action.boundingBox())!;
      const icon = (await action.locator("svg").first().boundingBox())!;
      const label = (await action.locator("span").first().boundingBox())!;
      const input = (await search.locator("input").boundingBox())!;
      expect(button.y - field.y).toBe(36);
      expect(field.height).toBe(32);
      expect(button.height).toBe(32);
      expect(input.x).toBe(label.x);
      await expect(action).toHaveCSS("box-shadow", "none");
      return { x: field.x, y: field.y, button, iconX: icon.x, inputX: input.x };
    };
    await expect(action).toBeVisible();
    const threads = await measure();
    await page.locator("[data-rail-account] button").first().click();
    await page.locator("[data-rail-account-action=settings]").click();
    await expect(page.locator("[data-settings-return]")).toBeVisible();
    expect(await measure()).toEqual(threads);
    await action.click();
    await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible();
  });
}
