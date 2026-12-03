import { expect, test } from "@playwright/test";

test("Settings navigation survives page changes and a page error retry", async ({ page }) => {
  // Inject a recoverable render failure into one real page, rather than failing a
  // chunk request: chunk failures intentionally reload the entire document.
  let instrumented = false;
  await page.route(/\/src\/settings\/AppearanceSettingsPage\.tsx(?:\?.*)?$/, async (route) => {
    const response = await route.fetch();
    const source = await response.text();
    const body = source.replace(
      /function AppearanceSettingsMain\(\)\s*\{/,
      '$& if (window.__failSettingsAppearance) throw new Error("Injected appearance failure");',
    );
    if (body === source) throw new Error("Could not instrument AppearanceSettingsMain");
    instrumented = true;
    await route.fulfill({ response, body });
  });

  await page.setViewportSize({ width: 1440, height: 600 });
  await page.goto("/?fake=settings-general");
  await expect(page.locator('[data-settings-page="general"]')).toBeVisible();
  const nav = page.locator("[data-settings-nav]");
  const originalNav = await nav.elementHandle();
  expect(originalNav).not.toBeNull();
  if (!originalNav) throw new Error("Settings navigation was not mounted");

  const scrollTop = await originalNav.evaluate((element) => {
    const input = element.querySelector<HTMLInputElement>('input[role="combobox"]');
    if (!input) throw new Error("Settings search is missing");
    input.focus({ preventScroll: true });
    element.scrollTop = 120;
    return element.scrollTop;
  });
  expect(scrollTop).toBeGreaterThan(0);

  const assertPreserved = async () => {
    expect(await originalNav.evaluate((element) => ({
      sameNode: element === document.querySelector("[data-settings-nav]"),
      focused: document.activeElement === element.querySelector('input[role="combobox"]'),
      scrollTop: element.scrollTop,
    }))).toEqual({ sameNode: true, focused: true, scrollTop });
  };
  await assertPreserved();

  // Dispatch activation without moving focus, as when navigation originates
  // elsewhere in the application while the search field remains focused.
  const open = async (name: string) => {
    await nav.getByRole("button", { name, exact: true }).evaluate((button: HTMLButtonElement) => button.click());
  };
  await open("Account");
  await expect(page.locator('[data-settings-page="account"]')).toBeVisible();
  await assertPreserved();
  await open("Providers");
  await expect(page.locator("[data-providers-main]")).toBeVisible();
  await assertPreserved();

  await page.evaluate(() => { (window as unknown as { __failSettingsAppearance: boolean }).__failSettingsAppearance = true; });
  await open("Appearance");
  await expect(page.locator("[data-error-boundary-details]")).toContainText("Injected appearance failure");
  expect(instrumented).toBe(true);
  await assertPreserved();

  await page.evaluate(() => { (window as unknown as { __failSettingsAppearance: boolean }).__failSettingsAppearance = false; });
  await page.locator("[data-error-boundary-retry]").evaluate((button: HTMLButtonElement) => button.click());
  await expect(page.locator('[data-settings-page="appearance"]')).toBeVisible();
  await assertPreserved();
});
