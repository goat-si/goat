// UX audit (docs/design/ux-bug-audit-plan.md), WCAG 4.1.2: a control nested in another control is unreliable for
// assistive tech (axe nested-interactive). The decision card's dismiss (x) sat inside its collapse button, and each
// right-panel tab held its audio and close buttons. GOAT 1 nests both the same way (origin/dev
// ComposerPendingUserInputPanel.tsx, RightPanelTab.tsx).
import { expect, test } from "@playwright/test";

test("decision card: dismiss is its own button beside the collapse button, reachable by Tab", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  const toggle = page.locator("[data-pending-user-input-toggle]");
  await expect(toggle).toBeVisible();
  await expect(toggle.locator('button, [role="button"], [tabindex]:not([tabindex="-1"])')).toHaveCount(0);
  const dismiss = page.getByRole("button", { name: "Dismiss question without answering" });
  await toggle.focus();
  await page.keyboard.press("Tab");
  await expect(dismiss).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-pending-user-input-toggle]")).toHaveCount(0);
});

test("right panel tabs: the tab list exposes only tabs, Delete closes a tab, the close button still works by mouse", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-right-panel-toggle]").first().click();
  await page.getByRole("button", { name: /^Files F$/i }).click();
  const files = page.getByRole("tab", { name: /files/i });
  await expect(files).toBeVisible();
  // Nothing interactive inside a tab, and nothing but tabs in the tab list for assistive tech.
  await expect(files.locator('button, [role="button"], [tabindex]:not([tabindex="-1"])')).toHaveCount(0);
  const tablist = page.getByRole("tablist").filter({ has: files });
  const roles = await tablist.evaluate((list) =>
    [...list.querySelectorAll<HTMLElement>("button, [role]")]
      .filter((el) => !el.closest('[aria-hidden="true"]') && el.getAttribute("role") !== "presentation" && el.getAttribute("role") !== "none")
      .map((el) => el.getAttribute("role") ?? el.tagName.toLowerCase()));
  expect(roles.length).toBeGreaterThan(0);
  expect([...new Set(roles)]).toEqual(["tab"]);
  await expect(files).toHaveAttribute("aria-keyshortcuts", "Delete Backspace");
  // A second surface through the tab strip's add button.
  await page.getByRole("button", { name: "Add panel surface" }).click();
  await page.getByRole("menuitem", { name: /^Diff/i }).or(page.getByRole("button", { name: /^Diff D$/i })).first().click();
  const diff = page.getByRole("tab", { name: /diff/i });
  await expect(diff).toBeVisible();
  // The whole visual tab still answers the pointer: a click on its padding selects it.
  const filesBox = (await page.locator("[data-right-panel-tab]").filter({ has: files }).boundingBox())!;
  await page.mouse.click(filesBox.x + 2, filesBox.y + filesBox.height / 2);
  await expect(files).toHaveAttribute("aria-selected", "true");
  // Keyboard: Delete on the focused tab closes it.
  await files.focus();
  await page.keyboard.press("Delete");
  await expect(files).toHaveCount(0);
  // Mouse: the close button beside a tab still closes it.
  await diff.hover();
  await page.locator('[aria-label^="Close Diff"], [aria-label^="Close diff"]').first().click();
  await expect(diff).toHaveCount(0);
});

test("right panel tabs: closing one by mouse keeps the next tab's width under the pointer", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-right-panel-toggle]").first().click();
  await page.getByRole("button", { name: /^Files F$/i }).click();
  for (const name of [/^Diff/i, /^Terminal/i]) {
    await page.getByRole("button", { name: "Add panel surface" }).click();
    await page.getByRole("menuitem", { name }).first().click();
  }
  const visualTabs = page.locator("[data-right-panel-tabbar] [data-right-panel-tab]");
  await expect(visualTabs).toHaveCount(3);
  const before = (await visualTabs.nth(1).boundingBox())!;
  const first = (await visualTabs.nth(0).boundingBox())!;
  await page.mouse.move(first.x + first.width / 2, first.y + first.height / 2);
  await visualTabs.nth(0).locator('button[aria-label^="Close"]').click();
  await expect(visualTabs).toHaveCount(2);
  const after = (await visualTabs.nth(0).boundingBox())!;
  // GOAT 1's close hold: the next tab slides under the pointer at the same width.
  expect(Math.abs(after.width - before.width)).toBeLessThanOrEqual(1);
});
