import { expect, test } from "@playwright/test";

test("finds and navigates matches from shortcut and thread menu", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press(process.platform === "darwin" ? "Meta+f" : "Control+f");
  const input = page.getByRole("searchbox", { name: "Find in thread" });
  await expect(input).toBeFocused();
  await input.fill("sidebar");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await expect.poll(() => page.evaluate(() => CSS.highlights.get("goat-thread-find-active")?.size ?? 0)).toBe(1);
  await page.getByRole("button", { name: "Next match" }).click();
  await expect(page.locator("[data-thread-find-bar]")).toContainText("2/2");
  await page.getByRole("button", { name: "Previous match" }).click();
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await page.keyboard.press("Escape");
  await expect(input).toHaveCount(0);
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "More" }).hover();
  await page.getByRole("menuitem", { name: "Find in thread" }).click();
  await expect(input).toBeFocused();
  await input.fill("sidebar");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await page.screenshot({ path: "e2e/out/find-bar.png", animations: "disabled" });
});


test("the menu opens find on another thread", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "More" }).hover();
  await page.getByRole("menuitem", { name: "Find in thread" }).click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  await expect(page.getByRole("searchbox", { name: "Find in thread" })).toBeFocused();
});

test("starts at the first match at or after the viewport", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 500 });
  await page.goto("/?fake=v1-minimap");
  const timeline = page.locator('[data-timeline="t-billing"]');
  const middle = timeline.locator('[data-timeline-row-kind="message"]').filter({ hasText: "Also check the thread list on narrow windows." });
  await expect(middle).toBeVisible();
  await middle.scrollIntoViewIfNeeded();
  await page.keyboard.press(process.platform === "darwin" ? "Meta+f" : "Control+f");
  await page.getByRole("searchbox", { name: "Find in thread" }).fill("keyed");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("2/3");
});


const FIND = process.platform === "darwin" ? "Meta+f" : "Control+f";

test("Cmd+F opens find in the GOAT Bot chat, and Search history opens on this conversation with the query", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  const timeline = page.locator('[data-bot-timeline="t-reviewer"]');
  await expect(timeline).toContainText("Finished reviewing opencodex #7712");
  await page.keyboard.press(FIND);
  const input = timeline.getByRole("searchbox", { name: "Find in thread" });
  await expect(input).toBeFocused();
  await input.fill("7712");
  await expect(timeline.locator("[data-thread-find-bar]")).toContainText(/^\s*1\/\d+/);
  await expect.poll(() => page.evaluate(() => CSS.highlights.get("goat-thread-find-active")?.size ?? 0)).toBe(1);
  await timeline.locator("[data-thread-find-history]").click();
  const dialog = page.locator("[data-history-search]");
  await expect(dialog.locator("[data-history-search-input]")).toHaveValue("7712");
  await expect(dialog.locator('[data-history-scope="thread"]')).toHaveAttribute("aria-pressed", "true");
  const hits = dialog.locator("[data-history-hit]");
  await expect(hits.first()).toBeVisible();
  const inThread = await hits.count();
  for (let i = 0; i < inThread; i++) await expect(hits.nth(i)).toContainText("7712");
  await dialog.locator('[data-history-scope="all"]').click();
  await expect.poll(() => hits.count()).toBeGreaterThan(inThread);
  // Escape closes the dialog first and gives the keyboard back to the find bar; the next Escape closes the bar.
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(timeline.locator("[data-thread-find-history]")).toBeFocused();
  await page.keyboard.press(FIND);
  await expect(input).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(input).toHaveCount(0);
});

test("Search history from a thread's find bar opens This thread on the find query", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press(FIND);
  await page.getByRole("searchbox", { name: "Find in thread" }).fill("sidebar");
  await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
  await page.locator("[data-thread-find-history]").click();
  const dialog = page.locator("[data-history-search]");
  await expect(dialog.locator("[data-history-search-input]")).toHaveValue("sidebar");
  await expect(dialog.locator('[data-history-scope="thread"]')).toHaveAttribute("aria-pressed", "true");
  await expect(dialog.locator("[data-history-hit]").first()).toContainText("sidebar");
  // Cmd+F inside the dialog selects its query instead of opening anything else.
  await dialog.locator('[data-history-scope="thread"]').focus();
  await page.keyboard.press(FIND);
  await expect(dialog.locator("[data-history-search-input]")).toBeFocused();
});

