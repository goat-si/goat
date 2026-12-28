// Several accounts of one provider (multi-account PR 3): the picker's switcher, "Set default" and the thread-only bar, the
// numbered composer mark, and Settings > Providers with its account cards and dialogs, in Light and Dark.
// GOAT2_SHOTS_DIR keeps the screenshots for the pull request.
import { expect, test, type Page } from "@playwright/test";

test.use({ deviceScaleFactor: 2 });

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";
type Win = { __goat2Fake: { received: Array<Record<string, unknown>> }; __goat2FakeProviders: { setUsage(id: string, usage: unknown): void; completeAuth(id: string, email: string): void; refuseSignIn(id: string, sibling: string): void; setHealth(id: string, health: unknown): void } };
const sent = (page: Page, type: string) => page.evaluate((t) => (window as unknown as Win).__goat2Fake.received.filter((f) => f.type === t), type);

async function open(page: Page, scene: string, scheme: "light" | "dark") {
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), scheme);
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=" + scene);
  // The first scene of a run waits for the dev server to compile the app.
  await page.waitForFunction(() => "__goat2Fake" in window);
  await expect(page.locator("[data-providers-main], [data-thread-sidebar-header]").first()).toBeVisible({ timeout: 30_000 });
}

const usage = (page: Page) => page.evaluate(() => {
  const at = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
  const win = (id: string, session: number, weekly: number) => ({ providerInstanceId: id, checkedAt: at(0), windows: [
    { id: "session", kind: "session", label: "5h", usedPercent: session, resetsAt: at(3) },
    { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: weekly, resetsAt: at(60) },
  ] });
  const fake = (window as unknown as Win).__goat2FakeProviders;
  fake.setUsage("codex", win("codex", 88, 41));
  fake.setUsage("codex-2", win("codex-2", 16, 9));
});

