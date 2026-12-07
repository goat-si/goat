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
  await expect(files).toHaveAttribute("aria-keyshortcuts", "Delete");
  // A second surface through the tab strip's add button.
  await page.getByRole("button", { name: "Add panel surface" }).click();
  await page.getByRole("menuitem", { name: /^Diff/i }).or(page.getByRole("button", { name: /^Diff D$/i })).first().click();
  const diff = page.getByRole("tab", { name: /diff/i });
  await expect(diff).toBeVisible();
  // Keyboard: Delete on the focused tab closes it.
  await files.focus();
  await page.keyboard.press("Delete");
  await expect(files).toHaveCount(0);
  // Mouse: the close button beside a tab still closes it.
  await diff.hover();
  await page.locator('[aria-label^="Close Diff"], [aria-label^="Close diff"]').first().click();
  await expect(diff).toHaveCount(0);
});
