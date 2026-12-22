// Several accounts of one provider (multi-account PR 3): the picker's switcher, "Set default" and the thread-only bar, the
// numbered composer mark, and Settings > Providers with its account cards and dialogs, in Light and Dark.
// GOAT2_SHOTS_DIR keeps the screenshots for the pull request.
import { expect, test, type Page } from "@playwright/test";

test.use({ deviceScaleFactor: 2 });

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";
type Win = { __goat2Fake: { received: Array<Record<string, unknown>> }; __goat2FakeProviders: { setUsage(id: string, usage: unknown): void; completeAuth(id: string, email: string): void } };
const sent = (page: Page, type: string) => page.evaluate((t) => (window as unknown as Win).__goat2Fake.received.filter((f) => f.type === t), type);

async function open(page: Page, scene: string, scheme: "light" | "dark") {
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), scheme);
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=" + scene);
}

const usage = (page: Page) => page.evaluate(() => {
  const at = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
  const win = (session: number, weekly: number) => ({ checkedAt: at(0), windows: [
    { id: "session", kind: "session", label: "5h", usedPercent: session, resetsAt: at(3) },
    { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: weekly, resetsAt: at(60) },
  ] });
  const fake = (window as unknown as Win).__goat2FakeProviders;
  fake.setUsage("codex", win(88, 41));
  fake.setUsage("codex-2", win(16, 9));
});

for (const scheme of ["light", "dark"] as const) {
  test("the picker switches one thread to another account and sets the default (" + scheme + ")", async ({ page }) => {
    await open(page, "1NEM-1", scheme);
    const chip = page.getByRole("button", { name: /model: gpt-6\.1-sol/ });
    await expect(chip.locator("[data-provider-account-index]")).toHaveCount(0);
    await chip.click();
    const picker = page.getByRole("dialog", { name: "Choose a model" });
    const before = await picker.boundingBox();
    expect(before).toMatchObject({ width: 420, height: 360 });
    await expect(picker.locator('[data-rail-provider^="codex"]')).toHaveCount(1);
    await expect(picker.locator("[data-account-override-bar]")).toHaveCount(0);
    await picker.locator("[data-account-pill]").click();
    const menu = picker.getByRole("menu", { name: "Codex accounts" });
    await expect(menu.getByRole("menuitemradio")).toHaveCount(2);
    await picker.screenshot({ path: SHOTS + "/picker-menu-" + scheme + ".png" });
    await menu.locator('[data-account-menu-row="codex-2"]').getByRole("menuitemradio").click();
    await expect(picker.locator("[data-account-override-bar]")).toContainText("This thread only: Work");
    expect((await picker.locator("[data-account-override-bar]").boundingBox())?.height).toBe(28);
    expect((await picker.locator("[data-model-footer]").boundingBox())?.height).toBe(36);
    expect(await picker.boundingBox()).toEqual(before);
    // A turn is running here: the switch waits for the next one and says which account it moves to.
    await expect(page.locator("[data-deferred-switch-notice]")).toContainText("Work");
    expect(await sent(page, "update_settings")).toEqual([]);
    await page.mouse.move(5, 5);
    await picker.screenshot({ path: SHOTS + "/picker-bar-" + scheme + ".png" });
    await picker.locator("[data-account-revert]").click();
    await expect(picker.locator("[data-account-override-bar]")).toHaveCount(0);
    // One click makes the other account the default; the thread itself stays where it is.
    await picker.locator("[data-account-pill]").click();
    await picker.locator('[data-account-menu-row="codex-2"] [data-account-set-default]').click();
    expect(await sent(page, "update_settings")).toEqual([expect.objectContaining({ providerOrder: expect.arrayContaining(["codex-2", "codex"]) })]);
    await expect(menu.locator("[data-account-menu-row]").first()).toHaveAttribute("data-account-menu-row", "codex-2");
  });

  test("a new thread on another account shows its number on the composer mark (" + scheme + ")", async ({ page }) => {
    await open(page, "machine-picker", scheme);
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click({ timeout: 30_000 });
    const chip = page.getByRole("button", { name: /^New thread model:/ });
    await chip.click();
    const picker = page.locator("[data-model-chip-popup]");
    await picker.locator('[data-rail-provider="codex"]').click();
    await picker.getByRole("button", { name: "GPT-6.1 Sol", exact: true }).click();
    await expect(chip.locator("[data-provider-account-index]")).toHaveCount(0);
    await picker.locator("[data-account-pill]").click();
    await picker.locator('[data-account-menu-row="codex-2"]').getByRole("menuitemradio").click();
    await expect(chip.locator("[data-provider-account-index]")).toHaveAttribute("data-provider-account-index", "2");
    await page.keyboard.press("Escape");
    await page.mouse.move(5, 5);
    await page.locator("[data-composer-model-phrase]").first().screenshot({ path: SHOTS + "/chip-" + scheme + ".png" });
  });

  test("Settings lists the accounts and adds one without leaving a trace on cancel (" + scheme + ")", async ({ page }) => {
    await open(page, "1PBB-2", scheme);
    await page.evaluate(() => { window.open = () => null; });
    const main = page.locator("[data-providers-main]");
    await expect(main.locator("[data-account-card]")).toHaveCount(2);
    await usage(page);
    await expect(main.locator('[data-account-card="codex-2"] [role="progressbar"]')).toHaveCount(2);
    await main.locator('[data-account-card="codex-2"] [data-account-set-default]').click();
    await expect(main.locator("[data-account-card]").first()).toHaveAttribute("data-account-card", "codex-2");
    await main.locator('[data-account-card="codex"] [data-account-move="up"]').click();
    await expect(main.locator("[data-account-card]").first()).toHaveAttribute("data-account-card", "codex");
    await page.mouse.move(5, 5);
    await main.screenshot({ path: SHOTS + "/cards-" + scheme + ".png" });

    await main.getByRole("button", { name: "Sign out of Work only" }).click();
    const leave = page.getByRole("alertdialog");
    await expect(leave.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.screenshot({ path: SHOTS + "/logout-" + scheme + ".png" });
    await page.keyboard.press("Escape");
    await expect(leave).toHaveCount(0);
    expect(await sent(page, "provider_auth_logout")).toEqual([]);

    await main.getByRole("button", { name: "Add another account" }).click();
    const add = page.getByRole("dialog", { name: "Add a Codex account" });
    await expect(add.getByLabel("Account name")).toBeFocused();
    await add.getByLabel("Account name").fill("Side");
    await page.screenshot({ path: SHOTS + "/add-name-" + scheme + ".png" });
    await page.keyboard.press("Enter");
    const signIn = page.getByRole("dialog", { name: "Sign in to Side" });
    await expect(signIn.getByRole("button", { name: "Copy sign-in link" })).toBeVisible();
    await page.screenshot({ path: SHOTS + "/add-sign-in-" + scheme + ".png" });
    await page.keyboard.press("Escape");
    await expect(signIn).toHaveCount(0);
    await expect(main.locator("[data-account-card]")).toHaveCount(2);
    expect(await sent(page, "delete_provider_instance")).toEqual([expect.objectContaining({ instanceId: "codex-3" })]);
  });
}