test("Ctrl+F on macOS stays text editing in the composer", async ({ page }) => {
  // The page runs as macOS on every runner: there Ctrl+F moves the cursor, Cmd+F finds.
  await page.addInitScript(() => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }));
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.locator('[data-goat2-composer-editor="true"]').first().click();
  await page.keyboard.press("Control+f");
  await expect(page.getByRole("searchbox", { name: "Find in thread" })).toHaveCount(0);
  await page.keyboard.press("Meta+f");
  await expect(page.getByRole("searchbox", { name: "Find in thread" })).toBeFocused();
});

test("Cmd+F in a side chat finds in the side chat, not its main thread", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Alt+KeyS");
  const side = page.locator("[data-side-chat-surface]");
  await expect(side.locator('[role="textbox"][aria-label="Message"]')).toBeFocused();
  await page.keyboard.type("Where does the plover config live?");
  await page.keyboard.press("Enter");
  await expect(side).toContainText("Where does the plover config live?");
  await side.locator('[role="textbox"][aria-label="Message"]').focus();
  await page.keyboard.press(FIND);
  const sideFind = side.getByRole("searchbox", { name: "Find in thread" });
  await expect(sideFind).toBeFocused();
  await sideFind.fill("plover");
  await expect(side.locator("[data-thread-find-bar]")).toContainText(/1\/\d+/);
  await expect(page.locator('[data-timeline="t-billing"] [data-thread-find-bar]')).toHaveCount(0);
});

test("Cmd+F in a bot's split thread finds in that thread, side by side and as a narrow takeover", async ({ page }) => {
  for (const width of [1440, 700]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?fake=2R-1");
    await expect(page.locator('[data-bot-timeline="t-reviewer"]')).toBeVisible();
    await page.getByRole("button", { name: "Split thread" }).click();
    await page.getByRole("dialog", { name: "Split thread" }).locator("button.goat2-modal-row").first().click();
    const pane = page.locator("[data-split-thread-pane]");
    await expect(pane.getByRole("textbox", { name: "Message" })).toBeVisible();
    if (width > 880) await pane.getByRole("textbox", { name: "Message" }).click();
    await page.keyboard.press(FIND);
    await expect(pane.getByRole("searchbox", { name: "Find in thread" })).toBeFocused();
    await expect(page.locator('[data-bot-timeline="t-reviewer"] [data-thread-find-bar]')).toHaveCount(0);
    await page.keyboard.press("Escape");
    await pane.getByRole("button", { name: "Close split thread" }).click().catch(() => page.getByRole("button", { name: "Back", exact: true }).click());
  }
});

/** Waits until the row and everything above it has finished fading in, so a screenshot shows it. */
async function opaque(page: import("@playwright/test").Page, selector: string) {
  await page.waitForFunction((sel) => {
    for (let el = document.querySelector(sel); el; el = el.parentElement) if (getComputedStyle(el).opacity !== "1") return false;
    return document.querySelector(sel) !== null;
  }, selector);
}

for (const theme of ["light", "dark"] as const) {
  test(`Cmd+F screenshots in a thread and the GOAT Bot chat (${theme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
    await page.keyboard.press(FIND);
    await page.getByRole("searchbox", { name: "Find in thread" }).fill("sidebar");
    await expect(page.locator("[data-thread-find-bar]")).toContainText("1/2");
    await page.screenshot({ path: `e2e/out/cmd-f-thread-${theme}.png`, animations: "disabled" });
    // Verify 3-4 digit counters (e.g. 221/231) stay on a single line without wrapping.
    const counter = page.locator("[data-thread-find-count]");
    await counter.evaluate((el) => { el.textContent = "221/231"; });
    const box = await counter.boundingBox();
    expect(box).not.toBeNull();
    expect(box!.height).toBeLessThanOrEqual(22);
    await page.locator("[data-thread-find-bar]").screenshot({ path: `e2e/out/cmd-f-counter-${theme}.png`, animations: "disabled" });
    await page.goto("/?fake=2R-1");
    const timeline = page.locator('[data-bot-timeline="t-reviewer"]');
    await expect(timeline).toContainText("Finished reviewing opencodex #7712");
    await opaque(page, '[data-bot-timeline="t-reviewer"] [data-timeline-row-kind="message"]');
    await page.keyboard.press(FIND);
    await timeline.getByRole("searchbox", { name: "Find in thread" }).fill("7712");
    await expect(timeline.locator("[data-thread-find-bar]")).toContainText(/1\/\d+/);
    await page.screenshot({ path: `e2e/out/cmd-f-bot-${theme}.png`, animations: "disabled" });
    await timeline.locator("[data-thread-find-history]").click();
    await expect(page.locator("[data-history-hit]").first()).toBeVisible();
    await page.screenshot({ path: `e2e/out/cmd-f-bot-history-${theme}.png`, animations: "disabled" });
  });
}

