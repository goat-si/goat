// UX audit R4 and R10 (docs/design/devlog/2026-12-07-ux-bug-audit.md): Settings pages with a list beside a detail
// (Providers, Machines) squeezed the detail to a few characters at 768 px, the DESIGN.md pre-ship width, and at 390 px.
// Coordinator decision 2026-12-07: when the list and detail share less than ~900 px the page drills down (the list
// full width; picking a row opens the detail with a Back control; history keeps the selection), and inside a detail
// narrower than ~520 px each label sits above its value.
import { expect, test, type Locator, type Page } from "@playwright/test";

const box = async (l: Locator) => {
  const b = await l.boundingBox();
  if (b === null) throw new Error("not rendered");
  return b;
};

async function openMachines(page: Page) {
  await page.goto("/?fake=settings-general");
  await page.getByRole("button", { name: "Machines", exact: true }).or(page.getByRole("link", { name: "Machines", exact: true })).first().click();
  await expect(page.locator('[data-settings-page="machines"]')).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) {
  test(`${scheme}: Providers at 768 px opens the picked provider full width with a Back control`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 768, height: 900 });
    await page.goto("/?fake=1PBB-2");
    const detail = page.locator('[data-provider-detail="codex"]');
    await expect(detail).toBeVisible();
    // The detail gets the page's width: at least 480 px, not the few characters beside a 280 px list.
    expect((await box(detail)).width).toBeGreaterThanOrEqual(480);
    await expect(page.getByRole("navigation", { name: "Providers" })).toBeHidden();
    // The signed-in account reads in at most two lines of words (it wrapped one character per line).
    const account = await box(detail.getByText(/@example\.com/));
    expect(account.height).toBeLessThan(40);
    expect(account.width).toBeGreaterThanOrEqual(100);
    await page.screenshot({ path: test.info().outputPath(`providers-768-detail-${scheme}.png`) });

    const back = page.getByRole("button", { name: "Back to Providers" });
    await back.click();
    const list = page.getByRole("navigation", { name: "Providers" });
    await expect(list).toBeVisible();
    await expect(detail).toBeHidden();
    const main = page.locator('[data-settings-page="providers"]');
    expect((await box(list)).width).toBeGreaterThan((await box(main)).width - 2);
    // Focus returns to the row that was open.
    await expect(list.locator('[data-provider-row="codex"]')).toBeFocused();
    await page.screenshot({ path: test.info().outputPath(`providers-768-list-${scheme}.png`) });

    await list.locator('[data-provider-row]').nth(1).click();
    await expect(list).toBeHidden();
    await expect(page.getByRole("button", { name: "Back to Providers" })).toBeFocused();
    // History keeps the selection: Back in the browser returns to the list.
    await page.goBack();
    await expect(list).toBeVisible();
  });

  test(`${scheme}: Machines at 768 px lists machines full width, then opens one with a Back control`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 768, height: 900 });
    await openMachines(page);
    const list = page.getByRole("navigation", { name: "Machines", exact: true });
    await expect(list).toBeVisible();
    const main = page.locator('[data-settings-page="machines"]');
    expect((await box(list)).width).toBeGreaterThan((await box(main)).width - 2);
    await page.screenshot({ path: test.info().outputPath(`machines-768-list-${scheme}.png`) });
    await list.getByRole("button", { name: /This device/ }).click();
    await expect(list).toBeHidden();
    const heading = page.getByRole("heading", { level: 1, name: "This device" });
    await expect(heading).toBeVisible();
    // The status line under the name stays on one line (it broke into three at 768).
    const detail = page.locator("[data-settings-ld-detail]");
    expect((await box(detail)).width).toBeGreaterThanOrEqual(480);
    await expect(page.getByRole("button", { name: "Back to Machines" })).toBeFocused();
    await page.screenshot({ path: test.info().outputPath(`machines-768-detail-${scheme}.png`) });
    await page.getByRole("button", { name: "Back to Machines" }).click();
    await expect(list).toBeVisible();
  });

  test(`${scheme}: Providers at 390 px puts each label above its value`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/?fake=1PBB-2");
    const detail = page.locator('[data-provider-detail="codex"]');
    await expect(detail).toBeVisible();
    const label = detail.getByText("Signed in as", { exact: true });
    const value = detail.getByText(/@example\.com/);
    const l = await box(label);
    const v = await box(value);
    expect(v.y).toBeGreaterThanOrEqual(l.y + l.height - 1);
    expect(v.height).toBeLessThan(40);
    expect(v.width).toBeGreaterThanOrEqual(100);
    // Nothing in the detail runs past the window.
    const overflow = await detail.evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(overflow).toBeLessThanOrEqual(0);
    await page.screenshot({ path: test.info().outputPath(`providers-390-${scheme}.png`), fullPage: false });
  });
}

test("at 1280 px Providers and Machines keep the list beside the detail and no Back control", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/?fake=1PBB-2");
  const list = page.getByRole("navigation", { name: "Providers" });
  const detail = page.locator('[data-provider-detail="codex"]');
  await expect(list).toBeVisible();
  await expect(detail).toBeVisible();
  expect(Math.round((await box(list)).width)).toBe(280);
  await expect(page.getByRole("button", { name: "Back to Providers" })).toBeHidden();
  // Labels stay beside their values.
  const l = await box(detail.getByText("Signed in as", { exact: true }));
  const v = await box(detail.getByText(/@example\.com/));
  expect(v.x).toBeGreaterThan(l.x + l.width);
  await page.screenshot({ path: test.info().outputPath("providers-1280.png") });

  await openMachines(page);
  const machines = page.getByRole("navigation", { name: "Machines", exact: true });
  await expect(machines).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name: "This device" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Back to Machines" })).toBeHidden();
  await page.screenshot({ path: test.info().outputPath("machines-1280.png") });
});