for (const scheme of ["light", "dark"] as const) {
  test("the picker switches one thread to another account and sets the default (" + scheme + ")", async ({ page }) => {
    await open(page, "1NEM-1", scheme);
    await usage(page);
    const chip = page.getByRole("button", { name: /model: gpt-6\.1-sol/ });
    await expect(chip.locator("[data-provider-account-index]")).toHaveCount(0);
    await chip.click({ timeout: 30_000 });
    const picker = page.getByRole("dialog", { name: "Choose a model" });
    const before = await picker.boundingBox();
    expect(before).toMatchObject({ width: 420, height: 360 });
    await expect(picker.locator('[data-rail-provider^="codex"]')).toHaveCount(1);
    await expect(picker.locator("[data-account-override-bar]")).toHaveCount(0);
    await picker.locator("[data-account-pill]").click();
    const menu = picker.getByRole("menu", { name: "Codex accounts" });
    await expect(menu.getByRole("menuitemradio")).toHaveCount(2);
    // The room each account has left: the tighter of its two limits.
    await expect(picker.locator("[data-account-pill] [data-account-left]")).toHaveText("12%");
    await expect(menu.locator('[data-account-menu-row="codex-2"] [data-account-left]')).toHaveText("84%");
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
    expect(await sent(page, "patch_provider_accounts")).toEqual([expect.objectContaining({ driver: "codex", edit: { kind: "set_default", instanceId: "codex-2" } })]);
    expect(await sent(page, "update_settings")).toEqual([]);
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

    // A limit the host reports, a pause that keeps the sign-in, and the rules, each saved with one click.
    await page.evaluate(() => {
      (window as unknown as Win).__goat2FakeProviders.setHealth("codex-2", { status: "cooldown", closedReason: "quota_exhausted", cooldownUntil: new Date(Date.now() + 2.5 * 3_600_000).toISOString() });
    });
    await expect(main.locator('[data-account-card="codex-2"] [data-account-health]')).toContainText("This account's limit is used up.");
    await main.getByRole("button", { name: "Pause Personal" }).click();
    await expect(main.locator('[data-account-card="codex"]')).toContainText("Paused");
    const rules = main.locator("[data-account-policy]");
    await rules.getByRole("switch", { name: "Allow Codex extra credits" }).click();
    await expect(rules.getByRole("switch", { name: "Allow Codex extra credits" })).toBeChecked();
    expect(await sent(page, "update_settings")).toEqual([expect.objectContaining({ codexAllowExtraCredits: true })]);
    await rules.scrollIntoViewIfNeeded();
    await page.mouse.move(5, 5);
    await main.screenshot({ path: SHOTS + "/rules-" + scheme + ".png" });
    await main.getByRole("button", { name: "Resume Personal" }).click();
    expect(await sent(page, "set_provider_instance")).toEqual([]);

    await main.getByRole("button", { name: "Sign out of Work only" }).click();
    const leave = page.getByRole("alertdialog");
    await expect(leave.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.screenshot({ path: SHOTS + "/logout-" + scheme + ".png" });
    await page.keyboard.press("Escape");
    await expect(leave).toHaveCount(0);
    expect(await sent(page, "provider_auth_logout")).toEqual([]);

    await main.getByRole("button", { name: "Add another account" }).click();
    const add = page.getByRole("dialog", { name: "Add a Codex account" });
    await expect(add.getByLabel("Account name (optional)")).toBeFocused();
    await add.getByLabel("Account name (optional)").fill("Side");
    await page.screenshot({ path: SHOTS + "/add-name-" + scheme + ".png" });
    await page.keyboard.press("Enter");
    const signIn = page.getByRole("dialog", { name: "Sign in to Side" });
    await expect(signIn.getByRole("button", { name: "Copy sign-in link" })).toBeVisible();
    await page.screenshot({ path: SHOTS + "/add-sign-in-" + scheme + ".png" });
    // The host refuses an account another entry uses: the dialog names it and offers a new link in the same place.
    await page.evaluate(() => { (window as unknown as Win).__goat2FakeProviders.refuseSignIn("codex-3", "codex-2"); });
    const repeat = page.getByRole("dialog", { name: "This account is already here" });
    await expect(repeat).toContainText("Work uses the same sign-in");
    await page.screenshot({ path: SHOTS + "/add-duplicate-" + scheme + ".png" });
    await repeat.getByRole("button", { name: "Use a different account" }).click();
    await expect(signIn.getByRole("button", { name: "Copy sign-in link" })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(signIn).toHaveCount(0);
    await expect(main.locator("[data-account-card]")).toHaveCount(2);
    expect(await sent(page, "delete_provider_instance")).toEqual([expect.objectContaining({ instanceId: "codex-3" })]);
  });

  test("a thread at its limit offers the account with room, and moves only itself (" + scheme + ")", async ({ page }) => {
    await open(page, "machine-picker", scheme);
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click({ timeout: 30_000 });
    const chip = page.getByRole("button", { name: /^New thread model:/ });
    await chip.click();
    const picker = page.locator("[data-model-chip-popup]");
    await picker.locator('[data-rail-provider="codex"]').click();
    // Another model than the one already shown, so the chat is on a chosen account and stays there at the limit.
    await picker.getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
    await page.keyboard.press("Escape");
    await page.evaluate(() => {
      const at = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
      const win = (id: string, used: number) => ({ providerInstanceId: id, checkedAt: at(0), windows: [{ id: "session", kind: "session", label: "5h", usedPercent: used, resetsAt: at(3) }] });
      const fake = (window as unknown as Win).__goat2FakeProviders;
      fake.setUsage("codex", win("codex", 100));
      fake.setUsage("codex-2", win("codex-2", 16));
    });
    const bar = page.locator("[data-rate-limit-recovery]");
    await expect(bar.locator("[data-limit-choice]")).toHaveText(["Use Work in this thread", "Choose another model", "Wait for the reset"]);
    await bar.screenshot({ path: SHOTS + "/limit-" + scheme + ".png" });
    await bar.getByRole("button", { name: "Use Work in this thread" }).click();
    await expect(chip.locator("[data-provider-account-index]")).toHaveAttribute("data-provider-account-index", "2");
    await expect(bar).toHaveCount(0);
    expect(await sent(page, "update_settings")).toEqual([]);
  });
}

for (const scheme of ["light", "dark"] as const) for (const width of [1440, 390]) {
  test(`unnamed account sign-in and rename (${scheme}, ${width})`, async ({ page }) => {
    await open(page, "1PBB-2", scheme);
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(() => { window.open = () => null; });
    const main = page.locator("[data-providers-main]");
    await main.getByRole("button", { name: "Add another account" }).click();
    const add = page.getByRole("dialog", { name: "Add a Codex account" });
    await add.screenshot({ path: `${SHOTS}/add-dialog-${scheme}-${width}.png` });
    await add.getByLabel("Account name (optional)").press("Enter");
    await expect(page.getByRole("dialog", { name: "Sign in to Codex" })).toBeVisible();
    expect((await sent(page, "set_provider_instance")).at(-1)).not.toHaveProperty("displayName");
    await page.evaluate(() => (window as unknown as Win).__goat2FakeProviders.completeAuth("codex-3", "alice@example.com"));
    await page.getByRole("dialog", { name: "a•••@example.com is ready" }).getByRole("button", { name: "Done" }).click();
    const card = main.locator('[data-account-card="codex-3"]');
    await expect(card.locator("[data-account-name]")).toHaveText("a•••@example.com");
    await card.getByRole("button", { name: "Rename a•••@example.com" }).click();
    await expect(card.locator("input")).toHaveValue("");
    await card.locator("input").fill("Work 2");
    await card.getByRole("button", { name: "Save" }).click();
    await expect(card.locator("[data-account-name]")).toHaveText("Work 2");
    await card.getByRole("button", { name: "Rename Work 2" }).click();
    await card.locator("input").fill("");
    await card.getByRole("button", { name: "Save" }).click();
    await expect(card.locator("[data-account-name]")).toHaveText("a•••@example.com");
    await main.screenshot({ path: `${SHOTS}/account-cards-${scheme}-${width}.png` });
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.mouse.move(5, 5);
    const chip = page.getByRole("button", { name: /^New thread model:/ });
    await chip.click();
    const picker = page.locator("[data-model-chip-popup]");
    await picker.locator('[data-rail-provider="codex"]').click();
    await picker.locator("[data-account-pill]").click();
    await expect(picker.locator('[data-account-menu-row="codex-3"]')).toContainText("a•••@example.com");
    await picker.screenshot({ path: `${SHOTS}/picker-dropdown-${scheme}-${width}.png` });
    await picker.locator('[data-account-menu-row="codex-3"] [data-choice-row]').click();
    await expect(chip).toHaveAccessibleName(/a•••@example.com/);
  });
}

for (const scheme of ["light", "dark"] as const) {
  test("Settings lists a provider once and shows its accounts beside it (" + scheme + ")", async ({ page }) => {
    await open(page, "1PBB-2", scheme);
    const list = page.locator("[data-providers-sidebar]");
    const codex = list.locator('[data-provider-row="codex"]');
    await expect(list.locator("[data-provider-row]")).toHaveCount(9);
    await expect(codex).toHaveText("CodexReady · 2 accounts");
    await page.locator('[data-account-card="codex-2"] [data-account-name]').click();
    await expect(page.locator('[data-provider-detail="codex-2"]')).toBeVisible();
    await expect(codex).toHaveAttribute("aria-current", "page");
    await page.mouse.move(1400, 880);
    await page.screenshot({ path: SHOTS + "/provider-rows-" + scheme + ".png" });
    await list.getByRole("textbox", { name: "Search providers" }).fill("work");
    await expect(list.locator("[data-provider-row]")).toHaveCount(1);
    await expect(codex).toBeVisible();
  });
}

for (const [scheme, lang] of [["light", "en"], ["dark", "en"], ["light", "ko"]] as const) {
  test("a new default asks about running threads when the person wants that (" + scheme + ", " + lang + ")", async ({ page }) => {
    await open(page, "1PBB-2", scheme);
    await page.evaluate((l) => {
      document.documentElement.lang = l;
      // A thread that works on the account which stops being the default.
      const { world } = (window as unknown as { __goat2Fake: { world: { threads: Record<string, unknown> } } }).__goat2Fake;
      world.threads["runs-on-codex"] = { card: { id: "runs-on-codex", activeRunId: "run", engine: { providerInstanceId: "codex" } }, lines: [] };
    }, lang);
    const main = page.locator("[data-providers-main]");
    const policy = main.locator("[data-account-policy] select");
    // Nobody chose: threads move, and nothing is asked.
    await expect(policy).toHaveValue("restart");
    await policy.scrollIntoViewIfNeeded();
    await page.mouse.move(5, 5);
    await main.screenshot({ path: SHOTS + "/running-rule-" + scheme + "-" + lang + ".png" });
    await policy.selectOption("ask");
    await main.locator('[data-account-card="codex-2"] [data-account-set-default]').click();
    const ask = page.getByRole("alertdialog");
    await expect(ask.getByRole("button")).toHaveText(lang === "ko" ? ["쓰던 계정 유지", "새 계정으로 이동"] : ["Stay on their account", "Move to the new account"]);
    await page.screenshot({ path: SHOTS + "/running-ask-" + scheme + "-" + lang + ".png" });
    await ask.getByRole("button").nth(1).click();
    await expect(ask).toHaveCount(0);
    const edits = (await sent(page, "patch_provider_accounts")).map((f) => f.edit);
    expect(edits).toEqual([{ kind: "set_default", instanceId: "codex-2" }, { kind: "move_threads", instanceId: "codex-2" }]);
  });
}

for (const scheme of ["light", "dark"] as const) for (const width of [1440, 390]) {
  test(`a card deletes its own account and keeps the keyboard focus (${scheme}, ${width})`, async ({ page }) => {
    await open(page, "1PBB-2", scheme);
    await page.setViewportSize({ width, height: 900 });
    const main = page.locator("[data-providers-main]");
    const card = main.locator('[data-account-card="codex-2"]');
    const ask = page.getByRole("alertdialog");
    await card.locator("[data-account-name]").click();
    await expect(page.locator('[data-provider-detail="codex-2"]')).toBeVisible();
    // Off, the account counts as signed out: before, its card held Resume alone.
    await main.locator('[data-provider-detail] [role="switch"]').first().click();
    await expect(card.locator("[data-account-actions] button")).toHaveText(["Resume", "Delete"]);
    await expect(main.locator('[data-account-card="codex"]').getByRole("button", { name: /^Delete/ })).toHaveCount(0);
    expect(await main.locator("[data-account-cards]").evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    await page.mouse.move(5, 5);
    await main.locator("[data-account-cards]").screenshot({ path: `${SHOTS}/card-delete-${scheme}-${width}.png` });

    const remove = card.getByRole("button", { name: "Delete Work" });
    await remove.press("Enter");
    await expect(ask).toContainText("Delete Codex · Work?");
    await expect(ask.getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.screenshot({ path: `${SHOTS}/card-delete-ask-${scheme}-${width}.png` });
    await page.keyboard.press("Escape");
    await expect(ask).toHaveCount(0);
    await expect(remove).toBeFocused();
    expect(await sent(page, "delete_provider_instance")).toEqual([]);

    // The account on the page: the provider's next account takes over, and its heading says so.
    await remove.click();
    await ask.getByRole("button", { name: "Confirm" }).click();
    await expect(page.locator('[data-provider-detail="codex"]')).toBeVisible();
    await expect(ask).toHaveCount(0);
    await expect(main.getByRole("heading", { level: 1 })).toBeFocused();
    expect(await sent(page, "delete_provider_instance")).toEqual([expect.objectContaining({ instanceId: "codex-2" })]);
  });
}

test("deleting another account's card keeps the page and moves the focus to the nearest card", async ({ page }) => {
  await open(page, "1PBB-2", "light");
  const main = page.locator("[data-providers-main]");
  const ask = page.getByRole("alertdialog");
  await page.evaluate(() => { window.open = () => null; });
  await main.getByRole("button", { name: "Add another account" }).click();
  await page.getByLabel("Account name (optional)").fill("Side");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog", { name: "Sign in to Side" })).toBeVisible();
  await page.evaluate(() => (window as unknown as Win).__goat2FakeProviders.completeAuth("codex-3", "side@example.com"));
  await page.getByRole("button", { name: "Done" }).click();
  await main.locator('[data-account-card="codex"] [data-account-name]').click();
  await main.getByRole("button", { name: "Delete Side" }).click();
  await ask.getByRole("button", { name: "Confirm" }).click();
  await expect(main.locator("[data-account-card]")).toHaveCount(2);
  await expect(ask).toHaveCount(0);
  await expect(page.locator('[data-provider-detail="codex"]')).toBeVisible();
  await expect(main.locator('[data-account-card="codex-2"] [data-account-name]')).toBeFocused();
  // The sign-out dialog's own Delete account ends the same way.
  await main.getByRole("button", { name: "Sign out of Work only" }).click();
  await ask.getByRole("button", { name: "Delete account" }).click();
  await expect(ask).toHaveCount(0);
  await expect(main.locator("[data-account-card]")).toHaveCount(0);
  await expect(main.getByRole("heading", { level: 1 })).toBeFocused();
});

test("the account cards and dialogs hold Korean text in a narrow window", async ({ page }) => {
  await open(page, "1PBB-2", "light");
  await page.evaluate(() => { document.documentElement.lang = "ko"; });
  await page.setViewportSize({ width: 768, height: 900 });
  const row = page.locator('[data-provider-row="codex"]');
  if (await row.isVisible()) await row.click();
  await expect(page.locator("[data-account-card]")).toHaveCount(2);
  await usage(page);
  await expect(page.locator('[data-account-card="codex-2"]')).toContainText("Work만 로그아웃");
  const overflow = await page.locator("[data-account-cards]").evaluate((el) => el.scrollWidth - el.clientWidth);
  expect(overflow).toBeLessThanOrEqual(0);
  await page.screenshot({ path: SHOTS + "/korean-narrow.png" });
});
