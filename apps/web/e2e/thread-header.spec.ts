// P3-W: the thread header's five fixed buttons (PRD part3/sidebar.md R0 and section 4: notes · side chat · ≡ · terminal ·
// panel). Notes (no notes service in GOAT 2) and ≡ (the details popover is still to come) are Planned shells
// (structure/60_planned.md): disabled, described by their Planned tooltip.
import { expect, test } from "@playwright/test";

test("an open thread's header shows notes, side chat, details, terminal and panel in that order", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  const controls = page.locator("[data-window-controls]");
  const labels = await controls.locator("[aria-label]").evaluateAll((elements) =>
    elements.map((element) => element.getAttribute("aria-label") ?? ""),
  );
  expect(labels).toEqual([
    "Notes for this thread · not built yet",
    "Toggle side chat",
    "This thread's workspace, git and agents · not built yet",
    "Toggle terminal drawer",
    "Toggle right panel",
  ]);
  await expect(controls.getByRole("button", { name: "Notes for this thread · not built yet" })).toBeDisabled();
  await expect(controls.locator('[data-planned="thread-notes"]')).toHaveCount(1);
  await expect(controls.locator('[data-planned="thread-details"]')).toHaveAttribute("aria-disabled", "true");
});