test("Back keeps the provider that was open: the list marks and focuses it", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=1PBB-2");
  await page.getByRole("button", { name: "Back to Providers" }).click();
  const list = page.getByRole("navigation", { name: "Providers" });
  const second = list.locator("[data-provider-row]").nth(1);
  const id = await second.getAttribute("data-provider-row");
  await second.click();
  await expect(page.locator(`[data-provider-detail="${id}"]`)).toBeVisible();
  await page.getByRole("button", { name: "Back to Providers" }).click();
  await expect(list).toBeVisible();
  await expect(list.locator(`[data-provider-row="${id}"]`)).toHaveAttribute("aria-current", "page");
  await expect(list.locator(`[data-provider-row="${id}"]`)).toBeFocused();
});

test("Back from a provider's second account marks its row, and the row opens that account again", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=1PBB-2");
  await page.locator('[data-account-card="codex-2"] [data-account-name]').click();
  await expect(page.locator('[data-provider-detail="codex-2"]')).toBeVisible();
  await page.getByRole("button", { name: "Back to Providers" }).click();
  const row = page.locator('[data-provider-row="codex"]');
  await expect(row).toHaveAttribute("aria-current", "page");
  await expect(row).toBeFocused();
  await row.click();
  await expect(page.locator('[data-provider-detail="codex-2"]')).toBeVisible();
});

test("Machines at 768 px with no machine to list keeps its status in view", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await openMachines(page);
  await page.evaluate(() => {
    (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost.showFleetSnapshot({ machines: [], alerts: [] });
  });
  await expect(page.locator("[data-settings-ld-detail]").getByRole("status")).toBeVisible();
});

test("Machines details at 390 px put each label above its value", async ({ page }) => {
  // The settings nav is a drawer at 390 px: open Machines wide, then narrow the window.
  await page.setViewportSize({ width: 768, height: 844 });
  await openMachines(page);
  await page.getByRole("navigation", { name: "Machines", exact: true }).getByRole("button", { name: /This device/ }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: /^Details/ }).click();
  const panel = page.locator("[data-machine-details-panel]");
  await expect(panel).toBeVisible();
  const label = await box(panel.locator(":scope > span").first());
  const value = await box(panel.locator(":scope > div").first());
  expect(value.y).toBeGreaterThanOrEqual(label.y + label.height - 1);
  // Nothing in the machine's detail runs past the window (the pairing header's buttons were cut off).
  expect(await page.locator("[data-settings-ld-detail]").evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  await page.screenshot({ path: test.info().outputPath("machines-details-390.png") });
});

for (const scheme of ["light", "dark"] as const) test(`${scheme}: the Memory browser at 768 px lists files, opens one under Back, and Back keeps it`, async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=memory");
  await expect(page.locator("[data-bot-row]").first()).toBeVisible();
  await page.keyboard.press("ControlOrMeta+,");
  await page.getByText("Memory & Storage", { exact: true }).first().click();
  const browser = page.locator("[data-memory-browser]");
  const list = browser.locator("[data-settings-ld-list]");
  await expect(list).toBeVisible();
  // The file list has the card's width (the tree was 220-260 px beside a ~230 px file pane).
  expect((await box(list)).width).toBeGreaterThan((await box(browser)).width - 4);
  await expect(browser.locator("[data-settings-ld-detail]")).toBeHidden();
  await page.screenshot({ path: test.info().outputPath(`memory-768-list-${scheme}.png`) });
  await list.locator('[data-memory-file-item="MEMORY.md"]').click();
  await expect(list).toBeHidden();
  const back = page.getByRole("button", { name: "Back to Memory files" });
  await expect(back).toBeFocused();
  // The file's actions wrap inside the card instead of running past it.
  const view = browser.locator("[data-memory-file-view]");
  expect(await view.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  await page.screenshot({ path: test.info().outputPath(`memory-768-file-${scheme}.png`) });
  await back.click();
  await expect(list.locator('[data-memory-file-item="MEMORY.md"]')).toHaveAttribute("aria-current", "true");
  await expect(list.locator('[data-memory-file-item="MEMORY.md"]')).toBeFocused();
});

test("Memory at 768 px: an edit in progress survives Back and picking the same file again", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await page.goto("/?fake=memory");
  await expect(page.locator("[data-bot-row]").first()).toBeVisible();
  await page.keyboard.press("ControlOrMeta+,");
  await page.getByText("Memory & Storage", { exact: true }).first().click();
  const browser = page.locator("[data-memory-browser]");
  const list = browser.locator("[data-settings-ld-list]");
  await list.locator('[data-memory-file-item="MEMORY.md"]').click();
  await browser.getByRole("button", { name: "Edit", exact: true }).click();
  const editor = browser.locator('[contenteditable="true"]').first();
  await expect(editor).toBeVisible();
  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type(" Draft line kept.");
  await page.getByRole("button", { name: "Back to Memory files" }).click();
  await list.locator('[data-memory-file-item="MEMORY.md"]').click();
  await expect(browser.locator('[contenteditable="true"]').first()).toContainText("Draft line kept.");
});

test("Machines at 768 px with no machine to list: Back shows the list and its Add a machine control", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await openMachines(page);
  await page.evaluate(() => {
    (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost.showFleetSnapshot({ machines: [], alerts: [] });
  });
  await page.getByRole("button", { name: "Back to Machines" }).click();
  const list = page.getByRole("navigation", { name: "Machines", exact: true });
  await expect(list).toBeVisible();
  await expect(list.getByRole("button", { name: /Add a machine/ })).toBeVisible();
});
